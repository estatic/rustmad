use rustmad_fetch::task::{parse_request, state_message, Kind, Request, State, Task};

fn req(body: &str) -> Result<Request, String> {
    parse_request("maps", body.as_bytes())
}

#[test]
fn each_op_parses() {
    assert!(matches!(
        req(r#"{"op":"download","ref":"maps:pbf:hr","url":"https://x/a.pbf","dest":"pbf/hr.pbf"}"#)
            .unwrap(),
        Request::Download { .. }
    ));
    for url in [
        "http://h/a",
        "ftp://h/a",
        "ftps://h/a",
        "sftp://h/a",
        "scp://h/a",
    ] {
        let b = format!(r#"{{"op":"download","ref":"r","url":"{url}","dest":"a"}}"#);
        assert!(req(&b).is_ok(), "{url}");
    }
    assert!(matches!(
        req(r#"{"op":"turn","ref":"maps:tiles:hr","label":"tiles","bytes":5}"#).unwrap(),
        Request::Turn { bytes: Some(5), .. }
    ));
    assert!(matches!(
        req(r#"{"op":"release","ref":"r","ok":true}"#).unwrap(),
        Request::Release { ok: true, .. }
    ));
    assert!(matches!(
        req(r#"{"op":"progress","ref":"r","done":1,"total":2}"#).unwrap(),
        Request::Progress {
            done: 1,
            total: Some(2),
            ..
        }
    ));
    assert!(matches!(
        req(r#"{"op":"cancel","ref":"r"}"#).unwrap(),
        Request::Cancel { .. }
    ));
}

#[test]
fn bad_requests_refused() {
    let dl = |url: &str, dest: &str, r: &str| {
        format!(r#"{{"op":"download","ref":"{r}","url":"{url}","dest":"{dest}"}}"#)
    };
    assert!(req(&dl("file:///etc/passwd", "a", "r")).is_err());
    assert!(req(&dl("gopher://h/a", "a", "r")).is_err());
    assert!(req(&dl("https://h/a", "../x", "r")).is_err());
    assert!(req(&dl("https://h/a", "/abs", "r")).is_err());
    assert!(req(&dl("https://h/a", "a//b", "r")).is_err());
    assert!(req(&dl("https://h/a", "a/./b", "r")).is_err());
    assert!(req(&dl("https://h/a", "", "r")).is_err());
    assert!(req(&dl("https://h/a", &"x".repeat(256), "r")).is_err());
    assert!(req(&dl("https://h/a", "a", "a/b")).is_err());
    assert!(req(&dl("https://h/a", "a", "a+b")).is_err());
    assert!(req(&dl("https://h/a", "a", &"r".repeat(97))).is_err());
    assert!(req("not json").is_err());
    assert!(parse_request("Bad_Id", br#"{"op":"cancel","ref":"r"}"#).is_err());
}

#[test]
fn done_message_has_dest_and_bytes() {
    let t = Task {
        id: 1,
        requester: "maps".into(),
        r#ref: "maps:pbf:hr".into(),
        kind: Kind::Download {
            url: "https://u:p@h/a".into(),
            dest: "pbf/hr.pbf".into(),
        },
        label: "hr".into(),
        state: State::Done,
        done: 10,
        total: Some(10),
        created: 0,
        started: Some(1),
        finished: Some(2),
        reason: None,
    };
    let m = state_message(&t);
    assert_eq!(m["ref"], "maps:pbf:hr");
    assert_eq!(m["state"], "done");
    assert_eq!(m["dest"], "pbf/hr.pbf");
    assert_eq!(m["bytes"], 10);
    assert!(m["ts"].is_string());
    assert!(
        !m.to_string().contains("u:p"),
        "no url in the state message"
    );
}

#[test]
fn safe_url_drops_user_info() {
    use rustmad_fetch::task::safe_url;
    assert_eq!(safe_url("sftp://u:p@h:22/a/b"), "sftp://h:22/a/b");
    assert_eq!(safe_url("https://h/a"), "https://h/a");
    assert_eq!(safe_url("ftp://u@h"), "ftp://h");
}
