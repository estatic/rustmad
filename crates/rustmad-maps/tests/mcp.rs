mod common;
use common::serve;
use serde_json::{json, Value};

#[tokio::test]
async fn tools_list_read_only_hints() {
    let s = serve(false).await;
    let v = s.mcp("tools/list", json!({})).await;
    let tools = v["result"]["tools"].as_array().unwrap();
    let hint = |n: &str| {
        tools
            .iter()
            .find(|t| t["name"] == n)
            .unwrap_or_else(|| panic!("no {n}"))["annotations"]["readOnlyHint"]
            .clone()
    };
    assert_eq!(hint("regions"), json!(true));
    assert_eq!(hint("job"), json!(true));
    assert_eq!(hint("select"), json!(false));
    assert_eq!(hint("download"), json!(false));
}

fn text(v: &Value) -> String {
    v["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[tokio::test]
async fn regions_answer_is_short_and_searchable() {
    let s = serve(false).await;
    let all = text(
        &s.mcp("tools/call", json!({"name": "regions", "arguments": {}}))
            .await,
    );
    assert!(all.lines().count() <= 50, "{all}");
    let q = text(
        &s.mcp(
            "tools/call",
            json!({"name": "regions", "arguments": {"query": "mona"}}),
        )
        .await,
    );
    assert!(q.contains("monaco"), "{q}");
    assert!(!q.contains("liechtenstein"), "{q}");
}

#[tokio::test]
async fn select_then_job_reports_state() {
    let s = serve(false).await;
    let r = s
        .mcp(
            "tools/call",
            json!({"name": "select", "arguments": {"regions": ["monaco"], "max_zoom": 12}}),
        )
        .await;
    assert_eq!(r["result"]["isError"], json!(false), "{r}");
    assert!(text(&r).contains("MB") || text(&r).contains("KB"), "{r}");
    let j = text(
        &s.mcp("tools/call", json!({"name": "job", "arguments": {}}))
            .await,
    );
    assert!(j.starts_with("idle"), "{j}");
}

#[tokio::test]
async fn select_rejects_bad_zoom() {
    let s = serve(false).await;
    let r = s
        .mcp(
            "tools/call",
            json!({"name": "select", "arguments": {"regions": ["monaco"], "max_zoom": 20}}),
        )
        .await;
    assert_eq!(r["result"]["isError"], json!(true), "{r}");
}

#[tokio::test]
async fn job_line_has_no_time_left_when_done() {
    let s = serve(false).await;
    s.mcp(
        "tools/call",
        json!({"name": "select", "arguments": {"regions": ["monaco"], "max_zoom": 12}}),
    )
    .await;
    s.mcp("tools/call", json!({"name": "download", "arguments": {}}))
        .await;
    let mut line = String::new();
    for _ in 0..100 {
        line = text(
            &s.mcp("tools/call", json!({"name": "job", "arguments": {}}))
                .await,
        );
        if line.starts_with("done") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(line.starts_with("done"), "{line}");
    assert!(!line.contains("left"), "{line}");
}
