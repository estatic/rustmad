//! One answer to a question: a short LLM answer, or found items when the LLM is down.

use crate::core_client::{CoreClient, CoreError};
use crate::i18n::tr;
use crate::session::Hit;
use crate::text::truncate_bytes;
use serde::{Deserialize, Serialize};

/// Most bytes of an LLM answer (spec 6.5).
pub const LLM_MAX_BYTES: usize = 350;
/// Found items in a fallback answer.
const FALLBACK_HITS: u32 = 3;
/// Longest "first sentence" of a found item.
const FIRST_SENTENCE_BYTES: usize = 80;

/// Search scope: allowed nodes get `All`, other nodes `Public`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    All,
    Public,
}

impl Scope {
    pub fn as_str(self) -> &'static str {
        match self {
            Scope::All => "all",
            Scope::Public => "public",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Llm { text: String },
    Hits { text: String, hits: Vec<Hit> },
    Nothing { text: String },
    CoreDown { text: String },
}

impl Answer {
    pub fn text(&self) -> &str {
        match self {
            Answer::Llm { text }
            | Answer::Hits { text, .. }
            | Answer::Nothing { text }
            | Answer::CoreDown { text } => text,
        }
    }
}

/// Up to the first `. `, `! ` or `? ` (the mark kept), else the first 80 bytes.
fn first_sentence(s: &str) -> &str {
    let s = s.trim();
    let end = [". ", "! ", "? "]
        .iter()
        .filter_map(|m| s.find(m).map(|i| i + 1))
        .min();
    let sentence = end.map_or(s, |i| &s[..i]);
    truncate_bytes(sentence, FIRST_SENTENCE_BYTES)
}

/// Something that answers a question (the core, or a fake in tests).
#[async_trait::async_trait]
pub trait Answers: Send + Sync {
    async fn answer(&self, question: &str, scope: Scope, session_id: &str, lang: &str) -> Answer;
}

#[async_trait::async_trait]
impl Answers for Answerer {
    async fn answer(&self, question: &str, scope: Scope, session_id: &str, lang: &str) -> Answer {
        Answerer::answer(self, question, scope, session_id, lang).await
    }
}

pub struct Answerer {
    core: CoreClient,
}

impl Answerer {
    pub fn new(core: CoreClient) -> Self {
        Self { core }
    }

    pub async fn answer(
        &self,
        question: &str,
        scope: Scope,
        session_id: &str,
        lang: &str,
    ) -> Answer {
        let core_down = || Answer::CoreDown {
            text: tr(lang, "core_down"),
        };
        match self.core.ask(question, scope.as_str(), session_id).await {
            Ok(a) if !a.trim().is_empty() => {
                return Answer::Llm {
                    text: truncate_bytes(a.trim(), LLM_MAX_BYTES).to_string(),
                }
            }
            Ok(_) | Err(CoreError::LlmDown) => {}
            Err(CoreError::Down(e)) => {
                eprintln!("rustmad-mesh: core: {e}");
                return core_down();
            }
        }
        let found = match self
            .core
            .search(question, scope.as_str(), FALLBACK_HITS)
            .await
        {
            Ok(h) => h,
            Err(e) => {
                eprintln!("rustmad-mesh: core search: {e:?}");
                return core_down();
            }
        };
        if found.is_empty() {
            return Answer::Nothing {
                text: tr(lang, "nothing_found"),
            };
        }
        let hits: Vec<Hit> = found
            .into_iter()
            .take(FALLBACK_HITS as usize)
            .map(|h| Hit {
                title: h.title,
                text: h.snippet,
            })
            .collect();
        let mut text = tr(lang, "llm_down");
        for (i, h) in hits.iter().enumerate() {
            text.push_str(&format!(
                "\n{}. {}: {}",
                i + 1,
                h.title,
                first_sentence(&h.text)
            ));
        }
        Answer::Hits { text, hits }
    }
}
