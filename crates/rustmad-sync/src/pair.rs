//! One-time pair codes: 8 characters, 10 minutes, one node, at most 5 tries.

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// No look-alike characters (no I, L, O, 0, 1).
pub const ALPHABET: &str = "ABCDEFGHJKMNPQRSTUVWXYZ23456789";
pub const CODE_LEN: usize = 8;
pub const TTL: Duration = Duration::from_secs(600);
pub const MAX_TRIES: u32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairError {
    Expired,
    Wrong,
    TooManyTries,
    NoCode,
}

impl PairError {
    /// The word in the HTTP answer (`{"error": …}`).
    pub fn word(self) -> &'static str {
        match self {
            PairError::Expired => "expired",
            PairError::Wrong => "wrong",
            PairError::TooManyTries => "burned",
            PairError::NoCode => "none",
        }
    }
}

struct Active {
    code: String,
    issued: Instant,
    wrong: u32,
}

#[derive(Default)]
pub struct Codes {
    active: Mutex<Option<Active>>,
}

impl Codes {
    /// A new code; it replaces the old one.
    pub fn issue(&self, now: Instant) -> String {
        let code = random_code();
        *self.active.lock().unwrap() = Some(Active {
            code: code.clone(),
            issued: now,
            wrong: 0,
        });
        code
    }

    /// Spaces are ignored and letters may be lower case.
    pub fn redeem(&self, typed: &str, now: Instant) -> Result<(), PairError> {
        let typed: String = typed
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_uppercase();
        let mut g = self.active.lock().unwrap();
        let Some(a) = g.as_mut() else {
            return Err(PairError::NoCode);
        };
        if now.saturating_duration_since(a.issued) > TTL {
            *g = None;
            return Err(PairError::Expired);
        }
        if crate::ct_eq(typed.as_bytes(), a.code.as_bytes()) {
            *g = None;
            return Ok(());
        }
        a.wrong += 1;
        if a.wrong >= MAX_TRIES {
            *g = None;
            return Err(PairError::TooManyTries);
        }
        Err(PairError::Wrong)
    }
}

fn random_code() -> String {
    let alphabet = ALPHABET.as_bytes();
    let n = alphabet.len();
    let limit = (256 / n * n) as u8; // rejection sampling: no bias
    let mut out = String::with_capacity(CODE_LEN);
    while out.len() < CODE_LEN {
        let mut b = [0u8; 16];
        getrandom::getrandom(&mut b).expect("random");
        for x in b {
            if x < limit && out.len() < CODE_LEN {
                out.push(alphabet[x as usize % n] as char);
            }
        }
    }
    out
}
