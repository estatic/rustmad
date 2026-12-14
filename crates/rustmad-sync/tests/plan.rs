mod common;
use common::serve_with;
use rustmad_sync::peer::{self, Peer, Role};

const BOOKS: &str = "[[kinds]]\nkind = \"books\"\ndir = \"{dir}/library\"\n";

#[tokio::test]
async fn plan_sums_sizes_per_kind() {
    let home = serve_with("home", BOOKS).await;
    let lib = home.dir.path().join("library");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::write(lib.join("a.zim"), vec![1u8; 10]).unwrap();
    std::fs::write(lib.join("b.zim"), vec![2u8; 20]).unwrap();
    // Not a book: an upload of the same folder.
    std::fs::write(lib.join("c.pdf"), vec![3u8; 40]).unwrap();
    let p = Peer {
        name: "home".into(),
        url: home.base.clone(),
        key: [7u8; 32],
        cert_sha256: None,
        paired_at: 1,
        role: Role::Joiner,
    };
    peer::save(
        &home.state.cfg.peer_file,
        &Peer {
            name: "laptop".into(),
            url: "http://127.0.0.1:9".into(),
            role: Role::Issuer,
            ..p.clone()
        },
    )
    .unwrap();
    let conn = rustmad_sync::run::conn_to(&p, 0).await.unwrap();
    let kinds = vec!["books".to_string(), "uploads".to_string()];
    let v = rustmad_sync::plan::plan(&conn, &kinds).await;
    let b = &v["kinds"]["books"];
    assert_eq!(b["bytes"], 30);
    let items = b["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["id"], "a.zim");
    assert_eq!(items[1]["id"], "b.zim");
    assert_eq!(items[1]["title"], "b.zim");
    assert_eq!(items[1]["bytes"], 20);
    // The home node has no uploads kind: it is not offered.
    assert!(v["kinds"].get("uploads").is_none(), "{v}");
    assert!(v["kinds"].get("maps").is_none(), "{v}");
}

#[test]
fn model_role_from_id() {
    assert_eq!(rustmad_sync::plan::model_role("chat/qwen-7b.gguf"), "chat");
    assert_eq!(
        rustmad_sync::plan::model_role("embed/bge-m3-latest.gguf"),
        "embed"
    );
}

#[test]
fn summary_lines_for_the_shell() {
    let v = serde_json::json!({"kinds": {
        "books": {"bytes": 30, "items": [{"id": "a.zim", "title": "a.zim", "bytes": 10}, {"id": "b.zim", "title": "b.zim", "bytes": 20}]},
        "models": {"bytes": 7516192768u64, "items": [{"id": "chat/qwen-7b.gguf", "role": "chat", "bytes": 7516192768u64}]},
        "wiki": {"bytes": 0, "items": [{"id": "Main"}]}
    }});
    assert_eq!(
        rustmad_sync::plan::summary(&v),
        "kind\tbooks\t30\t2\nkind\tmodels\t7516192768\t1\nmodel\tchat\t7516192768\tchat/qwen-7b.gguf\nkind\twiki\t0\t1\n"
    );
}
