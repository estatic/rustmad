//! The paired peer: name, address, pair key, pinned certificate. File mode 600.

use serde::{Deserialize, Serialize};
use std::io::{self, Write};
use std::path::Path;

/// The own side in the pair: the node that gave the code (`Issuer`) or the node that
/// typed it (`Joiner`). The two sides always differ, so a signed request carries a
/// direction that cannot be reflected to its sender.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Issuer,
    Joiner,
}

impl Role {
    pub fn other(self) -> Role {
        match self {
            Role::Issuer => Role::Joiner,
            Role::Joiner => Role::Issuer,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Issuer => "issuer",
            Role::Joiner => "joiner",
        }
    }
    /// The direction of a request this side sends: `issuer->joiner` or `joiner->issuer`.
    pub fn sending(self) -> String {
        format!("{}->{}", self.as_str(), self.other().as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peer {
    pub name: String,
    pub url: String,
    pub key: [u8; 32],
    /// SHA-256 of the peer's TLS certificate. None: pinned at the first signed call.
    pub cert_sha256: Option<[u8; 32]>,
    pub paired_at: u64,
    /// The own role in this pair.
    pub role: Role,
}

#[derive(Serialize, Deserialize)]
struct PeerFile {
    name: String,
    url: String,
    key: String,
    #[serde(default)]
    cert_sha256: Option<String>,
    paired_at: u64,
    role: Role,
}

impl Peer {
    pub fn key_hex(&self) -> String {
        crate::hex(&self.key)
    }
}

fn arr32(s: &str) -> Option<[u8; 32]> {
    crate::unhex(s)?.try_into().ok()
}

pub fn load(path: &Path) -> Option<Peer> {
    let f: PeerFile = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    Some(Peer {
        key: arr32(&f.key)?,
        cert_sha256: match f.cert_sha256 {
            Some(s) => Some(arr32(&s)?),
            None => None,
        },
        name: f.name,
        url: f.url,
        paired_at: f.paired_at,
        role: f.role,
    })
}

/// Writes a temp file with mode 600, then renames it into place.
pub fn save(path: &Path, p: &Peer) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let f = PeerFile {
        name: p.name.clone(),
        url: p.url.clone(),
        key: p.key_hex(),
        cert_sha256: p.cert_sha256.map(|c| crate::hex(&c)),
        paired_at: p.paired_at,
        role: p.role,
    };
    let tmp = path.with_extension("json.tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut out = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    out.write_all(&serde_json::to_vec_pretty(&f)?)?;
    out.sync_all()?;
    std::fs::rename(&tmp, path)
}

pub fn forget(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        r => r,
    }
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
