//! Magnetic declination by the World Magnetic Model 2025 (NOAA NCEI / BGS, public
//! domain). Spherical harmonics to degree 12 with Schmidt semi-normalised coefficients.

use std::sync::OnceLock;

const COF: &str = include_str!("WMM2025.COF");
const N: usize = 12;
/// WMM reference radius, km.
const A_REF: f64 = 6371.2;
/// WGS84.
const A: f64 = 6378.137;
const F: f64 = 1.0 / 298.257_223_563;

struct Model {
    epoch: f64,
    /// `[n][m]`: g, h, g dot, h dot — already scaled by the Schmidt factors.
    c: [[[f64; 4]; N + 1]; N + 1],
}

fn model() -> &'static Model {
    static M: OnceLock<Model> = OnceLock::new();
    M.get_or_init(|| {
        let mut lines = COF.lines();
        let epoch: f64 = lines
            .next()
            .and_then(|l| l.split_whitespace().next()?.parse().ok())
            .expect("WMM2025.COF header");
        let mut c = [[[0.0; 4]; N + 1]; N + 1];
        for l in lines {
            let v: Vec<&str> = l.split_whitespace().collect();
            if v.len() < 6 {
                break;
            }
            let (Ok(n), Ok(m)) = (v[0].parse::<usize>(), v[1].parse::<usize>()) else {
                break;
            };
            for k in 0..4 {
                c[n][m][k] = v[2 + k].parse().expect("WMM2025.COF number");
            }
        }
        // Schmidt factors: the Legendre functions below are Gauss-normalised.
        let mut s = [[0.0f64; N + 1]; N + 1];
        s[0][0] = 1.0;
        for n in 1..=N {
            s[n][0] = s[n - 1][0] * (2 * n - 1) as f64 / n as f64;
            for m in 1..=n {
                let k = if m == 1 { 2.0 } else { 1.0 };
                s[n][m] = s[n][m - 1] * ((n - m + 1) as f64 * k / (n + m) as f64).sqrt();
            }
        }
        for n in 1..=N {
            for m in 0..=n {
                for v in &mut c[n][m] {
                    *v *= s[n][m];
                }
            }
        }
        Model { epoch, c }
    })
}

/// Declination (degrees, east positive) at sea level.
pub fn declination(lat: f64, lon: f64, year: f64) -> f64 {
    declination_at(lat, lon, 0.0, year)
}

/// Declination (degrees, east positive) at `height_km` above the WGS84 ellipsoid.
pub fn declination_at(lat: f64, lon: f64, height_km: f64, year: f64) -> f64 {
    let m = model();
    let t = year - m.epoch;
    // Geodetic → geocentric.
    let phi = lat.to_radians();
    let e2 = F * (2.0 - F);
    let rc = A / (1.0 - e2 * phi.sin().powi(2)).sqrt();
    let p = (rc + height_km) * phi.cos();
    let z = (rc * (1.0 - e2) + height_km) * phi.sin();
    let r = p.hypot(z);
    let phi_c = (z / r).asin();
    let lam = lon.to_radians();
    // θ = colatitude.
    let ct = phi_c.sin();
    let st = phi_c.cos().max(1e-12);

    let mut pn = [[0.0f64; N + 1]; N + 1];
    let mut dp = [[0.0f64; N + 1]; N + 1];
    pn[0][0] = 1.0;
    for n in 1..=N {
        for mm in 0..=n {
            if n == mm {
                pn[n][n] = st * pn[n - 1][n - 1];
                dp[n][n] = st * dp[n - 1][n - 1] + ct * pn[n - 1][n - 1];
            } else if n == 1 {
                pn[1][0] = ct * pn[0][0];
                dp[1][0] = ct * dp[0][0] - st * pn[0][0];
            } else {
                let k = if n > mm + 1 {
                    (((n - 1) * (n - 1) - mm * mm) as f64) / (((2 * n - 1) * (2 * n - 3)) as f64)
                } else {
                    0.0
                };
                let p2 = if n >= 2 { pn[n - 2][mm] } else { 0.0 };
                let d2 = if n >= 2 { dp[n - 2][mm] } else { 0.0 };
                pn[n][mm] = ct * pn[n - 1][mm] - k * p2;
                dp[n][mm] = ct * dp[n - 1][mm] - st * pn[n - 1][mm] - k * d2;
            }
        }
    }

    let (mut br, mut bt, mut bp) = (0.0, 0.0, 0.0);
    let ar = A_REF / r;
    for n in 1..=N {
        let arn = ar.powi(n as i32 + 2);
        for mm in 0..=n {
            let [g, h, gd, hd] = m.c[n][mm];
            let (g, h) = (g + t * gd, h + t * hd);
            let (sm, cm) = (mm as f64 * lam).sin_cos();
            let gh = g * cm + h * sm;
            br += (n + 1) as f64 * arn * gh * pn[n][mm];
            bt -= arn * gh * dp[n][mm];
            bp += arn * mm as f64 * (-g * sm + h * cm) * pn[n][mm];
        }
    }
    bp /= -st;
    // Geocentric north, east, down → geodetic north.
    let (xc, y, zc) = (-bt, bp, -br);
    let psi = phi_c - phi;
    let x = xc * psi.cos() - zc * psi.sin();
    y.atan2(x).to_degrees()
}
