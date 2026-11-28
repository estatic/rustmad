//! Импорт с мержем: сохраняются только новые фрагменты.
//!
//! Фрагмент сравнивается по косинусу с библиотекой (ближайшая точка, только
//! `dense`) и с уже принятыми фрагментами этого импорта. Не меньше порога —
//! повтор: не сохраняется; у точки библиотеки в `also_from` добавляется адрес
//! страницы. Повторы опираются на существующие источники: удалить источник —
//! пропадёт и этот текст (решение пользователя, вариант А).

use super::import::{handler_for, importable, not_importable, page_for, push_error, PAGE_EXISTS};
use super::Web;
use crate::files::{FileError, FileStore};
use crate::http::AppState;
use crate::search::DEFAULT_COLLECTION;
use serde_json::{json, Value};

/// Длина фрагмента мержа (как у индексации), символов. Без перекрытия:
/// новые фрагменты склеиваются в текст файла без повторов.
pub const MERGE_CHUNK_CHARS: usize = 1200;

/// Текстов в одном запросе эмбеддингов (как `IngestOptions::embed_batch`).
pub const EMBED_BATCH: usize = 32;

/// Предел адресов в `also_from`.
pub const ALSO_FROM_MAX: usize = 20;

pub use crate::search::cosine;

/// Доля пятисловных цепочек фрагмента в тексте кандидатов: не меньше — тот же текст.
pub const SHINGLE_CONTAINMENT: f32 = 0.8;

/// Слова текста: буквы и цифры в нижнем регистре.
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn shingles(w: &[String]) -> std::collections::HashSet<String> {
    w.windows(5).map(|s| s.join(" ")).collect()
}

/// Доля пятисловных цепочек `fragment`, которые есть в `other` (0..1). Меньше
/// пяти слов — 1, если все слова подряд есть в `other`, иначе 0.
pub fn containment(fragment: &str, other: &str) -> f32 {
    let fw = words(fragment);
    let ow = words(other);
    if fw.len() < 5 {
        let needle = fw.join(" ");
        return if !needle.is_empty() && ow.join(" ").contains(&needle) {
            1.0
        } else {
            0.0
        };
    }
    let fs = shingles(&fw);
    let os = shingles(&ow);
    fs.iter().filter(|s| os.contains(*s)).count() as f32 / fs.len() as f32
}

/// Новый список `also_from` с адресом; `None` — менять нечего (адрес есть или предел).
pub fn also_from_with(current: &Value, url: &str) -> Option<Vec<String>> {
    let mut list: Vec<String> = current
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if list.len() >= ALSO_FROM_MAX || list.iter().any(|u| u == url) {
        return None;
    }
    list.push(url.to_string());
    Some(list)
}

/// Сохранить файл; имя занято (страница менялась после прошлого импорта) —
/// `<имя>-2.<ext>` … `-9`: новые фрагменты не теряются. Всё занято — `Exists`.
async fn save_with_suffix(
    files: &FileStore,
    name: &str,
    bytes: Vec<u8>,
) -> Result<String, FileError> {
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    for k in 1..=9 {
        let candidate = if k == 1 {
            name.to_string()
        } else {
            format!("{stem}-{k}.{ext}")
        };
        match files.save_bytes(&candidate, bytes.clone()).await {
            Ok(_) => return Ok(candidate),
            Err(FileError::Exists) => continue,
            Err(e) => return Err(e),
        }
    }
    Err(FileError::Exists)
}

pub async fn run_merge(
    state: &AppState,
    web: &Web,
    files: &FileStore,
    id: &str,
    set: &str,
    items: &[usize],
) {
    let threshold = web.cfg.merge_threshold;
    let search = state.search();
    // Векторы фрагментов, принятых в этом импорте.
    let mut accepted: Vec<(String, Vec<f32>)> = Vec::new();
    for &n in items {
        let Some(item) = web.sets.item(set, n) else {
            push_error(web, id, n, "", crate::http::WEB_SET_EXPIRED);
            continue;
        };
        let page = match page_for(web, set, n, &item).await {
            Ok(p) => p,
            Err(e) => {
                push_error(web, id, n, &item.title, &e);
                continue;
            }
        };
        let Some(handler) = handler_for(&page.kind).filter(|_| importable(&page)) else {
            push_error(web, id, n, &item.title, &not_importable(&page));
            continue;
        };
        let chunks = match crate::chunk::chunk(&page.text, MERGE_CHUNK_CHARS, 0) {
            Ok(c) => c,
            Err(e) => {
                push_error(web, id, n, &page.title, &e.to_string());
                continue;
            }
        };
        let texts: Vec<String> = chunks.into_iter().map(|c| c.text).collect();
        // Пачками, как индексация: длинная страница не уходит одним запросом.
        let mut vectors = Vec::with_capacity(texts.len());
        let mut embed_failed = false;
        for batch in texts.chunks(EMBED_BATCH) {
            match search.embedder().embed_documents(batch).await {
                Ok(v) => vectors.extend(v),
                Err(e) => {
                    eprintln!("rustmad-core: web merge embed: {e}");
                    embed_failed = true;
                    break;
                }
            }
        }
        if embed_failed || vectors.len() != texts.len() {
            push_error(web, id, n, &page.title, "@@srv.t026@@");
            continue;
        }
        let mut fresh: Vec<(String, Vec<f32>)> = Vec::new();
        let mut skipped = 0u32;
        let mut failed = false;
        for (text, v) in texts.into_iter().zip(vectors) {
            // Повтор — тот же смысл (косинус ≥ порога) или тот же текст с другими
            // границами фрагмента (пятисловные цепочки).
            let same = |other_text: &str, other_v: &[f32]| {
                cosine(&v, other_v) >= threshold
                    || containment(&text, other_text) >= SHINGLE_CONTAINMENT
            };
            let local = accepted.iter().chain(fresh.iter()).any(|(t, f)| same(t, f));
            let candidates = match search
                .nearest_candidates(DEFAULT_COLLECTION, v.clone())
                .await
            {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("rustmad-core: web merge qdrant: {e}");
                    failed = true;
                    break;
                }
            };
            // Доля текста — по всем кандидатам вместе: фрагмент мержа может лежать
            // на стыке двух фрагментов индекса.
            let joined = candidates
                .iter()
                .map(|h| h.payload["text"].as_str().unwrap_or(""))
                .collect::<Vec<_>>()
                .join("\n");
            let same_text = containment(&text, &joined) >= SHINGLE_CONTAINMENT;
            // Точка для `also_from`: больше доля текста, затем больше косинус.
            let lib = candidates
                .into_iter()
                .filter(|h| same_text || h.score >= threshold)
                .map(|h| {
                    (
                        containment(&text, h.payload["text"].as_str().unwrap_or("")),
                        h,
                    )
                })
                .max_by(|a, b| a.0.total_cmp(&b.0).then(a.1.score.total_cmp(&b.1.score)))
                .map(|(_, h)| h);
            if !local && lib.is_none() {
                fresh.push((text, v));
                continue;
            }
            skipped += 1;
            // Повтор из библиотеки: адрес страницы — в `also_from` этой точки.
            if let Some(hit) = lib.filter(|_| !local) {
                if let Some(list) = also_from_with(&hit.payload["also_from"], &item.url) {
                    let upd = vec![(hit.id.clone(), json!({ "also_from": list }))];
                    if let Err(e) = search.store().set_payloads(DEFAULT_COLLECTION, upd).await {
                        eprintln!("rustmad-core: web merge also_from: {e}");
                    }
                }
            }
        }
        if failed {
            push_error(web, id, n, &page.title, "@@srv.t027@@");
            continue;
        }
        web.imports.update(id, |s| s.fragments_skipped += skipped);
        if fresh.is_empty() {
            continue;
        }
        let text = fresh
            .iter()
            .map(|(t, _)| t.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        let (name, bytes) = handler.to_file(&page, &item.url, &crate::curate::now_rfc3339(), &text);
        match save_with_suffix(files, &name, bytes).await {
            Ok(name) => {
                if let Err(e) = files.set_force_index(&name) {
                    eprintln!("rustmad-core: web merge force_index {name:?}: {e}");
                }
                let saved = fresh.len() as u32;
                web.imports.update(id, |s| {
                    s.pages_saved += 1;
                    s.fragments_saved += saved;
                });
                accepted.extend(fresh);
            }
            Err(FileError::Exists) => push_error(web, id, n, &page.title, PAGE_EXISTS),
            Err(e) => push_error(web, id, n, &page.title, &e.to_string()),
        }
    }
    web.imports.update(id, |s| s.state = "done");
}

#[cfg(test)]
mod tests {
    use super::containment;

    #[test]
    fn containment_rules() {
        let a = "one two three four five six seven";
        assert_eq!(
            containment(a, "zero one two three four five six seven eight"),
            1.0
        );
        assert_eq!(containment(a, "nothing in common here at all"), 0.0);
        assert_eq!(containment("Один два", "x один два y"), 1.0);
        assert_eq!(containment("", "x"), 0.0);
        // Половина текста — на стыке двух фрагментов индекса.
        let joined = "one two three four\nfive six seven";
        assert_eq!(containment(a, joined), 1.0);
    }
}
