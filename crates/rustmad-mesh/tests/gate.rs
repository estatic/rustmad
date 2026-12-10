use rustmad_mesh::answer::Scope;
use rustmad_mesh::gate::{decide, Decision, Limits, Reason};
use rustmad_mesh::settings::{Mode, NodeId, Settings};
use rustmad_mesh::transport::InboundText;
use std::time::{Duration, Instant};

const ME: NodeId = NodeId(1);
const FRIEND: NodeId = NodeId(2);
const STRANGER: NodeId = NodeId(3);

fn msg(from: NodeId, to: NodeId) -> InboundText {
    InboundText {
        id: 1,
        from,
        to,
        channel: 0,
        text: "q".into(),
    }
}

fn on(mode: Mode) -> Settings {
    Settings {
        enabled: true,
        mode,
        allow: vec![FRIEND],
        ..Settings::default()
    }
}

#[test]
fn channel_messages_are_ignored() {
    let mut l = Limits::default();
    let d = decide(
        &msg(FRIEND, NodeId(0xffffffff)),
        ME,
        &on(Mode::Open),
        &mut l,
        Instant::now(),
    );
    assert_eq!(d, Decision::Ignore(Reason::NotDirect));
}

#[test]
fn disabled_bbs_answers_nobody() {
    let mut l = Limits::default();
    let s = Settings {
        enabled: false,
        ..on(Mode::Open)
    };
    assert_eq!(
        decide(&msg(FRIEND, ME), ME, &s, &mut l, Instant::now()),
        Decision::Ignore(Reason::Disabled)
    );
}

#[test]
fn allowlist_mode() {
    let mut l = Limits::default();
    let now = Instant::now();
    let s = on(Mode::Allowlist);
    assert_eq!(
        decide(&msg(STRANGER, ME), ME, &s, &mut l, now),
        Decision::Ignore(Reason::NotAllowed)
    );
    assert_eq!(
        decide(&msg(FRIEND, ME), ME, &s, &mut l, now),
        Decision::Reply { scope: Scope::All }
    );
}

#[test]
fn open_mode_gives_strangers_public_scope() {
    let mut l = Limits::default();
    let now = Instant::now();
    let s = on(Mode::Open);
    assert_eq!(
        decide(&msg(STRANGER, ME), ME, &s, &mut l, now),
        Decision::Reply {
            scope: Scope::Public
        }
    );
    assert_eq!(
        decide(&msg(FRIEND, ME), ME, &s, &mut l, now),
        Decision::Reply { scope: Scope::All }
    );
}

#[test]
fn per_node_rate_limit() {
    let mut l = Limits::default();
    let t0 = Instant::now();
    let s = on(Mode::Open);
    assert!(matches!(
        decide(&msg(STRANGER, ME), ME, &s, &mut l, t0),
        Decision::Reply { .. }
    ));
    assert_eq!(
        decide(
            &msg(STRANGER, ME),
            ME,
            &s,
            &mut l,
            t0 + Duration::from_secs(10)
        ),
        Decision::Ignore(Reason::NodeRate)
    );
    // Another node is not limited by the first one.
    assert!(matches!(
        decide(
            &msg(FRIEND, ME),
            ME,
            &s,
            &mut l,
            t0 + Duration::from_secs(10)
        ),
        Decision::Reply { .. }
    ));
    assert!(matches!(
        decide(
            &msg(STRANGER, ME),
            ME,
            &s,
            &mut l,
            t0 + Duration::from_secs(31)
        ),
        Decision::Reply { .. }
    ));
}
