use rustmad_maps::assets::{install_archive, Kind};
use sha2::{Digest, Sha256};

fn targz(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut b = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::fast(),
    ));
    for (path, data) in files {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        b.append_data(&mut h, path, *data).unwrap();
    }
    b.into_inner().unwrap().finish().unwrap()
}

fn hex(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

#[test]
fn bad_sha_rejected_nothing_written() {
    let dir = tempfile::tempdir().unwrap();
    let a = targz(&[("base.json", b"{}")]);
    assert!(install_archive(Kind::Sprites, &a, &"0".repeat(64), dir.path()).is_err());
    assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
}

#[test]
fn sprites_and_glyphs_unpacked_to_their_folders() {
    let dir = tempfile::tempdir().unwrap();
    let s = targz(&[("base.json", b"{}"), ("base.png", b"png")]);
    install_archive(Kind::Sprites, &s, &hex(&s), dir.path()).unwrap();
    assert!(dir.path().join("sprites/base.png").exists());
    let g = targz(&[
        ("noto_sans_regular/0-255.pbf", b"g"),
        ("noto_sans_regular_italic/0-255.pbf", b"i"),
        ("index.json", b"[]"),
    ]);
    install_archive(Kind::Glyphs, &g, &hex(&g), dir.path()).unwrap();
    assert!(dir
        .path()
        .join("glyphs/noto_sans_regular/0-255.pbf")
        .exists());
    assert!(
        !dir.path().join("glyphs/noto_sans_regular_italic").exists(),
        "unused font kept"
    );
}

#[test]
fn maplibre_only_needed_files() {
    let dir = tempfile::tempdir().unwrap();
    let m = targz(&[
        ("package/dist/maplibre-gl.mjs", b"js"),
        ("package/dist/maplibre-gl-worker.mjs", b"w"),
        ("package/dist/maplibre-gl.css", b"css"),
        ("package/dist/maplibre-gl.mjs.map", b"map"),
        ("package/README.md", b"r"),
    ]);
    install_archive(Kind::MapLibre, &m, &hex(&m), dir.path()).unwrap();
    let mut got: Vec<String> = std::fs::read_dir(dir.path().join("maplibre"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    got.sort();
    assert_eq!(
        got,
        [
            "maplibre-gl-worker.mjs",
            "maplibre-gl.css",
            "maplibre-gl.mjs"
        ]
    );
}

#[test]
fn traversal_entries_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let inner = dir.path().join("inner");
    let mut raw = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::fast(),
    ));
    let mut h = tar::Header::new_gnu();
    h.set_size(1);
    h.set_mode(0o644);
    // Write a raw ".." path the high-level API refuses.
    h.as_gnu_mut().unwrap().name[..14].copy_from_slice(b"../escape.json");
    h.set_cksum();
    raw.append(&h, &b"x"[..]).unwrap();
    let a = raw.into_inner().unwrap().finish().unwrap();
    install_archive(Kind::Sprites, &a, &hex(&a), &inner).unwrap();
    assert!(!dir.path().join("escape.json").exists());
    assert!(!inner.join("escape.json").exists());
}
