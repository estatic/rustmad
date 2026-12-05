//! Tiles from the region files `<dir>/tiles/*.pmtiles`.
//!
//! All files are cuts of one planet, so a tile on a region border is the same in every
//! file: the first file that has the tile answers. Broken files are logged and skipped.

use bytes::Bytes;
use pmtiles::{AsyncPmTilesReader, Compression, MmapBackend, TileCoord};
use std::path::Path;
use tokio::sync::RwLock;

type Reader = AsyncPmTilesReader<MmapBackend>;

pub struct Tile {
    pub data: Bytes,
    /// `Content-Encoding` value (`gzip`, `br`, `zstd`) or none.
    pub encoding: Option<&'static str>,
}

/// Answer for one tile request.
pub enum Lookup {
    /// The coordinates are not a valid tile.
    Invalid,
    /// No region file has the tile.
    Missing,
    Found(Tile),
}

#[derive(Default)]
pub struct TileStore {
    files: RwLock<Vec<(String, Reader)>>,
}

impl TileStore {
    /// Open every `*.pmtiles` in `<dir>/tiles` (sorted by name); skip broken ones.
    pub async fn reload(&self, dir: &Path) {
        let mut names: Vec<_> = match std::fs::read_dir(dir.join("tiles")) {
            Ok(rd) => rd
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| {
                    p.extension().is_some_and(|x| x == "pmtiles")
                        && p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| !n.starts_with('.'))
                })
                .collect(),
            Err(_) => Vec::new(),
        };
        names.sort();
        let mut out = Vec::new();
        for p in names {
            match AsyncPmTilesReader::new_with_mmap_path(&p).await {
                Ok(r) => out.push((p.display().to_string(), r)),
                Err(e) => eprintln!("rustmad-maps: skip broken {}: {e}", p.display()),
            }
        }
        *self.files.write().await = out;
    }

    /// Number of open region files.
    pub async fn len(&self) -> usize {
        self.files.read().await.len()
    }

    pub async fn is_empty(&self) -> bool {
        self.len().await == 0
    }

    pub async fn get(&self, z: u8, x: u32, y: u32) -> Lookup {
        let Ok(coord) = TileCoord::new(z, x, y) else {
            return Lookup::Invalid;
        };
        for (name, r) in self.files.read().await.iter() {
            match r.get_tile(coord).await {
                Ok(Some(data)) => {
                    let encoding = match r.get_header().tile_compression {
                        Compression::Gzip => Some("gzip"),
                        Compression::Brotli => Some("br"),
                        Compression::Zstd => Some("zstd"),
                        _ => None,
                    };
                    return Lookup::Found(Tile { data, encoding });
                }
                Ok(None) => {}
                Err(e) => eprintln!("rustmad-maps: tile {z}/{x}/{y} in {name}: {e}"),
            }
        }
        Lookup::Missing
    }
}
