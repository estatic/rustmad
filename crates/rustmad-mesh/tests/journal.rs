use rustmad_mesh::gate::Reason;
use rustmad_mesh::journal::{Entry, Journal, Outcome};
use rustmad_mesh::settings::NodeId;

fn entry(ts: u64, outcome: Outcome) -> Entry {
    Entry {
        ts,
        from: NodeId(5),
        allowed: true,
        command: "q".into(),
        outcome,
        packets: 1,
        ms: 10,
    }
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

#[test]
fn append_and_tail() {
    let dir = tempfile::tempdir().unwrap();
    let j = Journal::open(dir.path(), 30).unwrap();
    j.append(&entry(now(), Outcome::Llm));
    j.append(&entry(now(), Outcome::Ignored(Reason::NotAllowed)));
    j.append(&entry(now(), Outcome::RateLimited));
    let t = j.tail(2);
    assert_eq!(t.len(), 2);
    assert_eq!(t[0].outcome, Outcome::Ignored(Reason::NotAllowed));
    assert_eq!(t[1].outcome, Outcome::RateLimited);
}

#[test]
fn old_entries_are_dropped_on_open() {
    let dir = tempfile::tempdir().unwrap();
    {
        let j = Journal::open(dir.path(), 30).unwrap();
        j.append(&entry(now() - 31 * 86_400, Outcome::Llm));
        j.append(&entry(now() - 86_400, Outcome::Search));
    }
    let j = Journal::open(dir.path(), 30).unwrap();
    let t = j.tail(10);
    assert_eq!(t.len(), 1);
    assert_eq!(t[0].outcome, Outcome::Search);
}

#[test]
fn broken_lines_are_skipped() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("bbs.log"), "garbage\n").unwrap();
    let j = Journal::open(dir.path(), 30).unwrap();
    j.append(&entry(now(), Outcome::Help));
    assert_eq!(j.tail(10).len(), 1);
}
