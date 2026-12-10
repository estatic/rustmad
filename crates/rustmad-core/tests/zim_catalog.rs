//! ZIM catalog parsing: OPDS (Kiwix), folder listings, mirrors, file names.

use rustmad_core::zim_catalog::{
    book_key, mirror_url, parse_dir_listing, parse_opds, valid_zim_file,
};

const OPDS: &str = include_str!("fixtures/kiwix_catalog_download.xml");
const DIR: &str = include_str!("fixtures/zim_dir_listing.html");

#[test]
fn opds_entry_has_size_url_and_file() {
    let e = parse_opds(OPDS).unwrap();
    assert_eq!(e.len(), 3);
    let so = &e[0];
    assert_eq!(so.name, "ru.stackoverflow.com_mul_all");
    assert_eq!(so.title, "Stack Overflow на русском");
    assert_eq!(so.language, "eng,rus");
    assert_eq!(so.category, "stack_exchange");
    assert_eq!(so.flavour, "");
    assert_eq!(so.date, "2026-10");
    assert_eq!(so.size, Some(2_691_410_944));
    assert_eq!(so.file, "ru.stackoverflow.com_mul_all_2026-10.zim");
    let w = &e[2];
    assert_eq!(w.flavour, "nopic");
    assert_eq!(w.size, Some(21_474_836_480));
    assert_eq!(
        w.url.as_deref(),
        Some("https://download.kiwix.org/zim/wikipedia/wikipedia_ru_all_nopic_2026-11.zim")
    );
}

#[test]
fn entry_without_size_is_not_downloadable() {
    let e = parse_opds(OPDS).unwrap();
    assert_eq!(e[1].name, "vikidia_ru_all");
    assert_eq!(e[1].size, None);
    assert_eq!(e[1].file, "vikidia_ru_all_maxi_2026-09.zim");
}

#[test]
fn meta4_link_becomes_zim_url() {
    let e = parse_opds(OPDS).unwrap();
    assert_eq!(
        e[0].url.as_deref(),
        Some("https://lb.download.kiwix.org/zim/stack_exchange/ru.stackoverflow.com_mul_all_2026-10.zim")
    );
}

#[test]
fn broken_xml_is_an_error() {
    assert!(parse_opds("<feed><entry>").is_err());
}

#[test]
fn mirror_replaces_download_prefix_only() {
    let m = "https://ftp.fau.de/kiwix/";
    assert_eq!(
        mirror_url("https://download.kiwix.org/zim/x.zim", m),
        "https://ftp.fau.de/kiwix/zim/x.zim"
    );
    assert_eq!(
        mirror_url("https://lb.download.kiwix.org/zim/x.zim", m),
        "https://ftp.fau.de/kiwix/zim/x.zim"
    );
    assert_eq!(
        mirror_url("https://other.example/zim/x.zim", m),
        "https://other.example/zim/x.zim"
    );
}

#[test]
fn dir_listing_keeps_only_zim_in_folder() {
    let e = parse_dir_listing(DIR, "https://mirrors.dotsrc.org/kiwix/zim/wikipedia/");
    let files: Vec<&str> = e.iter().map(|x| x.file.as_str()).collect();
    assert_eq!(
        files,
        [
            "wikipedia_ru_medicine_maxi_2026-11.zim",
            "wikipedia_en_all_nopic_2026-10.zim"
        ]
    );
    assert_eq!(
        e[0].url.as_deref(),
        Some(
            "https://mirrors.dotsrc.org/kiwix/zim/wikipedia/wikipedia_ru_medicine_maxi_2026-11.zim"
        )
    );
    assert_eq!(e[0].size, Some(1_288_490_188));
    assert_eq!(e[0].date, "2026-11");
    assert_eq!(e[0].name, "wikipedia_ru_medicine_maxi");
    assert_eq!(e[0].title, "wikipedia_ru_medicine_maxi");
}

#[test]
fn zim_names_are_validated() {
    assert!(valid_zim_file("wikipedia_ru_all_nopic_2026-11.zim"));
    assert!(valid_zim_file("ru.stackoverflow.com_mul_all_2026-10.zim"));
    for bad in [
        "a/b.zim", "..zim", "a b.zim", ".zim", "a.txt", "../a.zim", "",
    ] {
        assert!(!valid_zim_file(bad), "{bad}");
    }
}

#[test]
fn book_key_splits_name_and_date() {
    assert_eq!(
        book_key("wikipedia_ru_all_nopic_2026-11.zim"),
        Some(("wikipedia_ru_all_nopic".into(), "2026-11".into()))
    );
    assert_eq!(book_key("notes.zim"), None);
}
