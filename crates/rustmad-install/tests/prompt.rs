use rustmad_install::answers::{parse_args, Mode};
use rustmad_install::prompt::{ask_answers, Prompter};
use std::io::Cursor;

fn run(input: &str, flags: &[&str]) -> (rustmad_install::answers::Answers, String) {
    let f = parse_args(&flags.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap();
    let mut out = Vec::new();
    let a = {
        let mut p = Prompter::new(Cursor::new(input.as_bytes().to_vec()), &mut out);
        ask_answers(&f, &mut p).unwrap()
    };
    (a, String::from_utf8(out).unwrap())
}

#[test]
fn asks_language_first_then_uses_it() {
    // 1 = English; 2 = local; then Enter for every default; n = no wiki;
    // Enter = no MQTT broker (no components); Enter = disk index.
    let (a, out) = run("1\n2\n\n\n\n\nn\n\n\n", &["--dir=/tmp/rm"]);
    assert!(a.mqtt.is_none() && a.components.is_empty());
    assert_eq!(a.lang, "en");
    assert_eq!(a.mode, Mode::Local);
    assert_eq!(a.provider_url, "http://localhost:11434");
    assert!(a.assistant);
    assert!(!a.wiki);
    let first = out.lines().next().unwrap();
    assert!(first.contains("Language"), "{out}");
    assert!(out.contains("Deployment mode"), "{out}");
    assert!(
        !out.contains("Способ"),
        "questions after the language are in English: {out}"
    );
}

#[test]
fn flags_skip_questions() {
    let (a, out) = run(
        "",
        &[
            "--lang=ru",
            "--mode=docker",
            "--dir=/x",
            "--provider-url=http://o",
            "--chat-model=m",
            "--embed-model=e",
            "--no-wiki",
            "--no-assistant",
            "--no-components",
            "--index=disk",
        ],
    );
    assert_eq!(
        (a.lang.as_str(), a.mode, a.wiki, a.assistant),
        ("ru", Mode::Docker, false, false)
    );
    assert!(out.is_empty(), "{out}");
}

#[test]
fn bad_choice_is_asked_again() {
    let (a, out) = run(
        "9\nx\n1\n\n",
        &[
            "--mode=docker",
            "--dir=/x",
            "--provider-url=u",
            "--chat-model=m",
            "--embed-model=e",
            "--no-wiki",
            "--no-assistant",
            "--no-components",
        ],
    );
    assert_eq!(a.lang, "en");
    assert_eq!(out.matches("Language").count(), 3, "{out}");
}

#[test]
fn asks_broker_then_maps() {
    let (a, out) = run(
        "10.10.0.5\n\nbob\n\n\n",
        &[
            "--lang=en",
            "--mode=docker",
            "--dir=/x",
            "--provider-url=u",
            "--chat-model=m",
            "--embed-model=e",
            "--no-wiki",
            "--no-assistant",
        ],
    );
    let m = a.mqtt.expect("broker");
    assert_eq!(
        (m.host.as_str(), m.port, m.user.as_str()),
        ("10.10.0.5", 1883, "bob")
    );
    assert_eq!(a.components, ["maps"]);
    assert!(out.contains("MQTT broker host"), "{out}");
    assert!(
        !out.to_lowercase().contains("password"),
        "password is not asked here: {out}"
    );
}

#[test]
fn catalogs_have_same_keys() {
    let ru = rustmad_install::i18n::keys("ru");
    let en = rustmad_install::i18n::keys("en");
    assert!(!ru.is_empty());
    assert_eq!(ru, en);
}
