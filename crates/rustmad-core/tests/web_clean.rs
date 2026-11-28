//! Очистка HTML страницы из сети и наборы результатов.

use rustmad_core::web::clean::main_text;

fn fixture() -> String {
    std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/web/voron.html"
    ))
    .unwrap()
}

#[test]
fn clean_takes_article_drops_nav_and_footer() {
    let (title, text) = main_text(&fixture());
    assert_eq!(title.as_deref(), Some("Voron 2.4 Build Guide"));
    assert!(
        text.contains("The Voron 2.4 is a CoreXY 3D printer with a flying gantry."),
        "{text}"
    );
    assert!(
        text.contains("It comes in 250, 300 and 350 mm build volumes."),
        "{text}"
    );
    assert!(text.contains("## Sizes"), "{text}");
    assert!(
        text.contains("- Klipper firmware\n- Four Z motors"),
        "{text}"
    );
    for junk in [
        "Home menu",
        "footer",
        "cookies",
        "Sidebar",
        "Related",
        "Search docs",
        "var x",
        "Voron Design</a>",
    ] {
        assert!(!text.contains(junk), "{junk:?} in {text}");
    }
    // Заголовок не повторяется в тексте.
    assert!(!text.contains("# Voron 2.4 Build Guide"), "{text}");
    assert!(text.contains("\n\n"), "paragraphs separated: {text}");
}

#[test]
fn clean_falls_back_to_largest_block() {
    let html = r#"<html><head><title>T</title></head><body>
      <div class="menu"><a>Home</a> <a>About</a></div>
      <div id="content"><p>First long paragraph about printers and motion systems.</p>
      <p>Second long paragraph about firmware and configuration.</p></div>
      <div id="comments">A comment</div></body></html>"#;
    let (title, text) = main_text(html);
    assert_eq!(title.as_deref(), Some("T"));
    assert!(text.contains("First long paragraph"), "{text}");
    assert!(text.contains("Second long paragraph"), "{text}");
    assert!(!text.contains("Home"), "{text}");
    assert!(!text.contains("A comment"), "{text}");
}

#[test]
fn clean_main_element() {
    let html = "<body><nav>N</nav><main><p>Body text here.</p></main></body>";
    let (title, text) = main_text(html);
    assert_eq!(title, None);
    assert_eq!(text, "Body text here.");
}

#[test]
fn too_deep_page_is_refused() {
    use rustmad_core::web::clean::{main_text_checked, CleanError};
    let deep = format!("{}<p>x</p>{}", "<div>".repeat(2000), "</div>".repeat(2000));
    assert!(matches!(
        main_text_checked(&deep),
        Err(CleanError::TooComplex)
    ));
    let wide = format!("<body>{}</body>", "<p>x</p>".repeat(150_000));
    assert!(matches!(
        main_text_checked(&wide),
        Err(CleanError::TooComplex)
    ));
    assert!(main_text_checked(&fixture()).is_ok());
}
