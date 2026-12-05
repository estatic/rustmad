//! Run external programs directly (no shell) in their own process group.
//!
//! Wrapper scripts start the real work as child processes, so a stop (timeout, cancel,
//! drop) sends SIGKILL to the whole group. Used by the core (transcription) and by
//! components (map extracts).

use std::ffi::OsStr;
use std::path::Path;
use std::process::Stdio;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ProcError {
    #[error("program not found: {0}")]
    Missing(String),
    #[error("{program} failed: {stderr}")]
    Failed { program: String, stderr: String },
    #[error("did not finish in {0} s")]
    Timeout(u64),
    #[error("process io: {0}")]
    Io(String),
}

/// Kills the process group on drop, unless disarmed (`0 = None`).
struct GroupKill(Option<i32>);

impl GroupKill {
    fn kill(&mut self) {
        #[cfg(unix)]
        if let Some(pgid) = self.0.take() {
            // SAFETY: kill(2) takes no pointers; a negative pid addresses the group.
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
        // Windows: no process groups here; `kill_on_drop` stops the direct child.
        #[cfg(not(unix))]
        let _ = self.0.take();
    }
}

impl Drop for GroupKill {
    fn drop(&mut self) {
        self.kill();
    }
}

/// A running program in its own process group.
pub struct GroupChild {
    name: String,
    child: Child,
    group: GroupKill,
}

/// Start `program` in a new process group; stdout is discarded, stderr is kept for errors.
pub fn spawn_group(program: &Path, args: &[&OsStr]) -> Result<GroupChild, ProcError> {
    spawn(program, args, None, false)
}

/// As [`spawn_group`], and `stdin` is written to the child, then closed (secrets go this
/// way, not on the command line).
pub fn spawn_group_with_stdin(
    program: &Path,
    args: &[&OsStr],
    stdin: Vec<u8>,
) -> Result<GroupChild, ProcError> {
    spawn(program, args, Some(stdin), false)
}

/// Run `program` in its own group with `stdin`; its stdout on success.
pub async fn output_with_stdin(
    program: &Path,
    args: &[&OsStr],
    stdin: Vec<u8>,
) -> Result<Vec<u8>, ProcError> {
    let mut c = spawn(program, args, Some(stdin), true)?;
    let mut out = Vec::new();
    if let Some(mut s) = c.child.stdout.take() {
        s.read_to_end(&mut out)
            .await
            .map_err(|e| ProcError::Io(e.to_string()))?;
    }
    c.wait().await?;
    Ok(out)
}

fn spawn(
    program: &Path,
    args: &[&OsStr],
    stdin: Option<Vec<u8>>,
    stdout: bool,
) -> Result<GroupChild, ProcError> {
    let name = program.display().to_string();
    let mut cmd = Command::new(program);
    #[cfg(unix)]
    cmd.process_group(0);
    cmd.args(args)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(if stdout {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // ETXTBSY: a script that was just written can be held open for writing for a moment
    // by another thread's fork (before its exec). A short retry is the usual cure.
    let mut tries = 0;
    let spawned = loop {
        match cmd.spawn() {
            Err(e) if e.raw_os_error() == Some(26) && tries < 3 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            other => break other,
        }
    };
    let mut child = spawned.map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied => {
            ProcError::Missing(name.clone())
        }
        _ => ProcError::Io(e.to_string()),
    })?;
    if let (Some(data), Some(mut pipe)) = (stdin, child.stdin.take()) {
        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            let _ = pipe.write_all(&data).await;
            // Dropping the pipe closes the child's stdin.
        });
    }
    let group = GroupKill(child.id().and_then(|p| i32::try_from(p).ok()));
    Ok(GroupChild { name, child, group })
}

impl GroupChild {
    /// SIGKILL to the whole group (no-op after exit).
    pub fn kill(&mut self) {
        self.group.kill();
    }

    /// Wait for the exit. Non-zero exit or a signal → `Failed` with the stderr tail.
    pub async fn wait(mut self) -> Result<(), ProcError> {
        let mut err = Vec::new();
        if let Some(mut s) = self.child.stderr.take() {
            let _ = s.read_to_end(&mut err).await;
        }
        let status = self
            .child
            .wait()
            .await
            .map_err(|e| ProcError::Io(e.to_string()))?;
        // Exited by itself: leave the group alone (its id may be reused).
        self.group.0 = None;
        if status.success() {
            return Ok(());
        }
        Err(ProcError::Failed {
            program: std::mem::take(&mut self.name),
            stderr: tail(&String::from_utf8_lossy(&err), 300),
        })
    }
}

/// Run `program` to the end. The caller adds a timeout (`tokio::time::timeout`); a drop
/// of this future kills the group.
pub async fn run(program: &Path, args: &[&OsStr]) -> Result<(), ProcError> {
    spawn_group(program, args)?.wait().await
}

/// The last `n` characters of the trimmed text.
fn tail(s: &str, n: usize) -> String {
    let t = s.trim();
    let skip = t.chars().count().saturating_sub(n);
    t.chars().skip(skip).collect()
}
