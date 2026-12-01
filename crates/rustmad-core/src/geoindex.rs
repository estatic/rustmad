//! Geo index of library articles: coordinates from the ZIM article HTML.
//!
//! Sources: the `geo` microformat (`<span class="geo">lat; lon</span>`, Wikipedia
//! coordinate templates) or a geohack link (`…geohack.php?params=45_48_47_N_15_58_39_E…`).

/// Article coordinates (lat, lon) from its HTML; none if absent or out of range.
pub fn coords(html: &str) -> Option<(f64, f64)> {
    geo_span(html)
        .or_else(|| geohack(html))
        .filter(|(lat, lon)| (-90.0..=90.0).contains(lat) && (-180.0..=180.0).contains(lon))
}

fn geo_span(html: &str) -> Option<(f64, f64)> {
    let at = html.find(r#"class="geo""#)?;
    let rest = &html[at..];
    let start = rest.find('>')? + 1;
    let end = rest[start..].find('<')? + start;
    let mut parts = rest[start..end].split(';');
    let lat = parts.next()?.trim().parse().ok()?;
    let lon = parts.next()?.trim().parse().ok()?;
    Some((lat, lon))
}

fn geohack(html: &str) -> Option<(f64, f64)> {
    let at = html.find("geohack")?;
    let p = html[at..].find("params=")? + at + "params=".len();
    let end = html[p..]
        .find(|c: char| c == '&' || c == '"' || c == '\'' || c.is_whitespace())
        .map_or(html.len(), |e| p + e);
    let toks: Vec<&str> = html[p..end].split('_').collect();
    let mut i = 0;
    let mut read = |hemi: [&str; 2]| -> Option<f64> {
        let mut parts = Vec::new();
        while i < toks.len() && !hemi.contains(&toks[i]) {
            parts.push(toks[i].parse::<f64>().ok()?);
            i += 1;
        }
        let sign = match toks.get(i) {
            Some(h) if *h == hemi[1] => -1.0,
            Some(_) => 1.0,
            None => return None,
        };
        i += 1;
        let v = match parts.as_slice() {
            [d] => *d,
            [d, m] => d + m / 60.0,
            [d, m, s] => d + m / 60.0 + s / 3600.0,
            _ => return None,
        };
        Some(sign * v)
    };
    let lat = read(["N", "S"])?;
    let lon = read(["E", "W"])?;
    Some((lat, lon))
}
