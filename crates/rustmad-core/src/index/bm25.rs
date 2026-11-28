//! Поиск по словам (BM25) на tantivy. Поле `id` — 16 байт id точки,
//! поле `body` — заголовки источников и текст (не хранится). Токены —
//! `lexical::tokens` (русский и английский стемминг, служебные слова убраны).

use crate::index::collection::io;
use crate::lexical;
use crate::qdrant::QdrantError;
use serde_json::Value;
use std::path::Path;
use tantivy::collector::TopDocs;
use tantivy::query::{BooleanQuery, Occur, Query, TermQuery};
use tantivy::schema::{
    Field, IndexRecordOption, Schema, TextFieldIndexing, TextOptions, Value as _, INDEXED, STORED,
};
use tantivy::tokenizer::{TextAnalyzer, Token, TokenStream, Tokenizer};
use tantivy::{doc, Index, IndexReader, IndexWriter, ReloadPolicy, TantivyDocument, Term};

const TOKENIZER: &str = "rustmad";
/// Бюджет памяти писателя, байт (один поток).
const WRITER_BUDGET: usize = 50_000_000;

#[derive(Clone)]
struct RustmadTokenizer;

struct VecStream {
    tokens: Vec<Token>,
    pos: usize,
}

impl TokenStream for VecStream {
    fn advance(&mut self) -> bool {
        self.pos += 1;
        self.pos <= self.tokens.len()
    }
    fn token(&self) -> &Token {
        &self.tokens[self.pos - 1]
    }
    fn token_mut(&mut self) -> &mut Token {
        &mut self.tokens[self.pos - 1]
    }
}

impl Tokenizer for RustmadTokenizer {
    type TokenStream<'a> = VecStream;
    fn token_stream<'a>(&'a mut self, text: &'a str) -> VecStream {
        let tokens = lexical::tokens(text)
            .into_iter()
            .enumerate()
            .map(|(i, t)| Token {
                offset_from: 0,
                offset_to: 0,
                position: i,
                text: t,
                position_length: 1,
            })
            .collect();
        VecStream { tokens, pos: 0 }
    }
}

/// Текст для BM25: заголовки `sources[].title` по строкам, затем `text`.
pub fn body_of(payload: &Value) -> String {
    let mut out = String::new();
    for s in payload["sources"].as_array().into_iter().flatten() {
        if let Some(t) = s["title"].as_str() {
            out.push_str(t);
            out.push('\n');
        }
    }
    if let Some(t) = payload["text"].as_str() {
        out.push_str(t);
    }
    out
}

pub struct Bm25 {
    index: Index,
    reader: IndexReader,
    writer: Option<IndexWriter<TantivyDocument>>,
    id: Field,
    body: Field,
}

fn schema() -> (Schema, Field, Field) {
    let mut b = Schema::builder();
    let id = b.add_bytes_field("id", INDEXED | STORED);
    let body = b.add_text_field(
        "body",
        TextOptions::default().set_indexing_options(
            TextFieldIndexing::default()
                .set_tokenizer(TOKENIZER)
                .set_index_option(IndexRecordOption::WithFreqs),
        ),
    );
    (b.build(), id, body)
}

impl Bm25 {
    pub fn create(dir: &Path) -> Result<Bm25, QdrantError> {
        std::fs::create_dir_all(dir).map_err(io)?;
        let (s, id, body) = schema();
        let index = Index::create_in_dir(dir, s).map_err(io)?;
        Self::finish(index, id, body)
    }

    /// Открывает индекс; нет каталога — создаёт пустой.
    pub fn open(dir: &Path) -> Result<Bm25, QdrantError> {
        if !dir.join("meta.json").exists() {
            return Self::create(dir);
        }
        let index = Index::open_in_dir(dir).map_err(io)?;
        let s = index.schema();
        let id = s.get_field("id").map_err(io)?;
        let body = s.get_field("body").map_err(io)?;
        Self::finish(index, id, body)
    }

    fn finish(index: Index, id: Field, body: Field) -> Result<Bm25, QdrantError> {
        index
            .tokenizers()
            .register(TOKENIZER, TextAnalyzer::from(RustmadTokenizer));
        // Перечитывание — вручную после коммита: без фонового потока.
        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()
            .map_err(io)?;
        Ok(Bm25 {
            index,
            reader,
            writer: None,
            id,
            body,
        })
    }

    fn writer(&mut self) -> Result<&mut IndexWriter<TantivyDocument>, QdrantError> {
        if self.writer.is_none() {
            self.writer = Some(
                self.index
                    .writer_with_num_threads(1, WRITER_BUDGET)
                    .map_err(io)?,
            );
        }
        Ok(self.writer.as_mut().expect("writer set above"))
    }

    /// Заменяет документ точки (старый с тем же id удаляется).
    pub fn add(&mut self, id: [u8; 16], body: &str) -> Result<(), QdrantError> {
        let (fid, fbody) = (self.id, self.body);
        let w = self.writer()?;
        w.delete_term(Term::from_field_bytes(fid, &id));
        w.add_document(doc!(fid => id.to_vec(), fbody => body))
            .map_err(io)?;
        Ok(())
    }

    pub fn delete(&mut self, id: [u8; 16]) -> Result<(), QdrantError> {
        let fid = self.id;
        self.writer()?.delete_term(Term::from_field_bytes(fid, &id));
        Ok(())
    }

    pub fn commit(&mut self) -> Result<(), QdrantError> {
        if let Some(w) = self.writer.as_mut() {
            w.commit().map_err(io)?;
            self.reader.reload().map_err(io)?;
        }
        Ok(())
    }

    /// Топ-`n` по BM25. Нет слов запроса — пусто.
    pub fn search(&self, query: &str, n: usize) -> Result<Vec<([u8; 16], f32)>, QdrantError> {
        let mut toks = lexical::tokens(query);
        toks.sort();
        toks.dedup();
        if toks.is_empty() || n == 0 {
            return Ok(Vec::new());
        }
        let clauses: Vec<(Occur, Box<dyn Query>)> = toks
            .iter()
            .map(|t| {
                let q: Box<dyn Query> = Box::new(TermQuery::new(
                    Term::from_field_text(self.body, t),
                    IndexRecordOption::WithFreqs,
                ));
                (Occur::Should, q)
            })
            .collect();
        let q = BooleanQuery::new(clauses);
        let searcher = self.reader.searcher();
        let top = searcher
            .search(&q, &TopDocs::with_limit(n).order_by_score())
            .map_err(io)?;
        let mut out = Vec::with_capacity(top.len());
        for (score, addr) in top {
            let d: TantivyDocument = searcher.doc(addr).map_err(io)?;
            if let Some(b) = d.get_first(self.id).and_then(|v| v.as_bytes()) {
                if let Ok(id) = <[u8; 16]>::try_from(b) {
                    out.push((id, score));
                }
            }
        }
        Ok(out)
    }
}
