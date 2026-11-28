use rustmad_core::zim_reader::{html_to_text, ZimReader};
use std::path::{Path, PathBuf};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/wikibooks_be_all_nopic_2017-02.zim")
}

#[test]
fn html_to_text_drops_head_script_and_style() {
    let html = r#"<html><head><title>T</title><style>p{color:red}</style><script>var x=1;</script></head>
        <body><p>Visible text.</p><script>alert("no")</script><noscript>nojs</noscript></body></html>"#;

    let text = html_to_text(html);

    assert_eq!(text, "Visible text.");
}

#[test]
fn html_to_text_separates_blocks_with_blank_line() {
    let html = "<body><h1>Title</h1><p>First <b>bold</b> para.</p><ul><li>one</li><li>two</li></ul><div>Last</div></body>";

    let text = html_to_text(html);

    assert_eq!(text, "Title\n\nFirst bold para.\n\none\n\ntwo\n\nLast");
}

#[test]
fn html_to_text_decodes_entities_and_collapses_spaces() {
    let html = "<body><p>Tom &amp; Jerry&nbsp;—   friends\n   forever</p></body>";

    assert_eq!(html_to_text(html), "Tom & Jerry — friends forever");
}

#[test]
fn reader_lists_articles_of_fixture() {
    let reader = ZimReader::open(&fixture()).unwrap();

    let ids = reader.article_ids().unwrap();

    assert_eq!(ids.len(), 66);
    assert!(!reader.uuid().is_empty());
}

#[test]
fn reader_extracts_article_title_url_and_text() {
    let reader = ZimReader::open(&fixture()).unwrap();
    let ids = reader.article_ids().unwrap();

    let article = ids
        .iter()
        .map(|&id| reader.article(id).unwrap())
        .find(|a| a.title == "Індыйская кухня")
        .expect("fixture has the Indian cuisine article");

    assert_eq!(article.url, "Індыйская_кухня.html");
    assert!(
        article.text.contains("агульная назва кулінарных страў"),
        "{}",
        article.text
    );
    assert!(!article.text.contains("<"), "text must not contain markup");
    assert!(!article.text.contains("head.js"));
}

#[test]
fn open_missing_file_is_error_naming_path() {
    let err = ZimReader::open(Path::new("/nonexistent/x.zim"))
        .err()
        .expect("must fail");

    assert!(err.to_string().contains("/nonexistent/x.zim"), "got: {err}");
}

#[test]
fn html_to_text_skips_htdig_noindex_blocks() {
    let html = "<body><p>Article text.</p><!--htdig_noindex--><div>This article is issued from Wikibooks.</div><!--/htdig_noindex--><p>Tail.</p></body>";

    assert_eq!(html_to_text(html), "Article text.\n\nTail.");
}

#[test]
fn html_to_text_survives_very_deep_nesting() {
    let depth = 200_000;
    let html = format!(
        "<body>{}deep{}</body>",
        "<span>".repeat(depth),
        "</span>".repeat(depth)
    );

    let text = std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(move || html_to_text(&html))
        .unwrap()
        .join()
        .expect("html_to_text must not overflow the stack");

    assert_eq!(text, "deep");
}

#[test]
fn article_over_size_limit_has_empty_text() {
    let reader = ZimReader::open(&fixture())
        .unwrap()
        .with_max_article_bytes(100);
    let ids = reader.article_ids().unwrap();

    let article = ids
        .iter()
        .map(|&id| reader.article(id).unwrap())
        .find(|a| a.title == "Індыйская кухня")
        .unwrap();

    assert_eq!(
        article.text, "",
        "1631-byte article must be skipped under a 100-byte cap"
    );
}

#[test]
fn metadata_reads_text_entries() {
    let reader = ZimReader::open(&fixture()).unwrap();
    assert_eq!(reader.metadata("Language").as_deref(), Some("bel"));
    assert_eq!(
        reader.metadata("Name").as_deref(),
        Some("kiwix.wikibooks_be_all")
    );
    assert_eq!(reader.metadata("NoSuchKey"), None);
}

// --- A.1: чистое извлечение (без инфобоксов/навигации/сносок) ---

#[test]
fn html_to_text_drops_infobox_tables() {
    let html = r#"<body>
        <table class="infobox vcard"><tr><th>Величина</th><td>сила</td></tr></table>
        <p>Ньютон — единица силы.</p></body>"#;
    assert_eq!(html_to_text(html), "Ньютон — единица силы.");
}

#[test]
fn html_to_text_drops_navboxes_and_reflist() {
    let html = r#"<body>
        <div class="navbox">Навигация по темам</div>
        <p>Основной текст.</p>
        <ol class="references"><li>Источник 1</li></ol>
        <div class="reflist">список литературы</div></body>"#;
    assert_eq!(html_to_text(html), "Основной текст.");
}

#[test]
fn html_to_text_drops_inline_reference_markers() {
    let html = r#"<body><p>Факт<sup class="reference">[1]</sup> и ещё<sup class="reference">[2]</sup>.</p></body>"#;
    assert_eq!(html_to_text(html), "Факт и ещё.");
}

#[test]
fn html_to_text_drops_editsection_hidden_and_metadata() {
    let html = r#"<body>
        <h2>Раздел<span class="mw-editsection">[править]</span></h2>
        <div class="metadata hatnote">См. также</div>
        <p style="display:none">скрытое</p>
        <p>Видимый абзац.</p></body>"#;
    assert_eq!(html_to_text(html), "Раздел\n\nВидимый абзац.");
}

/// Заглушка-перенаправление Википедии внутри ZIM (не редирект ZIM).
const STUB: &str = r#"<html>
  <head>
    <title>Ракетно-ядерный удар</title>
    <meta http-equiv="refresh" content="0;URL='./Ядерная_война#Оснащение_ракет_ядерным_оружием'" />
  </head>
  <body>
    <a href="./Ядерная_война#Оснащение_ракет_ядерным_оружием">Ракетно-ядерный удар</a>
  </body>
</html>"#;

#[test]
fn meta_refresh_target_finds_same_book_redirect() {
    use rustmad_core::zim_reader::meta_refresh_target;
    assert_eq!(meta_refresh_target(STUB).as_deref(), Some("Ядерная_война"));
    let enc = r#"<meta http-equiv="Refresh" content="0; url=%D0%AF%D0%B4%D0%B5%D1%80">"#;
    assert_eq!(meta_refresh_target(enc).as_deref(), Some("Ядер"));
    for bad in [
        "<html><body><p>Обычная статья</p></body></html>",
        r#"<meta http-equiv="refresh" content="0;URL='http://evil.example/x'">"#,
        r#"<meta http-equiv="refresh" content="0;URL='../other_book/x'">"#,
        r#"<meta http-equiv="refresh" content="0;URL='/abs'">"#,
        r#"<meta http-equiv="refresh" content="5">"#,
    ] {
        assert_eq!(meta_refresh_target(bad), None, "{bad}");
    }
}

#[test]
fn redirect_stub_has_no_indexable_text() {
    use rustmad_core::zim_reader::article_text;
    assert_eq!(article_text(STUB), "");
    assert!(article_text("<p>Ядерный реактор — устройство.</p>").contains("реактор"));
}

/// M1 (ревью v2): таблицы данных и блоки nav/aside — не текст статьи.
#[test]
fn wikitable_nav_aside_not_in_text() {
    let html = "<html><body><p>Начало статьи.</p>\
        <table class=\"wikitable sortable\"><tr><td>ячейка-1</td><td>м/с</td></tr></table>\
        <nav>меню-навигации</nav><aside>боковая-врезка</aside><p>Конец статьи.</p></body></html>";
    let text = rustmad_core::zim_reader::article_text(html);
    assert!(
        text.contains("Начало статьи.") && text.contains("Конец статьи."),
        "{text}"
    );
    for bad in ["ячейка-1", "м/с", "меню-навигации", "боковая-врезка"]
    {
        assert!(!text.contains(bad), "осталось {bad:?}: {text}");
    }
}

/// phase-m M3: текст для перевода хранит заголовки строками `## …` (уровень 2–6).
#[test]
fn article_markdown_keeps_heading_levels() {
    let html = "<html><body><h1>Закон</h1><p>Вводный абзац.</p><h2>История</h2><p>Текст.</p><h3>Детали</h3><p>Ещё.</p></body></html>";
    assert_eq!(
        rustmad_core::zim_reader::article_markdown(html),
        "## Закон\n\nВводный абзац.\n\n## История\n\nТекст.\n\n### Детали\n\nЕщё."
    );
    let stub = r#"<meta http-equiv="refresh" content="0;URL='./X'">"#;
    assert_eq!(rustmad_core::zim_reader::article_markdown(stub), "");
}
