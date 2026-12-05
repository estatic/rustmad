//! Приёмочный тест контракта компонентов: брокер (rumqttd) + ядро + компонент `hello`
//! (план компонентов, задача 9). Всё в процессе теста.

use rustmad_component::example::{hello_app, manifest, spawn_ticks};
use rustmad_component::presence::{self, MqttCfg as ComponentMqtt};
use rustmad_core::components::bus::{spawn_bus, Components};
use rustmad_core::components::registry::Registry;
use rustmad_core::config::{MqttCfg, ProviderCfg};
use rustmad_core::embed::Embedder;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};

const T: &str = "hello-e2e-token-0123456789abcdefXYZ";
const API: &str = "api-secret";
const OPS: &str = "ops-secret";
const AGENT: &str = "agent-secret";

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn start_broker(port: u16) {
    let text = format!(
        r#"
id = 0
[router]
id = 0
max_connections = 100
max_outgoing_packet_count = 200
max_segment_size = 1048576
max_segment_count = 10
[v4.1]
name = "v4-1"
listen = "127.0.0.1:{port}"
next_connection_delay_ms = 1
[v4.1.connections]
connection_timeout_ms = 60000
max_payload_size = 262144
max_inflight_count = 100
dynamic_filters = true
"#
    );
    let cfg: rumqttd::Config = toml::from_str(&text).unwrap();
    std::thread::spawn(move || {
        let _ = rumqttd::Broker::new(cfg).start();
    });
}

async fn serve(app: axum::Router) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    format!("http://{a}")
}

/// Повторять `f`, пока не вернёт `Some`, не дольше `within`.
async fn eventually<T, F, Fut>(what: &str, within: Duration, mut f: F) -> T
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Option<T>>,
{
    let deadline = Instant::now() + within;
    loop {
        if let Some(v) = f().await {
            return v;
        }
        assert!(Instant::now() < deadline, "{what}: not in {within:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn text(url: &str, bearer: Option<&str>) -> (u16, String) {
    let mut r = reqwest::Client::new().get(url);
    if let Some(b) = bearer {
        r = r.bearer_auth(b);
    }
    let r = r.send().await.unwrap();
    (r.status().as_u16(), r.text().await.unwrap())
}

async fn mcp(core: &str, ep: &str, token: &str, method: &str, params: Value) -> Value {
    let v: Value = reqwest::Client::new()
        .post(format!("{core}{ep}"))
        .bearer_auth(token)
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    v["result"].clone()
}

fn tool_names(list: &Value) -> Vec<String> {
    list["tools"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|t| t["name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn component_appears_works_and_disappears() {
    // Брокер.
    let mqtt_port = free_port();
    start_broker(mqtt_port);
    tokio::time::sleep(Duration::from_millis(300)).await;

    // Компонент hello: HTTP.
    let hello = serve(hello_app(T.into())).await;

    // Ядро: реестр с hello, шина MQTT.
    let d = std::env::temp_dir().join(format!("rustmad-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("components.toml");
    std::fs::write(
        &f,
        format!("[[component]]\nid = \"hello\"\nbase_url = \"{hello}\"\ntoken = \"{T}\"\n"),
    )
    .unwrap();
    let c = Arc::new(Components::new(
        Registry::load(&f, &d.join("components.json")).unwrap(),
    ));
    let _bus = spawn_bus(
        c.clone(),
        MqttCfg {
            host: "127.0.0.1".into(),
            port: mqtt_port,
            user: "rustmad".into(),
            password: "pw".into(),
            client_id: "core-e2e".into(),
        },
    );
    let cfg = ProviderCfg {
        base_url: "http://127.0.0.1:1".into(),
        model: "m".into(),
        api_key: None,
        ..Default::default()
    };
    let search = SearchService::new(
        QdrantClient::new("http://127.0.0.1:1"),
        Embedder::new(&cfg, "e"),
    );
    let state = AppState::new(Arc::new(search))
        .with_lang(rustmad_core::i18n::Lang::Ru)
        .with_api_token(Some(API.into()))
        .with_ops_token(Some(OPS.into()))
        .with_agent_ops_token(Some(AGENT.into()))
        .with_components(c.clone());
    let core = serve(router(state)).await;

    // Компонент hello: присутствие и события.
    let p = Arc::new(
        presence::start(
            ComponentMqtt {
                host: "127.0.0.1".into(),
                port: mqtt_port,
                user: "rustmad".into(),
                password: "pw".into(),
            },
            manifest(&hello),
        )
        .await
        .unwrap(),
    );
    let ticks = spawn_ticks(p.clone(), Duration::from_millis(200));

    // 1. За ≤ 5 с — пункт меню «Привет», доступен.
    eventually("menu item", Duration::from_secs(5), || async {
        let (_, html) = text(&format!("{core}/"), None).await;
        let at = html.find("<a href=\"/c/hello/\"")?;
        let tag = &html[at..at + html[at..].find('>')?];
        (!tag.contains("menu-off") && html.contains(">Привет</a>")).then_some(())
    })
    .await;

    // 2. Страница — фрагмент в шапке ядра.
    let (s, html) = text(&format!("{core}/c/hello/"), None).await;
    assert_eq!(s, 200, "{html}");
    assert!(html.contains("rustmad</a> · Привет"), "{html}");
    assert!(html.contains("Привет из компонента"), "{html}");

    // 3. API: доступ ядра (ops_token), компонент получает свой токен.
    let (s, _) = text(&format!("{core}/c/hello/api/echo?x=1"), None).await;
    assert_eq!(s, 401);
    let (s, body) = text(&format!("{core}/c/hello/api/echo?x=1"), Some(OPS)).await;
    assert_eq!(s, 200, "{body}");
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap(),
        json!({"x": "1"})
    );

    // 4. MCP: /mcp — только чтение.
    let names = eventually("gateway tools", Duration::from_secs(5), || async {
        let n = tool_names(&mcp(&core, "/mcp", API, "tools/list", json!({})).await);
        n.contains(&"hello_echo".to_string()).then_some(n)
    })
    .await;
    assert!(!names.contains(&"hello_save".to_string()), "{names:?}");
    let r = mcp(
        &core,
        "/mcp",
        API,
        "tools/call",
        json!({"name": "hello_echo", "arguments": {"text": "эхо"}}),
    )
    .await;
    assert_eq!(r["content"][0]["text"], "эхо", "{r}");

    // 5. /mcp/ops — запись становится ожидающим действием; подтверждение выполняет её.
    let r = mcp(
        &core,
        "/mcp/ops",
        AGENT,
        "tools/call",
        json!({"name": "hello_save", "arguments": {"text": "мир"}}),
    )
    .await;
    let v: Value = serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(v["status"], "pending_confirmation", "{v}");
    let id = v["pending_id"].as_str().unwrap();
    let r = reqwest::Client::new()
        .post(format!("{core}/ops/pending/{id}/confirm"))
        .bearer_auth(OPS)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let v: Value = r.json().await.unwrap();
    assert_eq!(
        v["result"]["content"][0]["text"], "сохранено, всего 1",
        "{v}"
    );

    // 6. SSE: событие tick.
    let mut r = reqwest::Client::new()
        .get(format!("{core}/c/hello/events"))
        .bearer_auth(OPS)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let mut buf = String::new();
    let got = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let chunk = r.chunk().await.unwrap().expect("stream open");
            buf.push_str(&String::from_utf8_lossy(&chunk));
            if buf.contains("event: tick") || buf.contains("event:tick") {
                return buf.clone();
            }
        }
    })
    .await
    .expect("tick event in ≤ 5 s");
    assert!(got.contains("\"n\""), "{got}");

    // 7. Обрыв компонента → LWT offline → пункт menu-off, страница 503.
    ticks.abort();
    let _ = ticks.await;
    drop(Arc::try_unwrap(p).ok().expect("single owner"));
    eventually("menu-off", Duration::from_secs(5), || async {
        let (_, html) = text(&format!("{core}/"), None).await;
        let at = html.find("<a href=\"/c/hello/\"")?;
        html[at..at + html[at..].find('>')?]
            .contains("menu-off")
            .then_some(())
    })
    .await;
    let (s, body) = text(&format!("{core}/c/hello/"), None).await;
    assert_eq!(s, 503, "{body}");
    assert!(body.contains("компонент Привет недоступен"), "{body}");
}

#[tokio::test]
async fn core_publishes_language_to_components() {
    let mqtt_port = free_port();
    start_broker(mqtt_port);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let d = std::env::temp_dir().join(format!("rustmad-e2e-lang-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("components.toml");
    std::fs::write(&f, "").unwrap();
    let c = Arc::new(Components::new(
        Registry::load(&f, &d.join("components.json")).unwrap(),
    ));
    let lang = Arc::new(std::sync::Mutex::new(rustmad_core::i18n::Lang::En));
    let l2 = lang.clone();
    let _bus = rustmad_core::components::bus::spawn_bus_with_lang(
        c,
        MqttCfg {
            host: "127.0.0.1".into(),
            port: mqtt_port,
            user: "rustmad".into(),
            password: "pw".into(),
            client_id: "core-lang".into(),
        },
        Arc::new(move || *l2.lock().unwrap()),
        Duration::from_millis(200),
    );
    let p = presence::start(
        ComponentMqtt {
            host: "127.0.0.1".into(),
            port: mqtt_port,
            user: "rustmad".into(),
            password: "pw".into(),
        },
        manifest("http://127.0.0.1:1"),
    )
    .await
    .unwrap();
    eventually("lang en", Duration::from_secs(5), || async {
        (p.lang() == "en").then_some(())
    })
    .await;
    *lang.lock().unwrap() = rustmad_core::i18n::Lang::De;
    eventually("lang de", Duration::from_secs(5), || async {
        (p.lang() == "de").then_some(())
    })
    .await;
    let _ = std::fs::remove_dir_all(&d);
}
