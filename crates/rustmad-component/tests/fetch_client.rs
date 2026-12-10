//! The fetch client is shared by core and maps: topics and progress follow the requester.

use rustmad_component::fetch::{requests_topic, tasks_filter, FetchClient, Outbox};
use serde_json::{json, Value};
use std::sync::Arc;

struct Drop;
impl Outbox for Drop {
    fn send(&self, _: Value) -> Result<(), String> {
        Ok(())
    }
}

#[test]
fn topics_follow_the_requester() {
    assert_eq!(requests_topic("core"), "rustmad/fetch/requests/core");
    assert_eq!(tasks_filter("core"), "rustmad/fetch/tasks/core/+");
}

#[test]
fn progress_of_other_requesters_is_ignored() {
    let c = FetchClient::new("core", Arc::new(Drop));
    let ev = |who: &str| {
        serde_json::to_vec(
            &json!({"ts": 1, "data": {"requester": who, "ref": "r", "done": 5, "total": 10}}),
        )
        .unwrap()
    };
    c.on_progress(&ev("maps"));
    assert_eq!(c.progress("r"), None);
    c.on_progress(&ev("core"));
    assert_eq!(c.progress("r"), Some((5, Some(10))));
    assert_eq!(c.requester(), "core");
}
