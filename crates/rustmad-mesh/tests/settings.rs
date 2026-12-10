use rustmad_mesh::settings::{Mode, NodeId, Settings, Store};

#[test]
fn defaults_follow_the_spec() {
    let s = Settings::default();
    assert!(!s.enabled);
    assert_eq!(s.mode, Mode::Allowlist);
    assert!(s.allow.is_empty());
    assert_eq!(s.per_node_interval_secs, 30);
    assert_eq!(s.packets_per_min, 6);
    assert_eq!(s.max_packets, 3);
    assert_eq!(s.packet_gap_secs, 5);
    assert_eq!(s.packet_bytes, 200);
    assert_eq!(s.session_ttl_secs, 1800);
    assert_eq!(s.log_days, 30);
}

#[test]
fn node_id_round_trips() {
    let n: NodeId = "!0a1b2c3d".parse().unwrap();
    assert_eq!(n, NodeId(0x0a1b2c3d));
    assert_eq!(n.to_string(), "!0a1b2c3d");
    assert!("0a1b2c3d".parse::<NodeId>().is_err());
    assert!("!xyz".parse::<NodeId>().is_err());
    assert!("!0a1b2c3d4".parse::<NodeId>().is_err());
}

#[test]
fn node_id_is_a_json_string() {
    let v = serde_json::to_value(NodeId(0xdeadbeef)).unwrap();
    assert_eq!(v, serde_json::json!("!deadbeef"));
    let n: NodeId = serde_json::from_value(v).unwrap();
    assert_eq!(n, NodeId(0xdeadbeef));
}

#[test]
fn store_without_file_gives_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let st = Store::open(dir.path());
    assert_eq!(st.get(), Settings::default());
}

#[test]
fn store_set_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let st = Store::open(dir.path());
    let s = Settings {
        enabled: true,
        mode: Mode::Open,
        allow: vec![NodeId(1), NodeId(0xabcdef01)],
        ..Settings::default()
    };
    st.set(s.clone()).unwrap();
    assert_eq!(st.get(), s);
    assert_eq!(Store::open(dir.path()).get(), s);
}

#[test]
fn broken_file_gives_defaults() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("settings.json"), "{not json").unwrap();
    assert_eq!(Store::open(dir.path()).get(), Settings::default());
}

#[test]
fn concurrent_updates_lose_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let store = std::sync::Arc::new(Store::open(dir.path()));
    let threads: Vec<_> = (0..8u32)
        .map(|t| {
            let store = store.clone();
            std::thread::spawn(move || {
                for i in 0..25u32 {
                    store
                        .update(|s| {
                            s.pins.insert(NodeId(t * 100 + i), "aa".into());
                        })
                        .unwrap();
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    assert_eq!(store.get().pins.len(), 200);
    assert_eq!(Store::open(dir.path()).get().pins.len(), 200);
}
