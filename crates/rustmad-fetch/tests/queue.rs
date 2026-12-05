use rustmad_fetch::queue::{Queue, KEEP_SECS};
use rustmad_fetch::task::{Request, State};

fn dl(r: &str) -> Request {
    Request::Download {
        r#ref: r.into(),
        url: format!("https://h/{r}"),
        dest: format!("d/{r}"),
        label: None,
    }
}

#[test]
fn duplicate_active_ref_ignored() {
    let d = tempfile::tempdir().unwrap();
    let mut q = Queue::open(d.path()).unwrap();
    assert!(q.add("maps", dl("a"), 1).is_some());
    assert!(q.add("maps", dl("a"), 2).is_none());
    // Same ref of another requester is a different task.
    assert!(q.add("wiki", dl("a"), 3).is_some());
    assert_eq!(q.list().len(), 2);
}

#[test]
fn done_ref_can_be_requested_again() {
    let d = tempfile::tempdir().unwrap();
    let mut q = Queue::open(d.path()).unwrap();
    let id = q.add("maps", dl("a"), 1).unwrap().id;
    q.get_mut(id).unwrap().state = State::Done;
    let id2 = q.add("maps", dl("a"), 2).unwrap().id;
    assert_ne!(id, id2);
    assert_eq!(q.find("maps", "a"), Some(id2));
}

#[test]
fn fifo_order() {
    let d = tempfile::tempdir().unwrap();
    let mut q = Queue::open(d.path()).unwrap();
    let a = q.add("maps", dl("a"), 1).unwrap().id;
    let b = q.add("wiki", dl("b"), 2).unwrap().id;
    assert_eq!(q.next_queued(), Some(a));
    q.get_mut(a).unwrap().state = State::Running;
    assert_eq!(q.active(), Some(a));
    assert_eq!(q.next_queued(), Some(b));
}

#[test]
fn reopen_turns_running_into_queued() {
    let d = tempfile::tempdir().unwrap();
    let mut q = Queue::open(d.path()).unwrap();
    let a = q
        .add(
            "maps",
            Request::Turn {
                r#ref: "t".into(),
                label: "tiles".into(),
                bytes: None,
            },
            1,
        )
        .unwrap()
        .id;
    let b = q.add("maps", dl("b"), 2).unwrap().id;
    q.get_mut(a).unwrap().state = State::Turn;
    q.get_mut(b).unwrap().state = State::Running;
    q.save().unwrap();
    let mut q2 = Queue::open(d.path()).unwrap();
    assert_eq!(q2.get(a).unwrap().state, State::Queued);
    assert_eq!(q2.get(b).unwrap().state, State::Queued);
    assert_eq!(q2.active(), None);
    // New ids continue after the stored ones.
    assert!(q2.add("maps", dl("c"), 3).unwrap().id > b);
}

#[test]
fn prune_after_seven_days() {
    let d = tempfile::tempdir().unwrap();
    let mut q = Queue::open(d.path()).unwrap();
    let a = q.add("maps", dl("a"), 0).unwrap().id;
    let b = q.add("maps", dl("b"), 0).unwrap().id;
    {
        let t = q.get_mut(a).unwrap();
        t.state = State::Done;
        t.finished = Some(10);
    }
    assert!(q.prune(10 + KEEP_SECS).is_empty());
    let gone = q.prune(11 + KEEP_SECS);
    assert_eq!(gone, vec![("maps".to_string(), "a".to_string())]);
    assert!(q.get(a).is_none() && q.get(b).is_some());
}

#[test]
fn control_requests_are_not_tasks() {
    let d = tempfile::tempdir().unwrap();
    let mut q = Queue::open(d.path()).unwrap();
    assert!(q
        .add("maps", Request::Cancel { r#ref: "a".into() }, 1)
        .is_none());
    assert!(q.list().is_empty());
}
