//! Обработчики типов страниц и сохранение страницы в `FileStore`.

use rustmad_core::files::{is_upload_name, FileError, FileKind, FileState, FileStore};
use rustmad_core::web::fetch::PageKind;
use rustmad_core::web::import::{file_name, handler_for, is_web_file, page_markdown};

#[test]
fn file_name_is_stable_and_valid() {
    let a = file_name(
        "https://docs.vorondesign.com/build/",
        "Voron 2.4 Build Guide",
        "md",
    );
    let b = file_name(
        "https://docs.vorondesign.com/build/",
        "Voron 2.4 Build Guide",
        "md",
    );
    assert_eq!(a, b);
    assert!(
        a.starts_with("web-docs.vorondesign.com-voron-2-4-build-guide-"),
        "{a}"
    );
    assert!(a.ends_with(".md"), "{a}");
    assert!(is_upload_name(&a));
    assert!(is_web_file(&a));
    let other = file_name(
        "https://docs.vorondesign.com/build/2",
        "Voron 2.4 Build Guide",
        "md",
    );
    assert_ne!(a, other);
    let long = file_name("https://www.example.com/x", &"Заголовок ".repeat(50), "md");
    assert!(long.chars().count() <= 200, "{long}");
    assert!(is_upload_name(&long));
    assert!(long.starts_with("web-example.com-заголовок-"), "{long}");
    let odd = file_name("https://e.example/", "../../etc/passwd \u{0}", "md");
    assert!(is_upload_name(&odd) && !odd.contains('/'), "{odd}");
}

#[test]
fn page_markdown_has_source_line() {
    let md = page_markdown(
        "Voron",
        "https://e.example/v",
        "2026-11-26T10:00:00Z",
        "Text.",
    );
    assert_eq!(
        md,
        "# Voron\n\nИсточник: https://e.example/v\nЗагружено: 2026-11-26T10:00:00Z\n\nText.\n"
    );
}

#[test]
fn handler_table_has_only_html() {
    assert!(handler_for(&PageKind::Html).is_some());
    assert!(handler_for(&PageKind::Pdf).is_none());
    assert!(handler_for(&PageKind::Media).is_none());
    assert!(handler_for(&PageKind::Other("image/png".into())).is_none());
}

fn store() -> FileStore {
    let dir =
        std::env::temp_dir().join(format!("rustmad-webimp-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    FileStore::new(dir.clone(), dir.join("files.json"))
}

#[tokio::test]
async fn save_bytes_creates_new_file_entry() {
    let s = store();
    let e = s.save_bytes("web-a.md", b"# A\n".to_vec()).await.unwrap();
    assert_eq!(e.state, FileState::New);
    assert_eq!(e.kind, FileKind::Markdown);
    assert_eq!(std::fs::read(s.dir().join("web-a.md")).unwrap(), b"# A\n");
    assert!(s.get("web-a.md").is_some());
}

#[tokio::test]
async fn save_bytes_twice_is_exists() {
    let s = store();
    s.save_bytes("web-a.md", b"1".to_vec()).await.unwrap();
    let e = s.save_bytes("web-a.md", b"2".to_vec()).await.unwrap_err();
    assert!(matches!(e, FileError::Exists), "{e:?}");
}
