//! Каркас MCP-сервера компонента.

use rustmad_component::mcp::Server;
use serde_json::{json, Value};

async fn spawn() -> String {
    let s = Server::new("hello", "Здоровайся через echo.")
        .tool(
            "echo",
            "Эхо",
            json!({"type": "object", "properties": {"text": {"type": "string"}}}),
            true,
            |args: Value| {
                Box::pin(async move { Ok(format!("эхо: {}", args["text"].as_str().unwrap_or(""))) })
            },
        )
        .tool("fail", "Сбой", json!({"type": "object"}), false, |_| {
            Box::pin(async { Err("нельзя".to_string()) })
        })
        .resource("greeting", "Приветствие", || {
            Box::pin(async { Ok("привет".to_string()) })
        });
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    let app = s.router();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    format!("http://{a}/mcp")
}

async fn rpc(url: &str, method: &str, params: Value) -> Value {
    let v: Value = reqwest::Client::new()
        .post(url)
        .json(&json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(v["id"], 7, "{v}");
    v
}

#[tokio::test]
async fn tools_list_has_read_only_hints() {
    let url = spawn().await;
    let init = rpc(&url, "initialize", json!({})).await;
    assert_eq!(init["result"]["instructions"], "Здоровайся через echo.");
    assert_eq!(init["result"]["serverInfo"]["name"], "hello");
    let tools = rpc(&url, "tools/list", json!({})).await["result"]["tools"].clone();
    let echo = tools
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "echo")
        .unwrap();
    assert_eq!(echo["annotations"]["readOnlyHint"], true);
    assert_eq!(echo["inputSchema"]["type"], "object");
    let fail = tools
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "fail")
        .unwrap();
    assert_eq!(fail["annotations"]["readOnlyHint"], false);
}

#[tokio::test]
async fn tools_call_dispatches() {
    let url = spawn().await;
    let r = rpc(
        &url,
        "tools/call",
        json!({"name": "echo", "arguments": {"text": "да"}}),
    )
    .await;
    assert_eq!(r["result"]["content"][0]["text"], "эхо: да");
    assert_eq!(r["result"]["isError"], false);
    let r = rpc(&url, "tools/call", json!({"name": "fail", "arguments": {}})).await;
    assert_eq!(r["result"]["isError"], true);
    assert_eq!(r["result"]["content"][0]["text"], "нельзя");

    let r = rpc(&url, "resources/list", json!({})).await;
    assert_eq!(r["result"]["resources"][0]["uri"], "greeting");
    let r = rpc(&url, "resources/read", json!({"uri": "greeting"})).await;
    assert_eq!(r["result"]["contents"][0]["text"], "привет");
    assert_eq!(r["result"]["contents"][0]["uri"], "greeting");
}

#[tokio::test]
async fn unknown_tool_is_error() {
    let url = spawn().await;
    let r = rpc(&url, "tools/call", json!({"name": "nope", "arguments": {}})).await;
    assert_eq!(r["result"]["isError"], true, "{r}");
    let r = rpc(&url, "resources/read", json!({"uri": "nope"})).await;
    assert!(r["error"].is_object(), "{r}");
    let r = rpc(&url, "nope/method", json!({})).await;
    assert_eq!(r["error"]["code"], -32601, "{r}");
}
