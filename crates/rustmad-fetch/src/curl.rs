//! Downloads with the `curl` program. Link, login and options go in a curl config on
//! stdin (`-K -`), so no secret is on the command line.

use crate::config::Credential;
use std::ffi::OsStr;
use std::path::Path;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// curl config quoting: `"…"` with `\` and `"` escaped; no line breaks.
fn quote(s: &str) -> Result<String, String> {
    if s.chars().any(|c| c == '\n' || c == '\r') {
        return Err("line break in a curl option".into());
    }
    Ok(format!(
        "\"{}\"",
        s.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

/// The authority of a link: from `://` to the first `/`, `?` or `#` (as curl reads it).
fn authority(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    Some(&rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())])
}

/// Host of a link (no user info, no port).
pub fn host(url: &str) -> Option<String> {
    let auth = authority(url)?;
    let h = auth.rsplit_once('@').map_or(auth, |(_, h)| h);
    let h = if let Some(v6) = h.strip_prefix('[') {
        v6.split(']').next().unwrap_or("")
    } else {
        h.split(':').next().unwrap_or("")
    };
    (!h.is_empty()).then(|| h.to_ascii_lowercase())
}

/// The curl config for `url`: the login of its host (from `creds`, only over a scheme the
/// login allows) and the rate limit.
pub fn config_text(
    url: &str,
    creds: &[Credential],
    limit_rate: Option<&str>,
) -> Result<String, String> {
    if authority(url).is_some_and(|a| a.contains('\\')) {
        return Err("a backslash in the link host".into());
    }
    let mut out = format!("url = {}\n", quote(url)?);
    let h = host(url);
    let scheme = crate::task::scheme(url).unwrap_or_default();
    let login = creds
        .iter()
        .find(|c| Some(c.host.to_ascii_lowercase()) == h && c.allows(&scheme));
    if let Some(c) = login {
        if let Some(f) = &c.password_file {
            let pw = std::fs::read_to_string(f)
                .map_err(|e| format!("password_file for {}: {e}", c.host))?;
            out += &format!(
                "user = {}\n",
                quote(&format!("{}:{}", c.user, pw.trim_end_matches(['\n', '\r'])))?
            );
        } else if let Some(k) = &c.key_file {
            out += &format!("user = {}\n", quote(&format!("{}:", c.user))?);
            out += &format!("key = {}\n", quote(&k.to_string_lossy())?);
        }
    }
    if let Some(r) = limit_rate {
        out += &format!("limit-rate = {}\n", quote(r)?);
    }
    Ok(out)
}

/// Command line of a download into `part` (resume, retries, stall abort).
pub fn args(part: &Path) -> Vec<String> {
    [
        "-sS",
        "-L",
        "--fail",
        "--connect-timeout",
        "60",
        "-C",
        "-",
        "--retry",
        "5",
        "--retry-delay",
        "5",
        "--speed-limit",
        "1",
        "--speed-time",
        "120",
        "-o",
    ]
    .iter()
    .map(|s| s.to_string())
    .chain([part.to_string_lossy().into_owned(), "-K".into(), "-".into()])
    .collect()
}

/// Size of the file behind the link (`Content-Length` of the last answer); `None` — unknown.
/// Gives up after `max` (a silent server must not hold the queue).
pub async fn probe(curl: &Path, cfg_text: &str, max: Duration) -> Result<Option<u64>, String> {
    let secs = max.as_secs().max(1).to_string();
    let a: Vec<&OsStr> = ["-sSIL", "--fail", "--max-time", &secs, "-K", "-"]
        .into_iter()
        .map(OsStr::new)
        .collect();
    // The timer is a second guard: dropping the future kills the process group.
    let out = tokio::time::timeout(
        max + Duration::from_secs(2),
        rustmad_proc::output_with_stdin(curl, &a, cfg_text.as_bytes().to_vec()),
    )
    .await
    .map_err(|_| "probe timed out".to_string())?
    .map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&out).lines().rev().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim()
            .eq_ignore_ascii_case("content-length")
            .then(|| v.trim().parse().ok())?
    }))
}

/// Download into `part` (resumes an existing `part`). Cancel → the group is killed,
/// `Err("cancelled")`.
pub async fn download(
    curl: &Path,
    cfg_text: &str,
    part: &Path,
    cancel: &CancellationToken,
) -> Result<(), String> {
    let a = args(part);
    let a: Vec<&OsStr> = a.iter().map(OsStr::new).collect();
    let child = rustmad_proc::spawn_group_with_stdin(curl, &a, cfg_text.as_bytes().to_vec())
        .map_err(|e| e.to_string())?;
    tokio::select! {
        r = child.wait() => r.map_err(|e| e.to_string()),
        // Dropping the wait future drops the child: the whole group gets SIGKILL.
        _ = cancel.cancelled() => Err("cancelled".into()),
    }
}

/// Check the size and move `part` to `target`; the bytes. A short file stays as `part`.
pub fn finish(part: &Path, target: &Path, total: Option<u64>) -> Result<u64, String> {
    let n = std::fs::metadata(part)
        .map_err(|e| format!("{}: {e}", part.display()))?
        .len();
    if let Some(t) = total {
        if n != t {
            return Err(format!("got {n} bytes of {t}"));
        }
    }
    std::fs::rename(part, target).map_err(|e| format!("{}: {e}", target.display()))?;
    Ok(n)
}
