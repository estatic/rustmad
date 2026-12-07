//! Choice of the search index: flags, prompt, config, compose, change steps.

use rustmad_install::answers::{parse_args, Answers, IndexChoice, Mode};
use rustmad_install::compose::{render_compose, QDRANT_IMAGE};
use rustmad_install::config::{index_change, index_steps, render_config};
use rustmad_install::prompt::{ask_answers, Prompter};
use std::io::Cursor;

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

fn answers(mode: Mode, index: IndexChoice, qdrant_url: Option<&str>) -> Answers {
    let mut a = Answers::from_defaults(&parse_args(&args(&["--yes", "--dir=/tmp/rm"])).unwrap());
    a.mode = mode;
    a.index = index;
    a.qdrant_url = qdrant_url.map(str::to_string);
    a
}

fn backend(cfg: &str) -> String {
    let v: toml::Value = toml::from_str(cfg).unwrap();
    v["index"]["backend"].as_str().unwrap().to_string()
}

fn qdrant_url(cfg: &str) -> String {
    let v: toml::Value = toml::from_str(cfg).unwrap();
    v["qdrant_url"].as_str().unwrap().to_string()
}

#[test]
fn index_flags() {
    let f = parse_args(&args(&["--index=qdrant", "--qdrant-url=http://q:6333"])).unwrap();
    assert_eq!(f.index, Some(IndexChoice::Qdrant));
    assert_eq!(f.qdrant_url.as_deref(), Some("http://q:6333"));
    assert!(parse_args(&args(&["--index=elastic"])).is_err());
    let d = Answers::from_defaults(&parse_args(&args(&["--yes"])).unwrap());
    assert_eq!(d.index, IndexChoice::Disk);
}

#[test]
fn docker_qdrant_adds_the_service() {
    let a = answers(Mode::Docker, IndexChoice::Qdrant, None);
    let cfg = render_config(&a, None);
    assert_eq!(backend(&cfg), "qdrant");
    assert_eq!(qdrant_url(&cfg), "http://qdrant:6333");
    let (compose, _) = render_compose(&a, &cfg);
    assert!(compose.contains("  qdrant:\n"), "{compose}");
    assert!(
        compose.contains(&format!("image: {QDRANT_IMAGE}")),
        "{compose}"
    );
    assert_eq!(QDRANT_IMAGE, "qdrant/qdrant:v1.19.1");
    assert!(compose.contains("depends_on:\n      - qdrant"), "{compose}");
    assert!(compose.contains("  qdrant-data:\n"), "{compose}");
    assert!(
        !compose.contains("6333:6333"),
        "no published Qdrant port: {compose}"
    );
}

#[test]
fn docker_disk_has_no_qdrant() {
    let a = answers(Mode::Docker, IndexChoice::Disk, None);
    let cfg = render_config(&a, None);
    assert_eq!(backend(&cfg), "disk");
    let (compose, _) = render_compose(&a, &cfg);
    assert!(!compose.contains("qdrant"), "{compose}");
}

#[test]
fn local_qdrant_needs_a_url() {
    let a = answers(Mode::Local, IndexChoice::Qdrant, None);
    assert!(a.validate().is_err());
    let a = answers(
        Mode::Local,
        IndexChoice::Qdrant,
        Some("http://10.0.0.5:6333"),
    );
    assert!(a.validate().is_ok());
    let cfg = render_config(&a, None);
    assert_eq!(qdrant_url(&cfg), "http://10.0.0.5:6333");
    assert_eq!(backend(&cfg), "qdrant");
    assert!(answers(Mode::Local, IndexChoice::Disk, None)
        .validate()
        .is_ok());
}

#[test]
fn prompt_asks_index_and_qdrant_url() {
    let f = parse_args(&args(&["--dir=/tmp/rm"])).unwrap();
    let mut out = Vec::new();
    // English; local; provider, chat, embed, assistant, wiki — defaults; no MQTT broker;
    // index 2 (Qdrant); URL default.
    let input = "1\n2\n\n\n\n\n\n\n2\n\n";
    let a = {
        let mut p = Prompter::new(Cursor::new(input.as_bytes().to_vec()), &mut out);
        ask_answers(&f, &mut p).unwrap()
    };
    assert_eq!(a.index, IndexChoice::Qdrant);
    assert_eq!(a.qdrant_url.as_deref(), Some("http://localhost:6333"));
    assert!(String::from_utf8(out).unwrap().contains("Search index"));
}

#[test]
fn change_keeps_the_old_backend_and_gives_steps() {
    let old = render_config(&answers(Mode::Docker, IndexChoice::Qdrant, None), None);
    let a = answers(Mode::Docker, IndexChoice::Disk, None);
    let cfg = render_config(&a, Some(&old));
    assert_eq!(
        backend(&cfg),
        "qdrant",
        "the migration switches, not the installer"
    );
    assert_eq!(
        index_change(&a, Some(&old)),
        Some((IndexChoice::Qdrant, IndexChoice::Disk))
    );
    assert_eq!(index_change(&a, None), None);
    let (compose, _) = render_compose(&a, &cfg);
    assert!(
        compose.contains("  qdrant:\n"),
        "Qdrant stays until the switch: {compose}"
    );
    let steps = index_steps(&a, IndexChoice::Qdrant, IndexChoice::Disk).join("\n");
    assert!(
        steps.contains("docker compose run --rm core rustmad-core migrate-index --from-qdrant"),
        "{steps}"
    );
    let back = index_steps(&a, IndexChoice::Disk, IndexChoice::Qdrant).join("\n");
    assert!(back.contains("docker compose stop core"), "{back}");
    assert!(back.contains("--to-qdrant"), "{back}");
    let local = answers(Mode::Local, IndexChoice::Disk, None);
    let l = index_steps(&local, IndexChoice::Qdrant, IndexChoice::Disk).join("\n");
    // The installer writes the config path with the host separator.
    let cfg_path = std::path::Path::new("/tmp/rm").join("rustmad.toml");
    assert!(
        l.contains(&format!(
            "rustmad-core migrate-index --from-qdrant --switch {}",
            cfg_path.display()
        )),
        "{l}"
    );
}
