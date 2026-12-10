use rustmad_mesh::answer::Scope;
use rustmad_mesh::command::{parse, Command};
use rustmad_mesh::i18n::tr;
use rustmad_mesh::session::{Hit, Session, Sessions};
use rustmad_mesh::settings::NodeId;
use std::time::{Duration, Instant};

#[test]
fn parses_commands() {
    assert_eq!(parse(" HELP "), Command::Help);
    assert_eq!(parse("Help"), Command::Help);
    assert_eq!(parse("?"), Command::Help);
    assert_eq!(parse("2"), Command::More(2));
    assert_eq!(parse(" 3 "), Command::More(3));
    assert_eq!(parse("4"), Command::Question("4".into()));
    assert_eq!(parse("0"), Command::Question("0".into()));
    assert_eq!(parse("+"), Command::Continue);
    assert_eq!(parse("   "), Command::Empty);
    assert_eq!(parse(""), Command::Empty);
    assert_eq!(
        parse("  что такое ток "),
        Command::Question("что такое ток".into())
    );
}

fn session() -> Session {
    Session {
        scope: Scope::All,
        hits: vec![Hit {
            title: "Ток".into(),
            text: "Ток — движение зарядов.".into(),
        }],
        hit_pos: [0; 3],
        rest: Some("ещё".into()),
    }
}

#[test]
fn sessions_expire() {
    let ttl = Duration::from_secs(1800);
    let s = Sessions::new(ttl);
    let t0 = Instant::now();
    let n = NodeId(7);
    assert!(s.get(&n, t0).is_none());
    s.put(n, session(), t0);
    assert_eq!(s.get(&n, t0 + Duration::from_secs(1799)), Some(session()));
    assert_eq!(s.get(&n, t0 + Duration::from_secs(1801)), None);
    assert!(s.get(&NodeId(8), t0).is_none());
}

#[test]
fn strings_fit_one_packet() {
    for lang in ["ru", "en"] {
        for key in [
            "help",
            "no_session",
            "llm_down",
            "nothing_found",
            "empty",
            "core_down",
        ] {
            let t = tr(lang, key);
            assert!(!t.is_empty() && t != key, "{lang}.{key} missing");
            assert!(t.len() <= 200, "{lang}.{key}: {} bytes", t.len());
        }
    }
    assert_eq!(tr("de", "help"), tr("en", "help"));
    assert_ne!(tr("ru", "help"), tr("en", "help"));
}

#[test]
fn sessions_are_capped() {
    let s = Sessions::new(Duration::from_secs(1800));
    let t0 = Instant::now();
    for i in 0..300u32 {
        s.put(
            NodeId(i),
            session(),
            t0 + Duration::from_millis(u64::from(i)),
        );
    }
    assert!(s.len() <= 256);
    // The newest stays, the oldest went.
    assert!(s.get(&NodeId(299), t0 + Duration::from_secs(1)).is_some());
    assert!(s.get(&NodeId(0), t0 + Duration::from_secs(1)).is_none());
}
