//! The queue: FIFO, kept in `<state_dir>/queue.json` (atomic write).

use crate::task::{Kind, Request, State, Task};
use std::path::{Path, PathBuf};

/// Finished tasks stay this long (for the page), then go.
pub const KEEP_SECS: i64 = 7 * 24 * 3600;

pub struct Queue {
    file: PathBuf,
    tasks: Vec<Task>,
    next_id: u64,
}

impl Queue {
    /// Read the queue; a task that was running or holding a turn is queued again.
    pub fn open(state_dir: &Path) -> Result<Queue, String> {
        std::fs::create_dir_all(state_dir).map_err(|e| format!("{}: {e}", state_dir.display()))?;
        let file = state_dir.join("queue.json");
        let mut tasks: Vec<Task> = match std::fs::read(&file) {
            Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{}: {e}", file.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(format!("{}: {e}", file.display())),
        };
        for t in &mut tasks {
            if matches!(t.state, State::Running | State::Turn) {
                t.state = State::Queued;
            }
        }
        let next_id = tasks.iter().map(|t| t.id).max().unwrap_or(0) + 1;
        Ok(Queue {
            file,
            tasks,
            next_id,
        })
    }

    /// Add a download or a turn. `None`: a duplicate of an active task, or not a task.
    pub fn add(&mut self, requester: &str, req: Request, now: i64) -> Option<&Task> {
        let (r, kind, label) = match req {
            Request::Download {
                r#ref,
                url,
                dest,
                label,
            } => {
                let label = label.unwrap_or_else(|| dest.clone());
                (r#ref, Kind::Download { url, dest }, label)
            }
            Request::Turn {
                r#ref,
                label,
                bytes,
            } => (r#ref, Kind::Turn { bytes }, label),
            _ => return None,
        };
        if self
            .tasks
            .iter()
            .any(|t| t.requester == requester && t.r#ref == r && t.state.active())
        {
            return None;
        }
        let total = match &kind {
            Kind::Turn { bytes } => *bytes,
            Kind::Download { .. } => None,
        };
        let id = self.next_id;
        self.next_id += 1;
        self.tasks.push(Task {
            id,
            requester: requester.to_string(),
            r#ref: r,
            kind,
            label,
            state: State::Queued,
            done: 0,
            total,
            created: now,
            started: None,
            finished: None,
            reason: None,
        });
        self.tasks.last()
    }

    pub fn next_queued(&self) -> Option<u64> {
        self.tasks
            .iter()
            .find(|t| t.state == State::Queued)
            .map(|t| t.id)
    }

    /// The task that holds the channel now.
    pub fn active(&self) -> Option<u64> {
        self.tasks
            .iter()
            .find(|t| matches!(t.state, State::Running | State::Turn))
            .map(|t| t.id)
    }

    pub fn get(&self, id: u64) -> Option<&Task> {
        self.tasks.iter().find(|t| t.id == id)
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut Task> {
        self.tasks.iter_mut().find(|t| t.id == id)
    }

    /// The active task with this ref, else the latest one.
    pub fn find(&self, requester: &str, r: &str) -> Option<u64> {
        let mine = || {
            self.tasks
                .iter()
                .filter(|t| t.requester == requester && t.r#ref == r)
        };
        mine()
            .find(|t| t.state.active())
            .or_else(|| mine().max_by_key(|t| t.id))
            .map(|t| t.id)
    }

    /// Drop tasks finished more than [`KEEP_SECS`] ago; their (requester, ref).
    pub fn prune(&mut self, now: i64) -> Vec<(String, String)> {
        let mut gone = Vec::new();
        self.tasks.retain(|t| {
            let old = !t.state.active() && t.finished.is_some_and(|f| now - f > KEEP_SECS);
            if old {
                gone.push((t.requester.clone(), t.r#ref.clone()));
            }
            !old
        });
        gone
    }

    pub fn list(&self) -> &[Task] {
        &self.tasks
    }

    pub fn save(&self) -> Result<(), String> {
        let tmp = self.file.with_extension("json.tmp");
        let body = serde_json::to_vec_pretty(&self.tasks).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, body).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &self.file).map_err(|e| format!("{}: {e}", self.file.display()))
    }
}
