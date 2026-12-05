//! Map client assets: MapLibre GL JS, VersaTiles styles, sprites, glyphs.
//!
//! `rustmad-maps fetch-assets <config>` downloads the pinned archives (URLs and sha256 from
//! `docs/maps-spike-versatiles.md`), checks them and unpacks only the needed files into
//! `<dir>/assets/`. Nothing is loaded from a CDN at run time.

use crate::error::MapsError;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Styles,
    Sprites,
    Glyphs,
    MapLibre,
}

pub struct Asset {
    pub kind: Kind,
    pub url: &'static str,
    pub sha256: &'static str,
}

pub const ASSETS: [Asset; 4] = [
    Asset {
        kind: Kind::Styles,
        url: "https://github.com/versatiles-org/versatiles-style/releases/download/v9.1.3/styles.tar.gz",
        sha256: "c294d0a6e9150cc908bf4a9152f71206b95453ba0d9aaa924f098ea5a7bd9e67",
    },
    Asset {
        kind: Kind::Sprites,
        url: "https://github.com/versatiles-org/versatiles-style/releases/download/v9.1.3/sprites.tar.gz",
        sha256: "f5c7514afe3c64ff9902c358a4b167cb63d3df56d7fecdf1ebc6afe182358c58",
    },
    Asset {
        kind: Kind::Glyphs,
        url: "https://github.com/versatiles-org/versatiles-fonts/releases/download/v3.0.1/noto_sans.tar.gz",
        sha256: "f58be6be2eb3d127b6ff1c90d828b69ff4807d1d88cd13a43930943fda0e334e",
    },
    Asset {
        kind: Kind::MapLibre,
        url: "https://registry.npmjs.org/maplibre-gl/-/maplibre-gl-6.20.0.tgz",
        sha256: "6e38bea528895e64b5c9fd14971233bb863566a627b97073c0e18c567c277451",
    },
];

/// Fonts the VersaTiles styles use.
const GLYPHS: [&str; 2] = ["noto_sans_regular", "noto_sans_bold"];
/// Styles kept from the styles archive.
const STYLES: [&str; 2] = ["colorful", "colorful-dark"];
const MAPLIBRE_FILES: [&str; 3] = [
    "maplibre-gl.mjs",
    "maplibre-gl-worker.mjs",
    "maplibre-gl.css",
];

fn sha_hex(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

/// Archive path → target path under `assets_dir`, or none to skip.
fn target(kind: Kind, entry: &Path) -> Option<PathBuf> {
    if entry
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
    {
        return None;
    }
    let s = entry.to_str()?;
    match kind {
        Kind::Styles => {
            let (style, file) = s.split_once('/')?;
            (STYLES.contains(&style) && file == "en.json")
                .then(|| PathBuf::from("styles").join(style).join(file))
        }
        Kind::Sprites => (!s.contains('/')).then(|| PathBuf::from("sprites").join(s)),
        Kind::Glyphs => {
            let (font, _) = s.split_once('/')?;
            (GLYPHS.contains(&font) && s.ends_with(".pbf")).then(|| PathBuf::from("glyphs").join(s))
        }
        Kind::MapLibre => {
            let name = s.strip_prefix("package/dist/")?;
            MAPLIBRE_FILES
                .contains(&name)
                .then(|| PathBuf::from("maplibre").join(name))
        }
    }
}

/// Check the sha256, then unpack the needed files of a `.tar.gz` into `assets_dir`.
pub fn install_archive(
    kind: Kind,
    archive: &[u8],
    sha256: &str,
    assets_dir: &Path,
) -> Result<(), MapsError> {
    let got = sha_hex(archive);
    if got != sha256 {
        return Err(MapsError::Invalid(format!(
            "asset {kind:?}: sha256 {got}, expected {sha256}"
        )));
    }
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    let entries = ar
        .entries()
        .map_err(|e| MapsError::Invalid(format!("asset {kind:?}: {e}")))?;
    for e in entries {
        let mut e = e.map_err(|e| MapsError::Invalid(format!("asset {kind:?}: {e}")))?;
        if !e.header().entry_type().is_file() {
            continue;
        }
        let Some(rel) = e.path().ok().and_then(|p| target(kind, p.as_ref())) else {
            continue;
        };
        let dst = assets_dir.join(rel);
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut buf = Vec::new();
        e.read_to_end(&mut buf)?;
        std::fs::write(dst, buf)?;
    }
    Ok(())
}

/// Download and install every asset that is not installed yet (marker file per sha).
pub async fn fetch_assets(dir: &Path) -> Result<(), MapsError> {
    let assets = dir.join("assets");
    std::fs::create_dir_all(&assets)?;
    let http = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(600))
        .user_agent("rustmad-maps")
        .build()
        .map_err(|e| MapsError::Http(e.to_string()))?;
    for a in &ASSETS {
        let marker = assets.join(format!(".{}.ok", a.sha256));
        if marker.exists() {
            continue;
        }
        eprintln!("rustmad-maps: fetching {}", a.url);
        let body = http
            .get(a.url)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| MapsError::Http(format!("{}: {e}", a.url)))?
            .bytes()
            .await
            .map_err(|e| MapsError::Http(format!("{}: {e}", a.url)))?;
        install_archive(a.kind, &body, a.sha256, &assets)?;
        std::fs::write(marker, a.url)?;
    }
    Ok(())
}

/// Style with local, root-relative URLs and labels in `lang` (two letters; else English).
pub fn rewrite_style(mut style: Value, lang: &str) -> Value {
    const PUBLIC: &str = "/c/maps/public";
    style["glyphs"] = format!("{PUBLIC}/assets/glyphs/{{fontstack}}/{{range}}.pbf").into();
    if let Some(sprites) = style["sprite"].as_array_mut() {
        for s in sprites {
            let id = s["id"].as_str().unwrap_or("base").to_string();
            s["url"] = format!("{PUBLIC}/assets/sprites/{id}").into();
        }
    }
    if let Some(sources) = style["sources"].as_object_mut() {
        for src in sources.values_mut() {
            if src["type"] == "vector" {
                src["tiles"] = serde_json::json!([format!("{PUBLIC}/tiles/{{z}}/{{x}}/{{y}}")]);
                if let Some(o) = src.as_object_mut() {
                    o.remove("url");
                }
            }
        }
    }
    let ok = lang.len() == 2 && lang.bytes().all(|b| b.is_ascii_lowercase());
    if ok && lang != "en" {
        let name = format!("name_{lang}");
        replace_strings(&mut style["layers"], "name_en", &name);
    }
    style
}

fn replace_strings(v: &mut Value, from: &str, to: &str) {
    match v {
        Value::String(s) if s == from => *s = to.to_string(),
        Value::Array(a) => a.iter_mut().for_each(|x| replace_strings(x, from, to)),
        Value::Object(o) => o.values_mut().for_each(|x| replace_strings(x, from, to)),
        _ => {}
    }
}
