//! Задача B.6: лексическая часть гибридного поиска — основы слов и разреженный вектор BM25.

use rustmad_core::lexical::{doc_vector, query_vector, term_id, tokens};

#[test]
fn word_forms_share_one_stem() {
    let t = tokens("Ядерные реакторы. Ядерный реактор!");
    assert_eq!(t.len(), 4, "{t:?}");
    assert_eq!(t[0], t[2], "{t:?}");
    assert_eq!(t[1], t[3], "{t:?}");
}

#[test]
fn case_and_yo_are_normalized() {
    assert_eq!(tokens("ЁЛКА"), tokens("елка"));
}

#[test]
fn english_is_stemmed_too() {
    assert_eq!(tokens("reactors"), tokens("reactor"));
}

#[test]
fn stopwords_and_single_letters_are_dropped() {
    assert_eq!(tokens("что такое ток в цепи"), tokens("ток цепи"));
}

#[test]
fn numbers_are_kept() {
    assert_eq!(
        tokens("уран 235"),
        vec![tokens("уран")[0].clone(), "235".to_string()]
    );
}

#[test]
fn term_id_is_fnv1a_32() {
    assert_eq!(term_id("a"), 0xe40c292c);
    assert_eq!(term_id(""), 0x811c9dc5);
}

#[test]
fn doc_vector_is_sorted_unique_and_positive() {
    let v = doc_vector("ток ток ток напряжение сопротивление ток", &[]);
    assert_eq!(v.indices.len(), v.values.len());
    assert!(v.indices.windows(2).all(|w| w[0] < w[1]), "{:?}", v.indices);
    assert!(v.values.iter().all(|x| *x > 0.0));
    // Насыщение TF: четыре повтора весят больше одного, но меньше четырёх.
    let id = |w: &str| term_id(&tokens(w)[0]);
    let w = |i: u32| v.values[v.indices.iter().position(|x| *x == i).unwrap()];
    let (tok, volt) = (w(id("ток")), w(id("напряжение")));
    assert!(tok > volt && tok < 4.0 * volt, "tok {tok} volt {volt}");
}

#[test]
fn title_words_weigh_more_than_body_words() {
    let v = doc_vector("реактор и уран", &["Ядерный реактор"]);
    let id = |w: &str| term_id(&tokens(w)[0]);
    let w = |i: u32| v.values[v.indices.iter().position(|x| *x == i).unwrap()];
    assert!(w(id("реактор")) > w(id("уран")));
    // Слово только из заголовка тоже есть в векторе.
    assert!(v.indices.contains(&id("ядерный")));
}

#[test]
fn query_vector_has_unit_weights() {
    let v = query_vector("реактор реакторы уран");
    assert_eq!(v.indices.len(), 2);
    assert!(v.values.iter().all(|x| *x == 1.0));
    assert!(v.indices.windows(2).all(|w| w[0] < w[1]));
}

#[test]
fn sparse_vector_serializes_for_qdrant() {
    let v = query_vector("ток");
    let j = serde_json::to_value(&v).unwrap();
    assert_eq!(
        j["indices"][0],
        serde_json::json!(term_id(&tokens("ток")[0]))
    );
    assert_eq!(j["values"][0], serde_json::json!(1.0));
}
