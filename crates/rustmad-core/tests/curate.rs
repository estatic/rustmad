//! Задача D.1: конвейер курирования. Мок LLM (OpenAI-совместимый) и мок Sausagewiki.
//! Страница темы — выжимка своими словами и ссылки на статьи ZIM; полного текста нет.

use rustmad_core::config::ProviderCfg;
use rustmad_core::curate::{CurateError, Curator, Manifest, Source, Status, TopicRequest};
use rustmad_core::ingest::content_hash;
use serde_json::json;
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const OHM: &str = "Закон Ома устанавливает связь между силой тока напряжением и сопротивлением \
    участка электрической цепи и был открыт немецким физиком Георгом Омом в тысяча восемьсот \
    двадцать шестом году после многочисленных опытов с гальваническими элементами и проволокой";
const CURRENT: &str = "Электрический ток представляет собой упорядоченное движение заряженных \
    частиц под действием электрического поля и характеризуется силой тока которая измеряется \
    в амперах при помощи амперметра включённого в цепь последовательно с нагрузкой";

fn sources() -> Vec<Source> {
    vec![
        Source {
            zim_uuid: "u-1".into(),
            book: "wikipedia_ru_physics".into(),
            path: "A/Закон_Ома".into(),
            title: "Закон Ома".into(),
            text: OHM.into(),
        },
        Source {
            zim_uuid: "u-1".into(),
            book: "wikipedia_ru_physics".into(),
            path: "A/Электрический_ток".into(),
            title: "Электрический ток".into(),
            text: CURRENT.into(),
        },
    ]
}

fn topic(name: &str) -> TopicRequest {
    TopicRequest {
        topic: name.into(),
        section: "Физика / Электричество".into(),
        lang: "ru".into(),
    }
}

/// Ответ модели в формате chat/completions.
fn llm_reply(content: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "choices": [{"message": {"role": "assistant", "content": content}}]
    }))
}

fn good_page() -> String {
    json!({
        "summary": "Ток в проводнике зависит от напряжения и сопротивления [1]. Ток — это движение зарядов [2].",
        "sections": [
            {"title": "Связь величин", "text": "Чем выше сопротивление, тем меньше ток при том же напряжении [1].", "refs": [1]},
            {"title": "Измерение", "text": "Силу тока измеряют амперметром [2].", "refs": [2]}
        ]
    })
    .to_string()
}

async fn mock_llm(content: String) -> MockServer {
    let llm = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(llm_reply(&content))
        .mount(&llm)
        .await;
    llm
}

/// Вики: новая страница → 303 на slug (как Sausagewiki).
async fn mock_wiki(slug: &str) -> MockServer {
    let wiki = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/_new"))
        .respond_with(ResponseTemplate::new(303).insert_header("location", slug))
        .mount(&wiki)
        .await;
    wiki
}

fn curator(llm: &MockServer, wiki: &MockServer, manifest: &std::path::Path) -> Curator {
    let provider = ProviderCfg {
        base_url: llm.uri(),
        model: "qwen3:8b".into(),
        api_key: None,
        ..Default::default()
    };
    Curator::new(&provider, &wiki.uri(), manifest.to_path_buf())
}

fn manifest_path(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("rustmad-curate-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("curated.json")
}

/// Поля формы `application/x-www-form-urlencoded`.
fn form(req: &Request) -> std::collections::HashMap<String, String> {
    let body = String::from_utf8_lossy(&req.body).replace('+', " ");
    body.split('&')
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| {
            let dec = |s: &str| {
                percent_encoding::percent_decode_str(s)
                    .decode_utf8_lossy()
                    .into_owned()
            };
            (dec(k), dec(v))
        })
        .collect()
}

async fn posts(server: &MockServer) -> Vec<Request> {
    server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.method.as_str() == "POST")
        .collect()
}

/// Любые 12 слов подряд из `source` встречаются в `text`.
fn shares_long_span(text: &str, source: &str) -> bool {
    let norm = |s: &str| {
        s.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    let text = norm(text);
    let words: Vec<&str> = source.split_whitespace().collect();
    words
        .windows(12)
        .any(|w| text.contains(&w.join(" ").to_lowercase()))
}

#[tokio::test]
async fn curate_builds_page_with_refs() {
    let llm = mock_llm(good_page()).await;
    let wiki = mock_wiki("%D0%A2%D0%BE%D0%BA").await; // «Ток»
    let manifest = manifest_path("refs");
    let c = curator(&llm, &wiki, &manifest);

    let entry = c.curate_topic(&topic("Ток"), &sources()).await.unwrap();
    assert_eq!(entry.slug, "Ток");
    assert_eq!(entry.status, Status::Done);
    assert_eq!(entry.revision, 1);
    assert_eq!(entry.refs.len(), 2);
    assert_eq!(entry.refs[0].hash, content_hash(OHM));
    assert_eq!(entry.refs[0].book, "wikipedia_ru_physics");

    // Модель получила тексты источников и тему.
    let asked = posts(&llm).await;
    assert_eq!(asked.len(), 1);
    let prompt = String::from_utf8_lossy(&asked[0].body).to_string();
    assert!(
        prompt.contains("Ток") && prompt.contains("qwen3:8b"),
        "{prompt}"
    );
    assert!(
        prompt.contains("гальваническими"),
        "текст источника не передан"
    );

    // Страница: выжимка, разделы, ссылки [n], раздел «Источники» с адресами читалки.
    let written = posts(&wiki).await;
    assert_eq!(written.len(), 1);
    let f = form(&written[0]);
    assert_eq!(f["title"], "Ток");
    assert_eq!(
        f["theme"], "blue",
        "Sausagewiki требует тему из своего списка"
    );
    assert_eq!(
        f["base_revision"], "NEW",
        "новая страница — base_revision=NEW"
    );
    let body = &f["body"];
    assert!(body.contains("## Кратко"), "{body}");
    assert!(body.contains("## Связь величин"), "{body}");
    assert!(body.contains("[1]") && body.contains("[2]"), "{body}");
    let sources_at = body.find("## Источники").expect("нет раздела Источники");
    assert!(
        body[sources_at..].contains("/reader?book=wikipedia_ru_physics&path=A%2F"),
        "{body}"
    );
    assert!(body[sources_at..].contains("Закон Ома"), "{body}");
    assert!(
        body.rfind("## ").unwrap() == sources_at,
        "Источники — последний раздел"
    );

    // Манифест сохранён на диск.
    let m = Manifest::load(&manifest).unwrap();
    let t = m.get("Ток").unwrap();
    assert_eq!(t.status, Status::Done);
    assert_eq!(t.section, "Физика / Электричество");
    assert_eq!(t.model, "qwen3:8b");
}

#[tokio::test]
async fn curate_rejects_refs_outside_sources() {
    let bad = json!({"summary": "Ток течёт [3].", "sections": []}).to_string();
    let llm = mock_llm(bad).await;
    let wiki = mock_wiki("X").await;
    let manifest = manifest_path("badref");
    let c = curator(&llm, &wiki, &manifest);
    let err = c.curate_topic(&topic("X"), &sources()).await.unwrap_err();
    assert!(matches!(err, CurateError::Invalid(_)), "{err}");
    assert!(posts(&wiki).await.is_empty(), "страница не пишется");
    assert_eq!(
        Manifest::load(&manifest).unwrap().get("X").unwrap().status,
        Status::Failed
    );
}

#[tokio::test]
async fn curate_stores_no_full_text() {
    // Хорошая страница: ни в вики, ни в манифесте нет длинных фрагментов источников.
    let llm = mock_llm(good_page()).await;
    let wiki = mock_wiki("%D0%A2%D0%BE%D0%BA").await;
    let manifest = manifest_path("nofull");
    let c = curator(&llm, &wiki, &manifest);
    c.curate_topic(&topic("Ток"), &sources()).await.unwrap();
    let body = form(&posts(&wiki).await[0])["body"].clone();
    let stored = std::fs::read_to_string(&manifest).unwrap();
    for src in [OHM, CURRENT] {
        assert!(!shares_long_span(&body, src), "страница копирует источник");
        assert!(!shares_long_span(&stored, src), "манифест хранит текст");
    }

    // Модель скопировала 22 слова подряд — страница отклоняется и не пишется.
    let copied: String = OHM
        .split_whitespace()
        .take(22)
        .collect::<Vec<_>>()
        .join(" ");
    let llm2 =
        mock_llm(json!({"summary": format!("{copied} [1]."), "sections": []}).to_string()).await;
    let wiki2 = mock_wiki("%D0%9E%D0%BC").await;
    let c2 = curator(&llm2, &wiki2, &manifest_path("copied"));
    let err = c2.curate_topic(&topic("Ом"), &sources()).await.unwrap_err();
    assert!(matches!(err, CurateError::Copied { .. }), "{err}");
    assert!(posts(&wiki2).await.is_empty(), "копия не попала в вики");
}

#[tokio::test]
async fn curate_resumable_on_failure() {
    let llm = MockServer::start().await;
    // Тема «Б» — сбой провайдера; остальные — успех.
    Mock::given(method("POST"))
        .and(body_string_contains("Тема: Б"))
        .respond_with(ResponseTemplate::new(500))
        .with_priority(1)
        .mount(&llm)
        .await;
    Mock::given(method("POST"))
        .respond_with(llm_reply(&good_page()))
        .with_priority(5)
        .mount(&llm)
        .await;
    let wiki = MockServer::start().await;
    for slug in ["A", "B", "C"] {
        Mock::given(method("POST"))
            .and(path("/_new"))
            .and(body_string_contains(format!("title={slug}")))
            .respond_with(ResponseTemplate::new(303).insert_header("location", slug))
            .mount(&wiki)
            .await;
    }
    let manifest = manifest_path("resume");
    let c = curator(&llm, &wiki, &manifest);
    let batch: Vec<_> = ["A", "Б", "C"]
        .iter()
        .map(|n| (topic(n), sources()))
        .collect();
    // Б не найдёт мок вики с title=Б — но до вики она и не дойдёт.
    let r = c.curate_batch(&batch, 10).await;
    assert_eq!((r.done, r.failed, r.skipped), (2, 1, 0), "{r:?}");
    let m = Manifest::load(&manifest).unwrap();
    assert_eq!(m.get("A").unwrap().status, Status::Done);
    assert_eq!(m.get("C").unwrap().status, Status::Done);
    let failed = m.get("Б").unwrap();
    assert_eq!(failed.status, Status::Failed);
    assert!(
        failed.error.as_deref().unwrap_or("").contains("500"),
        "{failed:?}"
    );

    // Повтор: провайдер исправен. Готовые темы пропускаются, повторяется только «Б».
    llm.reset().await;
    Mock::given(method("POST"))
        .respond_with(llm_reply(&good_page()))
        .mount(&llm)
        .await;
    Mock::given(method("POST"))
        .and(path("/_new"))
        .respond_with(ResponseTemplate::new(303).insert_header("location", "%D0%91"))
        .mount(&wiki)
        .await;
    let r2 = c.curate_batch(&batch, 10).await;
    assert_eq!((r2.done, r2.failed, r2.skipped), (1, 0, 2), "{r2:?}");
    assert_eq!(posts(&llm).await.len(), 1, "модель вызвана только для «Б»");
    assert_eq!(
        Manifest::load(&manifest).unwrap().get("Б").unwrap().status,
        Status::Done
    );
}

#[tokio::test]
async fn curate_batch_respects_limit() {
    let llm = mock_llm(good_page()).await;
    let wiki = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/_new"))
        .respond_with(ResponseTemplate::new(303).insert_header("location", "P"))
        .mount(&wiki)
        .await;
    let c = curator(&llm, &wiki, &manifest_path("limit"));
    let batch: Vec<_> = ["P1", "P2", "P3"]
        .iter()
        .map(|n| (topic(n), sources()))
        .collect();
    let r = c.curate_batch(&batch, 2).await;
    assert_eq!(r.done, 2, "{r:?}");
    assert_eq!(posts(&llm).await.len(), 2);
}

#[tokio::test]
async fn recurate_keeps_human_edits() {
    // Тема уже курирована (ревизия 1). В вики ревизия 2 — правил человек.
    let llm = mock_llm(good_page()).await;
    let wiki = mock_wiki("%D0%A2%D0%BE%D0%BA").await;
    let manifest = manifest_path("human");
    let c = curator(&llm, &wiki, &manifest);
    c.curate_topic(&topic("Ток"), &sources()).await.unwrap();

    Mock::given(method("GET"))
        .and(path("/%D0%A2%D0%BE%D0%BA"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            r#"<form><input type="hidden" name="base_revision" value="2"><textarea name="body">x</textarea></form>"#,
        ))
        .mount(&wiki)
        .await;
    let err = c.curate_topic(&topic("Ток"), &sources()).await.unwrap_err();
    assert!(matches!(err, CurateError::Conflict { .. }), "{err}");
    assert_eq!(
        posts(&wiki).await.len(),
        1,
        "правка человека не перезаписана"
    );
    let t = Manifest::load(&manifest)
        .unwrap()
        .get("Ток")
        .unwrap()
        .clone();
    assert_eq!(t.status, Status::Done, "готовая страница остаётся готовой");
}

#[tokio::test]
async fn recurate_edits_page_with_base_revision() {
    let llm = mock_llm(good_page()).await;
    let wiki = mock_wiki("%D0%A2%D0%BE%D0%BA").await;
    let manifest = manifest_path("edit");
    let c = curator(&llm, &wiki, &manifest);
    c.curate_topic(&topic("Ток"), &sources()).await.unwrap();

    Mock::given(method("GET"))
        .and(path("/%D0%A2%D0%BE%D0%BA"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(r#"<input type="hidden" name="base_revision" value="1"><input type="radio" name="theme" value="red"><input type="radio" name="theme" value="teal" checked>"#),
        )
        .mount(&wiki)
        .await;
    Mock::given(method("POST"))
        .and(path("/%D0%A2%D0%BE%D0%BA"))
        .respond_with(ResponseTemplate::new(303).insert_header("location", "%D0%A2%D0%BE%D0%BA"))
        .mount(&wiki)
        .await;
    let entry = c.curate_topic(&topic("Ток"), &sources()).await.unwrap();
    assert_eq!(entry.revision, 2);
    let edit = posts(&wiki).await.pop().unwrap();
    assert_eq!(edit.url.path(), "/%D0%A2%D0%BE%D0%BA");
    assert_eq!(form(&edit)["base_revision"], "1");
    assert_eq!(form(&edit)["theme"], "teal", "тема страницы сохраняется");
}

#[tokio::test]
async fn curate_retries_once_when_model_copies() {
    let copied: String = OHM
        .split_whitespace()
        .take(22)
        .collect::<Vec<_>>()
        .join(" ");
    let llm = MockServer::start().await;
    // Вторая попытка (с замечанием о копии) — хороший ответ.
    Mock::given(method("POST"))
        .and(body_string_contains("Повтор источника:"))
        .respond_with(llm_reply(&good_page()))
        .with_priority(1)
        .mount(&llm)
        .await;
    Mock::given(method("POST"))
        .respond_with(llm_reply(
            &json!({"summary": format!("{copied} [1]."), "sections": []}).to_string(),
        ))
        .with_priority(5)
        .mount(&llm)
        .await;
    let wiki = mock_wiki("%D0%A2%D0%BE%D0%BA").await;
    let c = curator(&llm, &wiki, &manifest_path("retry"));
    let entry = c.curate_topic(&topic("Ток"), &sources()).await.unwrap();
    assert_eq!(entry.status, Status::Done);
    let asked = posts(&llm).await;
    assert_eq!(asked.len(), 2, "одна повторная попытка");
    let second = String::from_utf8_lossy(&asked[1].body).to_lowercase();
    assert!(
        second.contains("закон ома устанавливает связь"),
        "фраза-копия названа модели"
    );
    assert_eq!(posts(&wiki).await.len(), 1);
}

/// Короткая общая формулировка (определение, 15 слов) — не копия статьи.
#[tokio::test]
async fn curate_allows_short_shared_definitions() {
    let def: String = OHM
        .split_whitespace()
        .take(15)
        .collect::<Vec<_>>()
        .join(" ");
    let llm = mock_llm(json!({"summary": format!("{def} [1]."), "sections": []}).to_string()).await;
    let wiki = mock_wiki("X").await;
    let c = curator(&llm, &wiki, &manifest_path("def"));
    c.curate_topic(&topic("X"), &sources()).await.unwrap();
    assert_eq!(posts(&wiki).await.len(), 1);
}
