use pmtiles::{Compression, PmTilesWriter, TileCoord, TileType};
use rustmad_maps::{config::Config, http, AppState};
use std::path::Path;
use std::sync::Arc;

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

type TileSpec<'a> = ((u8, u32, u32), &'a [u8]);

fn write_pmtiles(path: &Path, tiles: &[TileSpec]) {
    let f = std::fs::File::create(path).unwrap();
    let mut w = PmTilesWriter::new(TileType::Mvt)
        .tile_compression(Compression::None)
        .create(f)
        .unwrap();
    for ((z, x, y), data) in tiles {
        w.add_tile(TileCoord::new(*z, *x, *y).unwrap(), data)
            .unwrap();
    }
    w.finalize().unwrap();
}

/// Service with `tiles/a.pmtiles` (0/0/0), `tiles/b.pmtiles` (1/1/1), a corrupt file and assets.
async fn serve(with_files: bool) -> String {
    let dir = tempfile::tempdir().unwrap().keep();
    let tiles = dir.join("tiles");
    std::fs::create_dir_all(&tiles).unwrap();
    std::fs::create_dir_all(dir.join("assets/styles")).unwrap();
    std::fs::write(dir.join("assets/styles/dark.json"), "{}").unwrap();
    std::fs::write(dir.join("maps.toml"), "x").unwrap();
    if with_files {
        write_pmtiles(&tiles.join("a.pmtiles"), &[((0, 0, 0), b"zero")]);
        write_pmtiles(&tiles.join("b.pmtiles"), &[((1, 1, 1), b"one")]);
        std::fs::write(tiles.join("broken.pmtiles"), b"not a pmtiles file").unwrap();
    }
    let p = dir.join("cfg.toml");
    std::fs::write(
        &p,
        format!("token = \"{TOKEN}\"\ndir = \"{}\"\n", dir.display()),
    )
    .unwrap();
    let state = Arc::new(AppState::new(Config::load(&p).unwrap()));
    state.tiles.reload(&dir).await;
    let app = http::router(state);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    format!("http://{addr}")
}

async fn get(url: String) -> reqwest::Response {
    reqwest::Client::new()
        .get(url)
        .bearer_auth(TOKEN)
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn tile_from_second_file() {
    let base = serve(true).await;
    let r = get(format!("{base}/public/tiles/1/1/1")).await;
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "application/x-protobuf");
    assert!(r.headers().get("content-encoding").is_none());
    assert_eq!(r.bytes().await.unwrap().as_ref(), b"one");
    assert_eq!(
        get(format!("{base}/public/tiles/0/0/0"))
            .await
            .bytes()
            .await
            .unwrap()
            .as_ref(),
        b"zero"
    );
}

#[tokio::test]
async fn missing_tile_204() {
    let base = serve(true).await;
    assert_eq!(
        get(format!("{base}/public/tiles/1/0/0")).await.status(),
        204
    );
}

#[tokio::test]
async fn no_files_204() {
    let base = serve(false).await;
    assert_eq!(
        get(format!("{base}/public/tiles/0/0/0")).await.status(),
        204
    );
}

#[tokio::test]
async fn bad_coords_404_not_500() {
    let base = serve(true).await;
    assert_eq!(
        get(format!("{base}/public/tiles/1/5/5")).await.status(),
        404
    );
    assert_eq!(
        get(format!("{base}/public/tiles/40/0/0")).await.status(),
        404
    );
    assert_eq!(
        get(format!("{base}/public/tiles/a/b/c")).await.status(),
        404
    );
}

#[tokio::test]
async fn corrupt_file_skipped_not_500() {
    let base = serve(true).await;
    let r = get(format!("{base}/public/tiles/0/0/0")).await;
    assert_eq!(r.status(), 200);
}

#[tokio::test]
async fn assets_served_without_traversal() {
    let base = serve(true).await;
    let ok = get(format!("{base}/public/assets/styles/dark.json")).await;
    assert_eq!(ok.status(), 200);
    assert_eq!(ok.headers()["content-type"], "application/json");
    for bad in [
        "../maps.toml",
        "..%2Fmaps.toml",
        "styles/../../maps.toml",
        "%2e%2e/maps.toml",
    ] {
        let r = get(format!("{base}/public/assets/{bad}")).await;
        assert!(
            r.status() == 400 || r.status() == 404,
            "{bad}: {}",
            r.status()
        );
    }
}
