//! md5 helpers of the PBF check (the download itself goes through the queue).

use rustmad_maps::pbf::{md5_file, parse_md5};

#[test]
fn parse_md5_cases() {
    let h = "0123456789abcdef0123456789ABCDEF";
    assert_eq!(
        parse_md5(&format!("{h}  monaco-latest.osm.pbf\n")),
        Ok(h.to_ascii_lowercase())
    );
    assert_eq!(parse_md5(h), Ok(h.to_ascii_lowercase()));
    for bad in ["", "abc", "zz23456789abcdef0123456789abcdef  x", "<html>"] {
        assert_eq!(parse_md5(bad), Err("not an md5 sum".to_string()), "{bad}");
    }
}

#[test]
fn md5_of_file() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("x");
    std::fs::write(&p, b"abc").unwrap();
    assert_eq!(md5_file(&p).unwrap(), "900150983cd24fb0d6963f7d28e17f72");
}
