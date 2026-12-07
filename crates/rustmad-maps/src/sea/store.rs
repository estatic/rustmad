//! Sea data on disk: `<dir>/sea/objects.json` and `<dir>/sea/coast.bin` (f32 LE
//! `a.lon a.lat b.lon b.lat` per segment). Written to `sea.new`, then swapped in.

use super::index::SeaData;
use super::{CoastSeg, SeaObject};
use std::io;
use std::path::Path;

pub fn save(dir: &Path, objects: &[SeaObject], coast: &[CoastSeg]) -> io::Result<()> {
    let tmp = dir.join("sea.new");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp)?;
    std::fs::write(
        tmp.join("objects.json"),
        serde_json::to_vec(objects).map_err(io::Error::other)?,
    )?;
    let mut bin = Vec::with_capacity(coast.len() * 16);
    for s in coast {
        for v in [s.a[0], s.a[1], s.b[0], s.b[1]] {
            bin.extend_from_slice(&(v as f32).to_le_bytes());
        }
    }
    std::fs::write(tmp.join("coast.bin"), bin)?;
    let live = dir.join("sea");
    let _ = std::fs::remove_dir_all(&live);
    std::fs::rename(&tmp, &live)
}

pub fn load(dir: &Path) -> io::Result<SeaData> {
    let d = dir.join("sea");
    let objects: Vec<SeaObject> = serde_json::from_slice(&std::fs::read(d.join("objects.json"))?)
        .map_err(io::Error::other)?;
    let bin = std::fs::read(d.join("coast.bin"))?;
    if bin.len() % 16 != 0 {
        return Err(io::Error::other("coast.bin: bad length"));
    }
    let f = |c: &[u8]| f32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f64;
    let coast = bin
        .as_chunks::<16>()
        .0
        .iter()
        .map(|c| CoastSeg {
            a: [f(&c[0..4]), f(&c[4..8])],
            b: [f(&c[8..12]), f(&c[12..16])],
        })
        .collect();
    Ok(SeaData::new(objects, coast))
}
