use rustmad_core::chunk::{chunk, Chunk, ChunkError};

fn sentence(n: usize) -> String {
    format!("Sentence number {n} talks about water and ice in winter.")
}

fn long_text(sentences: usize) -> String {
    (0..sentences).map(sentence).collect::<Vec<_>>().join(" ")
}

fn words(s: &str) -> Vec<&str> {
    s.split_whitespace().collect()
}

#[test]
fn short_text_single_chunk() {
    let chunks = chunk("  Water boils at 100 C.  ", 200, 20).unwrap();

    assert_eq!(
        chunks,
        vec![Chunk {
            text: "Water boils at 100 C.".into(),
            index: 0
        }]
    );
}

#[test]
fn empty_or_whitespace_text_gives_no_chunks() {
    assert!(chunk("", 100, 10).unwrap().is_empty());
    assert!(chunk(" \n\n\t ", 100, 10).unwrap().is_empty());
}

#[test]
fn splits_long_text() {
    let text = long_text(40);
    let chunks = chunk(&text, 300, 0).unwrap();

    assert!(chunks.len() > 1);
    for (i, c) in chunks.iter().enumerate() {
        assert_eq!(c.index, i);
        assert!(c.text.chars().count() <= 300, "chunk {i} too long");
        assert!(!c.text.is_empty());
        assert!(
            text.contains(&c.text),
            "chunk {i} is not a slice of the text"
        );
    }
    let joined: Vec<&str> = chunks.iter().flat_map(|c| words(&c.text)).collect();
    assert_eq!(
        joined,
        words(&text),
        "without overlap chunks must cover the text exactly once"
    );
}

#[test]
fn prefers_paragraph_boundaries() {
    let p1 = long_text(3);
    let p2 = "Second paragraph is about snow.".to_string();
    let text = format!("{p1}\n\n{p2}");
    let max = p1.chars().count() + 10;

    let chunks = chunk(&text, max, 0).unwrap();

    let texts: Vec<&str> = chunks.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(texts, vec![p1.as_str(), p2.as_str()]);
}

#[test]
fn prefers_sentence_boundaries() {
    let text = long_text(20);
    let chunks = chunk(&text, 200, 0).unwrap();

    for c in &chunks[..chunks.len() - 1] {
        assert!(
            c.text.ends_with('.'),
            "chunk does not end at a sentence: {:?}",
            c.text
        );
    }
}

#[test]
fn respects_overlap() {
    let text = long_text(30);
    let chunks = chunk(&text, 300, 60).unwrap();

    assert!(chunks.len() > 2);
    for pair in chunks.windows(2) {
        let (prev, next) = (&pair[0].text, &pair[1].text);
        let first_words: Vec<&str> = words(next).into_iter().take(3).collect();
        let head = first_words.join(" ");
        let tail_start = prev.len().saturating_sub(80);
        let tail = &prev[prev.floor_char_boundary(tail_start)..];
        assert!(
            tail.contains(&head),
            "next chunk must start inside the previous tail: {head:?} vs {tail:?}"
        );
    }
}

#[test]
fn overlap_never_starts_mid_word() {
    let text = long_text(30);
    let chunks = chunk(&text, 300, 47).unwrap();

    for c in &chunks[1..] {
        let first = words(&c.text)[0];
        assert!(
            words(&text).contains(&first),
            "chunk starts with a word fragment: {first:?}"
        );
    }
}

#[test]
fn counts_chars_not_bytes() {
    let text = "Вода кипит при ста градусах. Лёд тает весной. ".repeat(20);
    let chunks = chunk(&text, 50, 10).unwrap();

    assert!(chunks.len() > 1);
    assert!(chunks.iter().all(|c| c.text.chars().count() <= 50));
}

#[test]
fn long_word_is_hard_split() {
    let text = "x".repeat(250);
    let chunks = chunk(&text, 100, 0).unwrap();

    let lens: Vec<usize> = chunks.iter().map(|c| c.text.chars().count()).collect();
    assert_eq!(lens, vec![100, 100, 50]);
}

#[test]
fn is_deterministic() {
    let text = long_text(25);

    assert_eq!(
        chunk(&text, 250, 40).unwrap(),
        chunk(&text, 250, 40).unwrap()
    );
}

#[test]
fn invalid_params_are_errors() {
    assert!(matches!(
        chunk("abc", 0, 0),
        Err(ChunkError::InvalidParams { .. })
    ));
    assert!(matches!(
        chunk("abc", 10, 10),
        Err(ChunkError::InvalidParams { .. })
    ));
}
