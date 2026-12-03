use rustmad_core::cli::{parse, Command, Direction};
use std::path::PathBuf;

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

#[test]
fn cli_no_args_serves_default_config() {
    assert_eq!(
        parse(&args(&[])),
        Ok(Command::Serve(PathBuf::from("rustmad.toml")))
    );
    assert_eq!(
        parse(&args(&["/x.toml"])),
        Ok(Command::Serve(PathBuf::from("/x.toml")))
    );
}

#[test]
fn cli_rebuild_index_all_or_one() {
    assert_eq!(
        parse(&args(&["rebuild-index"])),
        Ok(Command::RebuildIndex {
            collection: None,
            config: PathBuf::from("rustmad.toml")
        })
    );
    assert_eq!(
        parse(&args(&["rebuild-index", "--collection", "wiki", "/c.toml"])),
        Ok(Command::RebuildIndex {
            collection: Some("wiki".into()),
            config: PathBuf::from("/c.toml")
        })
    );
    assert!(parse(&args(&["rebuild-index", "--collection"])).is_err());
    assert!(parse(&args(&["rebuild-index", "--bogus"])).is_err());
}

#[test]
fn cli_migrate_index_needs_from_qdrant() {
    assert_eq!(
        parse(&args(&["migrate-index", "--from-qdrant"])),
        Ok(Command::MigrateIndex {
            direction: Direction::FromQdrant,
            collection: None,
            switch: false,
            config: PathBuf::from("rustmad.toml")
        })
    );
    assert_eq!(
        parse(&args(&[
            "migrate-index",
            "--from-qdrant",
            "--collection",
            "library",
            "/c.toml"
        ])),
        Ok(Command::MigrateIndex {
            direction: Direction::FromQdrant,
            collection: Some("library".into()),
            switch: false,
            config: PathBuf::from("/c.toml")
        })
    );
    assert!(parse(&args(&["migrate-index"])).is_err());
    assert_eq!(
        parse(&args(&[
            "migrate-index",
            "--to-qdrant",
            "--switch",
            "/c.toml"
        ])),
        Ok(Command::MigrateIndex {
            direction: Direction::ToQdrant,
            collection: None,
            switch: true,
            config: PathBuf::from("/c.toml")
        })
    );
    assert!(parse(&args(&["migrate-index", "--to-qdrant", "--from-qdrant"])).is_err());
}

#[test]
fn check_index_args() {
    assert_eq!(
        parse(&args(&["check-index"])),
        Ok(Command::CheckIndex {
            collection: None,
            nprobe: vec![16, 32, 64, 128, 256],
            config: PathBuf::from("rustmad.toml")
        })
    );
    assert_eq!(
        parse(&args(&[
            "check-index",
            "--nprobe",
            "8,64",
            "--collection",
            "library",
            "/c.toml"
        ])),
        Ok(Command::CheckIndex {
            collection: Some("library".into()),
            nprobe: vec![8, 64],
            config: PathBuf::from("/c.toml")
        })
    );
    assert!(parse(&args(&["check-index", "--nprobe", "0"])).is_err());
    assert!(parse(&args(&["check-index", "--nprobe", "x"])).is_err());
}
