//! Лексическая часть гибридного поиска (задача B.6).
//! Основы слов (Snowball ru/en) → разреженный вектор BM25 для Qdrant.
//! IDF считает Qdrant (`modifier: idf`); здесь только TF с насыщением.

use rust_stemmers::{Algorithm, Stemmer};
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// Насыщение TF (как k1 в BM25).
const K1: f32 = 1.2;
/// Слово заголовка считается за столько вхождений.
const TITLE_WEIGHT: f32 = 3.0;

/// Частые служебные слова. IDF их и так гасит; здесь — чтобы не тратить место.
const STOPWORDS: &[&str] = &[
    "и",
    "в",
    "во",
    "на",
    "не",
    "что",
    "с",
    "со",
    "по",
    "для",
    "это",
    "как",
    "из",
    "к",
    "ко",
    "от",
    "о",
    "об",
    "а",
    "но",
    "или",
    "же",
    "при",
    "такое",
    "такой",
    "такая",
    "такие",
    "ли",
    "бы",
    "то",
    "у",
    "до",
    "за",
    "под",
    "над",
    "его",
    "ее",
    "их",
    "он",
    "она",
    "оно",
    "они",
    "который",
    "которая",
    "которые",
    "the",
    "of",
    "and",
    "to",
    "in",
    "is",
    "a",
    "an",
    "what",
];

/// Разреженный вектор Qdrant: индексы по возрастанию, без повторов.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SparseVector {
    pub indices: Vec<u32>,
    pub values: Vec<f32>,
}

impl SparseVector {
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }
}

fn stemmers() -> &'static (Stemmer, Stemmer) {
    static S: OnceLock<(Stemmer, Stemmer)> = OnceLock::new();
    S.get_or_init(|| {
        (
            Stemmer::create(Algorithm::Russian),
            Stemmer::create(Algorithm::English),
        )
    })
}

/// Основы слов текста по порядку. Регистр и «ё» приводятся; служебные слова и
/// одиночные символы отбрасываются; числа остаются как есть.
pub fn tokens(text: &str) -> Vec<String> {
    let (ru, en) = stemmers();
    let lower = text.to_lowercase().replace('ё', "е");
    lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 2 && !STOPWORDS.contains(w))
        .map(|w| {
            if w.chars().all(|c| c.is_ascii_digit()) {
                w.to_string()
            } else if w.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c)) {
                ru.stem(w).into_owned()
            } else if w.chars().all(|c| c.is_ascii_alphabetic()) {
                en.stem(w).into_owned()
            } else {
                w.to_string()
            }
        })
        .collect()
}

/// Индекс слова в разреженном векторе: FNV‑1a, 32 бита.
pub fn term_id(stem: &str) -> u32 {
    let mut h: u32 = 0x811c9dc5;
    for b in stem.bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

fn to_vector(tf: BTreeMap<u32, f32>, weight: impl Fn(f32) -> f32) -> SparseVector {
    let (indices, values) = tf.into_iter().map(|(i, t)| (i, weight(t))).unzip();
    SparseVector { indices, values }
}

/// Вектор документа: текст фрагмента и заголовки статей (вес ×3).
pub fn doc_vector(text: &str, titles: &[&str]) -> SparseVector {
    let mut tf: BTreeMap<u32, f32> = BTreeMap::new();
    for t in tokens(text) {
        *tf.entry(term_id(&t)).or_default() += 1.0;
    }
    for title in titles {
        for t in tokens(title) {
            *tf.entry(term_id(&t)).or_default() += TITLE_WEIGHT;
        }
    }
    to_vector(tf, |t| t * (K1 + 1.0) / (t + K1))
}

/// Вектор запроса: каждое слово с весом 1 (повторы не усиливают).
/// Доля основ запроса, которые есть в заголовке или тексте (0..1). Пустой запрос — 0.
pub fn coverage(query: &str, title: &str, text: &str) -> f32 {
    let q: std::collections::HashSet<String> = tokens(query).into_iter().collect();
    if q.is_empty() {
        return 0.0;
    }
    let doc: std::collections::HashSet<String> =
        tokens(title).into_iter().chain(tokens(text)).collect();
    q.iter().filter(|t| doc.contains(*t)).count() as f32 / q.len() as f32
}

pub fn query_vector(query: &str) -> SparseVector {
    let tf: BTreeMap<u32, f32> = tokens(query).iter().map(|t| (term_id(t), 1.0)).collect();
    to_vector(tf, |_| 1.0)
}
