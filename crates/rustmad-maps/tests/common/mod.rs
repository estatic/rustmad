#![allow(dead_code)]
//! Test service: config in a temp dir, the mini catalog, a fake `versatiles`.

pub mod fake_fetch;

use rustmad_maps::{config::Config, http, AppState};
use std::path::PathBuf;
use std::sync::Arc;

pub const TOKEN: &str = "0123456789abcdef0123456789abcdef";

pub struct Svc {
    pub base: String,
    pub dir: PathBuf,
    pub state: Arc<AppState>,
}

/// `slow_cli`: the fake CLI sleeps 1 s (to observe a running job).
pub async fn serve(slow_cli: bool) -> Svc {
    serve_extra(slow_cli, "").await
}

/// As [`serve`], with more lines for maps.toml (`{dir}` is the service folder).
pub async fn serve_extra(slow_cli: bool, extra: &str) -> Svc {
    let dir = tempfile::tempdir().unwrap().keep();
    let bin = dir.join("fake-versatiles");
    let sleep = if slow_cli { "sleep 1" } else { ":" };
    std::fs::write(
        &bin,
        format!("#!/bin/sh\nfor a in \"$@\"; do out=\"$a\"; done\n{sleep}\nhead -c 100 /dev/zero > \"$out\"\n"),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let catalog =
        rustmad_maps::catalog::parse_index(include_bytes!("../fixtures/geofabrik-mini.json"))
            .unwrap();
    std::fs::write(
        dir.join("catalog.json"),
        serde_json::to_vec(&catalog).unwrap(),
    )
    .unwrap();
    let p = dir.join("maps.toml");
    std::fs::write(
        &p,
        format!(
            "token = \"{TOKEN}\"\ndir = \"{}\"\nversatiles = \"{}\"\n{}",
            dir.display(),
            bin.display(),
            extra.replace("{dir}", &dir.display().to_string())
        ),
    )
    .unwrap();
    let fake = fake_fetch::FakeFetch::new(dir.clone());
    let state = Arc::new(AppState::with_sink(
        Config::load(&p).unwrap(),
        Arc::new(rustmad_maps::job::NoEvents),
        fake.client(),
    ));
    let app = http::router(state.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    Svc {
        base: format!("http://{addr}"),
        dir,
        state,
    }
}

pub fn client() -> reqwest::Client {
    reqwest::Client::new()
}

impl Svc {
    pub async fn get(&self, path: &str) -> reqwest::Response {
        client()
            .get(format!("{}{path}", self.base))
            .bearer_auth(TOKEN)
            .send()
            .await
            .unwrap()
    }
    pub async fn send(
        &self,
        method: &str,
        path: &str,
        body: serde_json::Value,
    ) -> reqwest::Response {
        client()
            .request(method.parse().unwrap(), format!("{}{path}", self.base))
            .bearer_auth(TOKEN)
            .json(&body)
            .send()
            .await
            .unwrap()
    }
    pub async fn mcp(&self, method: &str, params: serde_json::Value) -> serde_json::Value {
        self.send(
            "POST",
            "/mcp",
            serde_json::json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}),
        )
        .await
        .json()
        .await
        .unwrap()
    }
}
