//! UTM / MGRS (WGS84) for the printed grid, and bearings. Formulas: Snyder, "Map
//! Projections — A Working Manual" (USGS 1987), transverse Mercator series. The Norway
//! and Svalbard zone exceptions are not applied.

const A: f64 = 6_378_137.0;
const F: f64 = 1.0 / 298.257_223_563;
const K0: f64 = 0.9996;

fn e2() -> f64 {
    F * (2.0 - F)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Utm {
    pub zone: u8,
    pub north: bool,
    pub easting: f64,
    pub northing: f64,
}

fn meridian_arc(phi: f64) -> f64 {
    let e2 = e2();
    let (e4, e6) = (e2 * e2, e2 * e2 * e2);
    A * ((1.0 - e2 / 4.0 - 3.0 * e4 / 64.0 - 5.0 * e6 / 256.0) * phi
        - (3.0 * e2 / 8.0 + 3.0 * e4 / 32.0 + 45.0 * e6 / 1024.0) * (2.0 * phi).sin()
        + (15.0 * e4 / 256.0 + 45.0 * e6 / 1024.0) * (4.0 * phi).sin()
        - (35.0 * e6 / 3072.0) * (6.0 * phi).sin())
}

/// Zone 1…60 from longitude.
pub fn zone_of(lon: f64) -> u8 {
    (((lon + 180.0) / 6.0).floor() as i32).clamp(0, 59) as u8 + 1
}

/// Projection in a given zone (a grid near a zone border stays in one zone).
pub fn to_utm_zone(lat: f64, lon: f64, zone: u8) -> Utm {
    let e2 = e2();
    let ep2 = e2 / (1.0 - e2);
    let phi = lat.to_radians();
    let lon0 = ((zone as f64 - 1.0) * 6.0 - 180.0 + 3.0).to_radians();
    let n = A / (1.0 - e2 * phi.sin().powi(2)).sqrt();
    let t = phi.tan().powi(2);
    let c = ep2 * phi.cos().powi(2);
    let a = phi.cos() * (lon.to_radians() - lon0);
    let m = meridian_arc(phi);
    let easting = K0
        * n
        * (a + (1.0 - t + c) * a.powi(3) / 6.0
            + (5.0 - 18.0 * t + t * t + 72.0 * c - 58.0 * ep2) * a.powi(5) / 120.0)
        + 500_000.0;
    let mut northing = K0
        * (m + n
            * phi.tan()
            * (a * a / 2.0
                + (5.0 - t + 9.0 * c + 4.0 * c * c) * a.powi(4) / 24.0
                + (61.0 - 58.0 * t + t * t + 600.0 * c - 330.0 * ep2) * a.powi(6) / 720.0));
    let north = lat >= 0.0;
    if !north {
        northing += 10_000_000.0;
    }
    Utm {
        zone,
        north,
        easting,
        northing,
    }
}

pub fn to_utm(lat: f64, lon: f64) -> Utm {
    to_utm_zone(lat, lon, zone_of(lon))
}

/// Inverse projection → (lat, lon) in degrees.
pub fn from_utm(u: &Utm) -> (f64, f64) {
    let e2 = e2();
    let ep2 = e2 / (1.0 - e2);
    let x = u.easting - 500_000.0;
    let y = if u.north {
        u.northing
    } else {
        u.northing - 10_000_000.0
    };
    let m = y / K0;
    let mu = m / (A * (1.0 - e2 / 4.0 - 3.0 * e2 * e2 / 64.0 - 5.0 * e2.powi(3) / 256.0));
    let e1 = (1.0 - (1.0 - e2).sqrt()) / (1.0 + (1.0 - e2).sqrt());
    let phi1 = mu
        + (3.0 * e1 / 2.0 - 27.0 * e1.powi(3) / 32.0) * (2.0 * mu).sin()
        + (21.0 * e1 * e1 / 16.0 - 55.0 * e1.powi(4) / 32.0) * (4.0 * mu).sin()
        + (151.0 * e1.powi(3) / 96.0) * (6.0 * mu).sin()
        + (1097.0 * e1.powi(4) / 512.0) * (8.0 * mu).sin();
    let n1 = A / (1.0 - e2 * phi1.sin().powi(2)).sqrt();
    let t1 = phi1.tan().powi(2);
    let c1 = ep2 * phi1.cos().powi(2);
    let r1 = A * (1.0 - e2) / (1.0 - e2 * phi1.sin().powi(2)).powf(1.5);
    let d = x / (n1 * K0);
    let lat = phi1
        - (n1 * phi1.tan() / r1)
            * (d * d / 2.0
                - (5.0 + 3.0 * t1 + 10.0 * c1 - 4.0 * c1 * c1 - 9.0 * ep2) * d.powi(4) / 24.0
                + (61.0 + 90.0 * t1 + 298.0 * c1 + 45.0 * t1 * t1 - 252.0 * ep2 - 3.0 * c1 * c1)
                    * d.powi(6)
                    / 720.0);
    let lon0 = (u.zone as f64 - 1.0) * 6.0 - 180.0 + 3.0;
    let lon = lon0
        + ((d - (1.0 + 2.0 * t1 + c1) * d.powi(3) / 6.0
            + (5.0 - 2.0 * c1 + 28.0 * t1 - 3.0 * c1 * c1 + 8.0 * ep2 + 24.0 * t1 * t1)
                * d.powi(5)
                / 120.0)
            / phi1.cos())
        .to_degrees();
    (lat.to_degrees(), lon)
}

/// MGRS reference: `33T WL 75981 73891` (`digits` 1…5 per axis).
pub fn mgrs(lat: f64, lon: f64, digits: u32) -> String {
    let u = to_utm(lat, lon);
    const BANDS: &[u8] = b"CDEFGHJKLMNPQRSTUVWX";
    let band = BANDS[(((lat + 80.0) / 8.0).floor() as i32).clamp(0, 19) as usize] as char;
    let cols: &[u8] = match u.zone % 3 {
        1 => b"ABCDEFGH",
        2 => b"JKLMNPQR",
        _ => b"STUVWXYZ",
    };
    const ROWS: &[u8] = b"ABCDEFGHJKLMNPQRSTUV";
    let col = cols[((u.easting / 100_000.0).floor() as usize)
        .saturating_sub(1)
        .min(7)] as char;
    let shift = if u.zone.is_multiple_of(2) { 5 } else { 0 };
    let row = ROWS[((u.northing / 100_000.0).floor() as usize + shift) % 20] as char;
    let d = digits.clamp(1, 5);
    let div = 10f64.powi(5 - d as i32);
    let e = ((u.easting % 100_000.0) / div).floor() as u64;
    let n = ((u.northing % 100_000.0) / div).floor() as u64;
    let w = d as usize;
    format!("{}{band} {col}{row} {e:0w$} {n:0w$}", u.zone)
}

/// Initial great-circle bearing, degrees 0…360 (0 = north).
pub fn bearing(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let dl = (lon2 - lon1).to_radians();
    let y = dl.sin() * p2.cos();
    let x = p1.cos() * p2.sin() - p1.sin() * p2.cos() * dl.cos();
    (y.atan2(x).to_degrees() + 360.0) % 360.0
}

/// Search form of a name: decomposed, without combining marks, lower case, single spaces;
/// letters without a decomposition are mapped by hand (đ, ł, ø, ß, æ, œ, ı).
pub fn fold(s: &str) -> String {
    use unicode_normalization::char::is_combining_mark;
    use unicode_normalization::UnicodeNormalization;
    let mut out = String::with_capacity(s.len());
    for c in s.nfd().filter(|c| !is_combining_mark(*c)) {
        match c {
            'đ' | 'Đ' => out.push('d'),
            'ł' | 'Ł' => out.push('l'),
            'ø' | 'Ø' => out.push('o'),
            'ß' => out.push_str("ss"),
            'æ' | 'Æ' => out.push_str("ae"),
            'œ' | 'Œ' => out.push_str("oe"),
            'ı' => out.push('i'),
            c => out.extend(c.to_lowercase()),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}
