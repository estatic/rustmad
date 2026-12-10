//! BBS commands: one short text from a node.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// `help` or `?`.
    Help,
    /// Any other text: a question for the library.
    Question(String),
    /// `1`–`3`: the next piece of found item N.
    More(u8),
    /// `+`: the rest of the last answer.
    Continue,
    /// Nothing but spaces.
    Empty,
}

pub fn parse(text: &str) -> Command {
    let t = text.trim();
    match t {
        "" => Command::Empty,
        "?" => Command::Help,
        "+" => Command::Continue,
        "1" | "2" | "3" => Command::More(t.parse().unwrap_or(1)),
        _ if t.eq_ignore_ascii_case("help") => Command::Help,
        _ => Command::Question(t.to_string()),
    }
}
