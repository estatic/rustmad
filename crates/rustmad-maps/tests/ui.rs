mod common;
use common::serve;

#[tokio::test]
async fn fragment_has_no_inline_script() {
    let s = serve(false).await;
    let r = s.get("/ui/").await;
    assert_eq!(r.status(), 200);
    assert!(r.headers()["content-type"]
        .to_str()
        .unwrap()
        .starts_with("text/html"));
    let html = r.text().await.unwrap();
    assert!(!html.contains("<html") && !html.contains("<body"));
    for (i, part) in html.split("<script").enumerate().skip(1) {
        let tag = part.split('>').next().unwrap();
        assert!(
            tag.contains("src=\"/c/maps/"),
            "script {i} without src: {tag}"
        );
        assert!(
            part[tag.len() + 1..].trim_start().starts_with("</script>"),
            "inline body in script {i}"
        );
    }
    assert!(html.contains("id=\"map\""));
}

#[tokio::test]
async fn fragment_texts_follow_lang() {
    let s = serve(false).await;
    let en = s.get("/ui/").await.text().await.unwrap();
    assert!(en.contains("Update catalog"), "{en}");
    s.state.set_lang("ru");
    let ru = s.get("/ui/").await.text().await.unwrap();
    assert!(ru.contains("Обновить каталог"), "{ru}");
}

#[tokio::test]
async fn static_script_served() {
    let s = serve(false).await;
    let r = s.get("/static/maps.js").await;
    assert_eq!(r.status(), 200);
    assert!(r.headers()["content-type"]
        .to_str()
        .unwrap()
        .contains("javascript"));
}

#[tokio::test]
async fn style_served_with_local_urls_and_lang() {
    let s = serve(false).await;
    let dir = s.dir.join("assets/styles/colorful-dark");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("en.json"),
        r#"{"version":8,"glyphs":"https://tiles.versatiles.org/assets/glyphs/{fontstack}/{range}.pbf",
            "sprite":[{"id":"base","url":"https://tiles.versatiles.org/assets/sprites/base"}],
            "sources":{"versatiles-shortbread":{"type":"vector","tiles":["https://tiles.versatiles.org/tiles/osm-vector/{z}/{x}/{y}"]}},
            "layers":[{"id":"l","layout":{"text-field":["coalesce",["get","name_en"],["get","name"]]}}]}"#,
    )
    .unwrap();
    let v: serde_json::Value = s
        .get("/public/style/dark?lang=ru")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        v["glyphs"],
        "/c/maps/public/assets/glyphs/{fontstack}/{range}.pbf"
    );
    assert_eq!(v["sprite"][0]["url"], "/c/maps/public/assets/sprites/base");
    assert_eq!(
        v["sources"]["versatiles-shortbread"]["tiles"][0],
        "/c/maps/public/tiles/{z}/{x}/{y}"
    );
    assert_eq!(v["layers"][0]["layout"]["text-field"][1][1], "name_ru");
    assert_eq!(s.get("/public/style/evil?lang=ru").await.status(), 404);
    let bad_lang: serde_json::Value = s
        .get("/public/style/dark?lang=x%22y")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        bad_lang["layers"][0]["layout"]["text-field"][1][1],
        "name_en"
    );
}

#[tokio::test]
async fn fragment_has_routing_controls() {
    let s = serve(false).await;
    let html = s.get("/ui/").await.text().await.unwrap();
    for id in [
        "maps-routing",
        "maps-route-settings",
        "maps-route-clear",
        "maps-route-info",
        "route-motorway",
        "route-track",
        "route-people",
    ] {
        assert!(html.contains(&format!("id=\"{id}\"")), "no {id}");
    }
    assert!(html.contains("value=\"forbid\""), "levels in selects");
    s.state.set_lang("ru");
    let ru = s.get("/ui/").await.text().await.unwrap();
    assert!(ru.contains("Маршрут"), "{ru}");
}

#[tokio::test]
async fn fragment_has_blockage_and_report_controls() {
    let s = serve(false).await;
    let html = s.get("/ui/").await.text().await.unwrap();
    for id in [
        "maps-blockages",
        "maps-block-radius",
        "maps-report",
        "maps-report-list",
    ] {
        assert!(html.contains(&format!("id=\"{id}\"")), "no {id}");
    }
}

#[tokio::test]
async fn print_page_and_button() {
    let s = serve(false).await;
    let html = s.get("/ui/").await.text().await.unwrap();
    assert!(html.contains("id=\"maps-print-open\"") && html.contains("id=\"maps-print-scale\""));
    // A standalone document (no core wrapper): printing is not disturbed by the theme.
    let p = s.get("/public/print").await;
    assert_eq!(p.status(), 200);
    assert!(p.headers()["content-type"]
        .to_str()
        .unwrap()
        .starts_with("text/html"));
    let ph = p.text().await.unwrap();
    assert!(ph.starts_with("<!doctype html>"), "{}", &ph[..40]);
    for id in ["maps-print", "print-sheet", "print-pages", "print-go"] {
        assert!(ph.contains(&format!("id=\"{id}\"")), "no {id}");
    }
    assert!(!ph.contains("<script>"), "no inline script");
    assert_eq!(s.get("/static/print.js").await.status(), 200);
    assert_eq!(s.get("/static/print.css").await.status(), 200);
}

#[tokio::test]
async fn fragment_has_place_search() {
    let s = serve(false).await;
    let html = s.get("/ui/").await.text().await.unwrap();
    assert!(
        html.contains("id=\"maps-place-search\"") && html.contains("id=\"maps-place-results\"")
    );
}

#[tokio::test]
async fn fragment_has_articles_toggle() {
    let s = serve(false).await;
    let html = s.get("/ui/").await.text().await.unwrap();
    assert!(html.contains("id=\"maps-articles\"") && html.contains("id=\"maps-articles-list\""));
    let js = s.get("/static/maps.js").await.text().await.unwrap();
    assert!(js.contains("/geo/along"));
    let pj = s.get("/static/print.js").await.text().await.unwrap();
    assert!(pj.contains("/geo/along"));
}
