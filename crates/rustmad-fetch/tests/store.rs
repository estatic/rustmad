use rustmad_fetch::store::{part, target};

#[test]
fn target_inside_section_creates_parents() {
    let d = tempfile::tempdir().unwrap();
    let t = target(d.path(), "maps", "pbf/a.osm.pbf").unwrap();
    assert!(t.ends_with("maps/pbf/a.osm.pbf"));
    assert!(d.path().join("maps/pbf").is_dir());
    assert_eq!(part(&t).file_name().unwrap(), "a.osm.pbf.part");
}

#[cfg(unix)]
#[test]
fn symlink_out_of_section_refused() {
    let d = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("maps")).unwrap();
    std::os::unix::fs::symlink(out.path(), d.path().join("maps/pbf")).unwrap();
    assert!(target(d.path(), "maps", "pbf/a.osm.pbf").is_err());
    // A symlink at the final name is refused too.
    std::fs::create_dir_all(d.path().join("maps/x")).unwrap();
    std::os::unix::fs::symlink("/etc/passwd", d.path().join("maps/x/f")).unwrap();
    assert!(target(d.path(), "maps", "x/f").is_err());
}

#[test]
fn target_in_a_given_section() {
    let d = std::env::temp_dir().join(format!("rustmad-fetch-sec-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let p = rustmad_fetch::store::target_in(&d, "library/a.zim").unwrap();
    assert_eq!(p, d.canonicalize().unwrap().join("library/a.zim"));
    assert!(rustmad_fetch::store::target_in(&d, "../x").is_err());
}
