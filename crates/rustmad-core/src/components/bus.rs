//! Шина MQTT компонентов: сохранённые манифесты и статусы → реестр, события → получатели SSE.
//!
//! Брокер общий (Mosquitto): ядро подписано только на темы `rustmad/…`.
//! Обрыв → пауза 5 с и повтор; ошибка в журнал не чаще раза в 30 с.

use super::mcp_gateway::Gateway;
use super::registry::{Registry, Status};
use crate::config::MqttCfg;
use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS};
use rustmad_component::{parse_topic, Topic};
use serde_json::Value;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::broadcast;
use tokio::task::JoinHandle;

/// Предел размера события компонента.
pub const MAX_EVENT_BYTES: usize = 65_536;
/// Ёмкость канала событий: отставший получатель пропускает старое.
pub const EVENTS_CAPACITY: usize = 256;
const RETRY_PAUSE: Duration = Duration::from_secs(5);
const LOG_EVERY: Duration = Duration::from_secs(30);
/// Предел исходящего пакета (ядро шлёт только подписки).
const MAX_PACKET_OUT: usize = 256 * 1024;
/// Предел входящего пакета — максимум MQTT. Меньший предел опасен: пакет больше него
/// rumqttc считает ошибкой соединения, брокер после переподключения отдаёт тот же retain,
/// и шина всех компонентов стоит. Размер > 64 КБ отбрасывает `handle_publish`.
const MAX_PACKET_IN: usize = 268_435_455;

/// Событие компонента: `(id, name, {"ts","data"})`.
pub type ComponentEvent = (String, String, Value);

pub struct Components {
    pub registry: Registry,
    /// Кэш MCP компонентов (инструменты, инструкции).
    pub gateway: Arc<Gateway>,
    events: broadcast::Sender<ComponentEvent>,
    /// Last `progress` / `done` / `failed` event per component: `(event, data, unix s)`.
    last_task: std::sync::Mutex<std::collections::HashMap<String, (String, Value, u64)>>,
}

impl Components {
    pub fn new(registry: Registry) -> Self {
        let (events, _) = broadcast::channel(EVENTS_CAPACITY);
        Self {
            registry,
            gateway: Arc::new(Gateway::default()),
            events,
            last_task: Default::default(),
        }
    }

    /// Обновить кэш MCP компонента в фоне (нужен рантайм tokio; без него — пропуск).
    pub fn spawn_refresh(&self, id: &str) {
        let Some(e) = self.registry.get(id) else {
            return;
        };
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let g = self.gateway.clone();
        rt.spawn(async move { g.refresh(&e).await });
    }

    /// Обновить кэш MCP всех компонентов с манифестом (при старте ядра: манифесты из кэша).
    pub fn spawn_refresh_all(&self) {
        for e in self.registry.list() {
            if e.manifest.is_some() {
                self.spawn_refresh(&e.id);
            }
        }
    }

    /// Component jobs from their last task events (see `crate::tasks::from_component`).
    pub fn component_tasks(&self, now: u64) -> Vec<crate::tasks::Task> {
        self.last_task
            .lock()
            .unwrap()
            .iter()
            .map(|(id, (event, data, at))| {
                crate::tasks::from_component(id, event, data, *at.min(&now))
            })
            .collect()
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<ComponentEvent> {
        self.events.subscribe()
    }
}

fn save(c: &Components) {
    if let Err(e) = c.registry.save_cache() {
        eprintln!("rustmad-core: components cache: {e}");
    }
}

/// Разбирает одно сообщение MQTT. Чужие темы и мусор — пропуск (с записью в журнал).
pub fn handle_publish(c: &Components, topic: &str, payload: &[u8]) {
    match parse_topic(topic) {
        Some(Topic::Manifest(id)) => {
            if payload.is_empty() {
                if c.registry.get(&id).is_some_and(|e| e.manifest.is_some()) {
                    c.registry.clear(&id);
                    c.gateway.forget(&id);
                    save(c);
                }
                return;
            }
            match c.registry.accept_manifest(&id, payload) {
                Ok(true) => {
                    save(c);
                    c.spawn_refresh(&id);
                }
                Ok(false) => {}
                Err(e) => eprintln!("rustmad-core: manifest skipped: {e}"),
            }
        }
        Some(Topic::Status(id)) => match payload {
            b"online" => {
                c.registry.set_status(&id, Status::Online);
                c.spawn_refresh(&id);
            }
            b"offline" => c.registry.set_status(&id, Status::Offline),
            _ => {}
        },
        Some(Topic::Event { id, name }) => {
            // Имя идёт в SSE `event:`: управляющие символы (`\n`, `\r`) ломают поток.
            if payload.len() > MAX_EVENT_BYTES
                || name.chars().any(char::is_control)
                || c.registry.get(&id).is_none()
            {
                return;
            }
            if let Ok(v) = serde_json::from_slice::<Value>(payload) {
                if matches!(name.as_str(), "progress" | "done" | "failed") && v["data"].is_object()
                {
                    c.last_task.lock().unwrap().insert(
                        id.clone(),
                        (name.clone(), v["data"].clone(), crate::jobs::unix_now()),
                    );
                }
                // Нет получателей — не ошибка.
                let _ = c.events.send((id, name, v));
            }
        }
        None => {}
    }
}

const FILTERS: [&str; 3] = [
    "rustmad/components/+/manifest",
    "rustmad/components/+/status",
    "rustmad/+/events/#",
];

/// Topic with the application language (retained), for components.
pub const TOPIC_LANG: &str = "rustmad/config/lang";

/// Source of the current application language.
pub type LangFn = Arc<dyn Fn() -> crate::i18n::Lang + Send + Sync>;

/// Запускает подписчика. Задача не завершается: без брокера ждёт и повторяет.
pub fn spawn_bus(c: Arc<Components>, cfg: MqttCfg) -> JoinHandle<()> {
    spawn_inner(c, cfg, None)
}

/// As `spawn_bus`, and publishes the language to `TOPIC_LANG` (retained):
/// on connect and when `lang()` changes (checked every `every`).
pub fn spawn_bus_with_lang(
    c: Arc<Components>,
    cfg: MqttCfg,
    lang: LangFn,
    every: Duration,
) -> JoinHandle<()> {
    spawn_inner(c, cfg, Some((lang, every)))
}

fn spawn_inner(
    c: Arc<Components>,
    cfg: MqttCfg,
    lang: Option<(LangFn, Duration)>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut opts = MqttOptions::new(cfg.client_id.clone(), cfg.host.clone(), cfg.port);
        opts.set_credentials(cfg.user.clone(), cfg.password.clone());
        opts.set_keep_alive(Duration::from_secs(30));
        opts.set_max_packet_size(MAX_PACKET_IN, MAX_PACKET_OUT);
        let (client, mut el) = AsyncClient::new(opts, 16);
        let mut last_log: Option<Instant> = None;
        let mut sent: Option<crate::i18n::Lang> = None;
        let mut tick =
            tokio::time::interval(lang.as_ref().map_or(Duration::from_secs(3600), |l| l.1));
        loop {
            let ev = tokio::select! {
                ev = el.poll() => ev,
                _ = tick.tick(), if lang.is_some() => {
                    if let Some((f, _)) = &lang {
                        let now = f();
                        if sent != Some(now)
                            && client
                                .try_publish(TOPIC_LANG, QoS::AtLeastOnce, true, now.code())
                                .is_ok()
                        {
                            sent = Some(now);
                        }
                    }
                    continue;
                }
            };
            match ev {
                Ok(Event::Incoming(Packet::ConnAck(_))) => {
                    // After a reconnect the next tick publishes the language again.
                    sent = None;
                    for f in FILTERS {
                        if let Err(e) = client.try_subscribe(f, QoS::AtLeastOnce) {
                            eprintln!("rustmad-core: mqtt subscribe {f}: {e}");
                        }
                    }
                    if last_log.is_some() {
                        eprintln!("rustmad-core: mqtt connected to {}:{}", cfg.host, cfg.port);
                        last_log = None;
                    }
                }
                Ok(Event::Incoming(Packet::Publish(p))) => handle_publish(&c, &p.topic, &p.payload),
                Ok(_) => {}
                Err(e) => {
                    if last_log.is_none_or(|t| t.elapsed() >= LOG_EVERY) {
                        eprintln!(
                            "rustmad-core: mqtt {}:{} unavailable: {e}; retry every {} s",
                            cfg.host,
                            cfg.port,
                            RETRY_PAUSE.as_secs()
                        );
                        last_log = Some(Instant::now());
                    }
                    tokio::time::sleep(RETRY_PAUSE).await;
                }
            }
        }
    })
}
