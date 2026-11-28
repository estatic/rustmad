//! Общие моки для HTTP-тестов.
#![allow(dead_code)]

pub mod fake_qdrant;
pub mod fake_zeroclaw;

use serde_json::{json, Value};
use wiremock::{Request, Respond, ResponseTemplate};

pub const DIM: usize = 4;

/// Отвечает на `/v1/embeddings` вектором на каждый вход.
pub struct FakeEmbeddings;

impl Respond for FakeEmbeddings {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).unwrap();
        let n = body["input"].as_array().unwrap().len();
        let data: Vec<Value> = (0..n)
            .map(|i| json!({"index": i, "embedding": vec![0.5_f32; DIM]}))
            .collect();
        ResponseTemplate::new(200).set_body_json(json!({"data": data}))
    }
}
