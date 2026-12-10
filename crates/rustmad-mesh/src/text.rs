//! Cutting answers into radio packets: UTF-8 safe, on word boundaries where possible.

/// The packets of one answer and the text that did not fit (sent on `+`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packets {
    pub parts: Vec<String>,
    pub rest: Option<String>,
}

/// The longest char boundary ≤ `max`.
fn floor_boundary(s: &str, max: usize) -> usize {
    let mut i = max.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// At most `max` bytes: cut after the last whole word; a single word longer than `max`
/// is cut on a char boundary. No trailing space.
pub fn truncate_bytes(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let cut = floor_boundary(s, max);
    let head = &s[..cut];
    let at_word_end = s[cut..].starts_with(char::is_whitespace);
    if !at_word_end {
        if let Some(ws) = head.rfind(char::is_whitespace) {
            let words = head[..ws].trim_end();
            if !words.is_empty() {
                return words;
            }
        }
    }
    head.trim_end()
}

/// One chunk of at most `cap` bytes (at least one char) and the rest of the text.
fn take(s: &str, cap: usize) -> (&str, &str) {
    let mut head = truncate_bytes(s, cap);
    if head.is_empty() {
        let first = s.chars().next().map_or(0, char::len_utf8);
        head = &s[..first];
    }
    let tail = &s[head.len()..];
    let tail = if tail.starts_with(char::is_whitespace) {
        tail.trim_start()
    } else {
        tail
    };
    (head, tail)
}

/// All chunks of `text` with room for a mark of `mark_len` bytes.
fn chunks(text: &str, packet_bytes: usize, mark_len: usize) -> Vec<&str> {
    let cap = packet_bytes.saturating_sub(mark_len).max(1);
    let mut out = Vec::new();
    let mut s = text;
    while !s.is_empty() {
        let (head, tail) = take(s, cap);
        out.push(head);
        s = tail;
    }
    out
}

fn mark_len(n: usize) -> usize {
    format!("{n}/{n} ").len()
}

/// Cuts `text` into packets of at most `packet_bytes`, marked `1/3 ` when there are
/// several. Only `max_packets` are returned; the remaining text goes to `rest`.
pub fn split_packets(text: &str, packet_bytes: usize, max_packets: usize) -> Packets {
    let text = text.trim();
    if text.is_empty() {
        return Packets {
            parts: Vec::new(),
            rest: None,
        };
    }
    if text.len() <= packet_bytes {
        return Packets {
            parts: vec![text.to_string()],
            rest: None,
        };
    }
    // The mark length depends on the packet count: count with a guess, then recount.
    let mut guess = 2;
    let mut all = chunks(text, packet_bytes, mark_len(guess));
    while mark_len(all.len()) > mark_len(guess) {
        guess = all.len();
        all = chunks(text, packet_bytes, mark_len(guess));
    }
    let n = all.len();
    let keep = max_packets.min(n);
    let parts = all[..keep]
        .iter()
        .enumerate()
        .map(|(i, c)| format!("{}/{n} {c}", i + 1))
        .collect();
    let rest = (keep < n).then(|| {
        // Offset of the first unsent chunk inside `text`.
        let start = all[keep].as_ptr() as usize - text.as_ptr() as usize;
        text[start..].to_string()
    });
    Packets { parts, rest }
}
