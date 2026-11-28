//! Присутствие компонента по MQTT (спека §9):
//! LWT `rustmad/components/<id>/status = offline` (retain), манифест (retain, QoS 1) и `online`
//! при каждом подключении (и после переподключения). События — `rustmad/<id>/events/<name>`.

use crate::{topic_event, topic_manifest, topic_status, Manifest};
use rumqttc::{AsyncClient, Event, LastWill, MqttOptions, Packet, QoS};
use serde_json::Value;
use std::time::Duration;
use tokio::task::JoinHandle;

const RETRY_PAUSE: Duration = Duration::from_secs(5);
const MAX_PACKET: usize = 256 * 1024;

/// Брокер MQTT (как раздел `[mqtt]` ядра).
#[derive(Debug, Clone)]
pub struct MqttCfg {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
}

pub struct Presence {
    id: String,
    client: AsyncClient,
    task: Option<JoinHandle<()>>,
    lang: std::sync::Arc<std::sync::RwLock<String>>,
}

/// Topic with the application language (retained), set by the core.
pub const TOPIC_LANG: &str = "rustmad/config/lang";

/// Подключиться и объявить компонент. Без брокера — повтор каждые 5 с в фоне.
/// `Err` — манифест не сериализуется или больше 64 КБ.
pub async fn start(cfg: MqttCfg, manifest: Manifest) -> Result<Presence, String> {
    let body = serde_json::to_vec(&manifest).map_err(|e| e.to_string())?;
    if body.len() > crate::manifest::MAX_MANIFEST_BYTES {
        return Err(format!("manifest is {} bytes, limit 64 KB", body.len()));
    }
    let id = manifest.id.clone();
    let mut opts = MqttOptions::new(format!("rustmad-{id}"), cfg.host.clone(), cfg.port);
    opts.set_credentials(cfg.user.clone(), cfg.password.clone());
    opts.set_keep_alive(Duration::from_secs(30));
    opts.set_max_packet_size(MAX_PACKET, MAX_PACKET);
    opts.set_last_will(LastWill::new(
        topic_status(&id),
        "offline",
        QoS::AtLeastOnce,
        true,
    ));
    let (client, mut el) = AsyncClient::new(opts, 16);
    let c = client.clone();
    let tid = id.clone();
    let lang = std::sync::Arc::new(std::sync::RwLock::new("en".to_string()));
    let l2 = lang.clone();
    let task = tokio::spawn(async move {
        let mut logged = false;
        loop {
            match el.poll().await {
                Ok(Event::Incoming(Packet::ConnAck(_))) => {
                    logged = false;
                    let _ =
                        c.try_publish(topic_manifest(&tid), QoS::AtLeastOnce, true, body.clone());
                    let _ = c.try_publish(topic_status(&tid), QoS::AtLeastOnce, true, "online");
                    let _ = c.try_subscribe(TOPIC_LANG, QoS::AtLeastOnce);
                }
                Ok(Event::Incoming(Packet::Publish(p))) if p.topic == TOPIC_LANG => {
                    if let Ok(code) = std::str::from_utf8(&p.payload) {
                        let code = code.trim();
                        if matches!(code, "ru" | "en" | "pl" | "de") {
                            *l2.write().unwrap() = code.to_string();
                        }
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    if !logged {
                        eprintln!("rustmad-component {tid}: mqtt: {e}; retry every 5 s");
                        logged = true;
                    }
                    tokio::time::sleep(RETRY_PAUSE).await;
                }
            }
        }
    });
    Ok(Presence {
        id,
        client,
        task: Some(task),
        lang,
    })
}

impl Presence {
    /// Application language from the core (`ru`, `en`, `pl`, `de`); `en` until
    /// the core publishes it.
    pub fn lang(&self) -> String {
        self.lang.read().unwrap().clone()
    }

    /// Событие `rustmad/<id>/events/<name>` (QoS 0, без retain). Не ждёт: нет соединения и
    /// очередь полна — `Err`, событие потеряно.
    pub async fn publish_event(&self, name: &str, data: Value) -> Result<(), String> {
        if name.is_empty() || name.contains(['/', '+', '#']) || name.chars().any(char::is_control) {
            return Err(format!("bad event name {name:?}"));
        }
        let body = crate::events::payload(data)?;
        // try_publish: без брокера очередь rumqttc не читается, и `publish().await` ждал бы
        // без предела. Событие QoS 0 — «как получится»: полная очередь → отказ.
        self.client
            .try_publish(topic_event(&self.id, name), QoS::AtMostOnce, false, body)
            .map_err(|e| format!("event {name} dropped: {e}"))
    }

    /// Штатная остановка: `offline` (retain), затем DISCONNECT.
    pub async fn shutdown(mut self) {
        let _ = self
            .client
            .publish(topic_status(&self.id), QoS::AtLeastOnce, true, "offline")
            .await;
        let _ = self.client.disconnect().await;
        // Дать циклу отправить оба пакета.
        tokio::time::sleep(Duration::from_millis(300)).await;
        if let Some(t) = self.task.take() {
            t.abort();
        }
    }
}

impl Drop for Presence {
    /// Сброс без `shutdown`: соединение рвётся, брокер публикует LWT `offline`.
    fn drop(&mut self) {
        if let Some(t) = self.task.take() {
            t.abort();
        }
    }
}
