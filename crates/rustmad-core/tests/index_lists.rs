use rustmad_core::index::lists::Lists;
use rustmad_core::index::quant;

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("rustmad-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn rec(i: u8) -> ([u8; 16], Vec<u8>) {
    let mut id = [0u8; 16];
    id[15] = i;
    (id, quant::encode(&[i as f32 + 1.0, 0.0, 0.0, 1.0]))
}

#[test]
fn lists_append_read_truncate() {
    let d = tmp("lists-a");
    let l = Lists::open(&d, 4).unwrap();
    assert_eq!(l.append(5, &[rec(1), rec(2), rec(3)]).unwrap(), 0);
    let (ids, recs) = l.read(5, 2).unwrap();
    assert_eq!(ids, vec![rec(1).0, rec(2).0]);
    assert_eq!(recs.len(), 2 * quant::record_len(4));
    l.truncate(5, 1).unwrap();
    let len = std::fs::metadata(d.join("5.i8")).unwrap().len();
    assert_eq!(len, quant::record_len(4) as u64);
    assert_eq!(std::fs::metadata(d.join("5.ids")).unwrap().len(), 16);
    assert_eq!(l.append(5, &[rec(4)]).unwrap(), 1);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn lists_rewrite_drops_marked() {
    let d = tmp("lists-b");
    let l = Lists::open(&d, 4).unwrap();
    l.append(0, &[rec(1), rec(2), rec(3), rec(4)]).unwrap();
    assert_eq!(l.rewrite(0, 4, |slot| slot != 1).unwrap(), 3);
    let (ids, _) = l.read(0, 3).unwrap();
    assert_eq!(ids, vec![rec(1).0, rec(3).0, rec(4).0]);
    let _ = std::fs::remove_dir_all(&d);
}
