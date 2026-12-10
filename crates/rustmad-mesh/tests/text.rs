use rustmad_mesh::text::{split_packets, truncate_bytes};

fn strip(p: &str) -> &str {
    // "1/3 text" → "text"
    match p.split_once(' ') {
        Some((head, rest)) if head.contains('/') => rest,
        _ => p,
    }
}

fn words(s: &str) -> Vec<&str> {
    s.split_whitespace().collect()
}

#[test]
fn short_text_is_one_packet_without_mark() {
    let p = split_packets("Вода кипит при 100 °C.", 200, 3);
    assert_eq!(p.parts, ["Вода кипит при 100 °C."]);
    assert_eq!(p.rest, None);
}

#[test]
fn empty_text_is_no_packets() {
    let p = split_packets("   ", 200, 3);
    assert!(p.parts.is_empty());
    assert_eq!(p.rest, None);
}

#[test]
fn long_cyrillic_text_is_marked_and_lossless() {
    let text = "Электрический ток это упорядоченное движение заряженных частиц. ".repeat(4);
    assert!(text.len() > 400 && text.len() < 600, "{}", text.len());
    let p = split_packets(&text, 200, 3);
    assert_eq!(p.parts.len(), 3);
    for (i, part) in p.parts.iter().enumerate() {
        assert!(part.len() <= 200, "{} bytes", part.len());
        assert!(part.starts_with(&format!("{}/3 ", i + 1)), "{part}");
    }
    let joined: Vec<&str> = p.parts.iter().flat_map(|x| words(strip(x))).collect();
    assert_eq!(joined, words(&text));
    assert_eq!(p.rest, None);
}

#[test]
fn text_over_max_packets_keeps_the_rest() {
    let text = "слово ".repeat(100); // 1200 bytes
    let p = split_packets(&text, 200, 3);
    assert_eq!(p.parts.len(), 3);
    let rest = p.rest.expect("rest");
    let mut all: Vec<&str> = p.parts.iter().flat_map(|x| words(strip(x))).collect();
    all.extend(words(&rest));
    assert_eq!(all, words(&text));
}

#[test]
fn long_word_is_cut_on_a_char_boundary() {
    let url = format!("https://example.org/{}", "ж".repeat(150)); // ~320 bytes, no spaces
    let p = split_packets(&url, 200, 3);
    assert!(p.parts.len() >= 2);
    for part in &p.parts {
        assert!(part.len() <= 200);
        assert!(std::str::from_utf8(part.as_bytes()).is_ok());
    }
    let joined: String = p.parts.iter().map(|x| strip(x)).collect();
    assert_eq!(joined, url);
}

#[test]
fn emoji_only_text_does_not_panic() {
    let text = "😀".repeat(120); // 480 bytes
    let p = split_packets(&text, 200, 5);
    for part in &p.parts {
        assert!(part.len() <= 200);
    }
    let joined: String = p.parts.iter().map(|x| strip(x)).collect();
    assert_eq!(joined, text);
}

#[test]
fn truncate_cuts_on_words_then_chars() {
    assert_eq!(truncate_bytes("абв где", 7), "абв");
    assert_eq!(truncate_bytes("абв где", 100), "абв где");
    assert_eq!(truncate_bytes("абвгде", 5), "аб");
    assert_eq!(truncate_bytes("", 5), "");
}
