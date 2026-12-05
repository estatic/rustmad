//! Route near people: `route_dbg <maps dir> <from name> <lat> <lon>`. Prints length, time,
//! "people-km" (from `Router::analyze`: length × the router's closeness to places, villages without a
//! population tag counted at 300 / hamlets 50) and the towns of 20 000+ whose inner half-zone the route enters.
use rustmad_maps::graph::haversine;
use rustmad_maps::route::{zone_radius_m, Level, Router, Settings};

fn eff(kind: &str, pop: u64) -> u64 {
    if pop > 0 {
        return pop;
    }
    match kind {
        "city" => 50_000,
        "suburb" => 10_000,
        "town" => 5_000,
        "village" => 300,
        "hamlet" => 50,
        _ => 0,
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = std::path::PathBuf::from(&a[1]);
    let t = std::time::Instant::now();
    let (g, order) = rustmad_maps::graph::load(&dir).unwrap();
    let places = g.places.clone();
    let (r, _) = Router::new(g, Some(order));
    eprintln!("router ready in {:.0} s", t.elapsed().as_secs_f32());
    // <from>: a place name or "lat,lon".
    let start: [f64; 2] = match a[2]
        .split_once(',')
        .and_then(|(x, y)| Some([y.trim().parse().ok()?, x.trim().parse().ok()?]))
    {
        Some(p) => p,
        None => {
            let h = &r.find_place(&a[2], 1)[0];
            [h.lon, h.lat]
        }
    };
    let to = [a[4].parse::<f64>().unwrap(), a[3].parse::<f64>().unwrap()];
    let zones: Vec<(f64, f64, f64, &str, u64)> = places
        .iter()
        .map(|p| (p, eff(&p.kind, p.population)))
        .filter(|(_, e)| *e > 0)
        .map(|(p, e)| {
            (
                p.lat,
                p.lon,
                zone_radius_m(e),
                p.name.as_str(),
                p.population,
            )
        })
        .collect();
    for (label, lvl) in [
        ("allow", Level::Allow),
        ("little", Level::Little),
        ("strong", Level::Strong),
    ] {
        let s = Settings {
            people: lvl,
            ..Settings::default()
        };
        let rt = r.route(&[start, to], &s).unwrap();
        let pk = r.analyze(&[start, to], &s).unwrap().totals.people_km;
        let mut first30 = Vec::new();
        let mut big = Vec::new();
        let mut dist = 0.0;
        for w in rt.geometry.windows(2) {
            let d = haversine(w[0][1], w[0][0], w[1][1], w[1][0]);
            let (lat, lon) = ((w[0][1] + w[1][1]) / 2.0, (w[0][0] + w[1][0]) / 2.0);
            let mut c: f64 = 0.0;
            for z in zones
                .iter()
                .filter(|z| (z.0 - lat).abs() < 0.15 && (z.1 - lon).abs() < 0.2)
            {
                let dd = haversine(z.0, z.1, lat, lon);
                c = c.max(((z.2 - dd) / (z.2 / 2.0)).clamp(0.0, 1.0));
                if dd < z.2 / 2.0 && z.4 >= 20_000 && !big.contains(&z.3) {
                    big.push(z.3);
                }
                if dist < 30_000.0 && dd < 600.0 && !first30.contains(&z.3) {
                    first30.push(z.3);
                }
            }
            dist += d;
        }
        println!(
            "{label:>6}: {:4.0} km {:4.0} min  people-km {:4.0}  big towns (inner half): {}",
            rt.length_m as f64 / 1e3,
            rt.time_s as f64 / 60.0,
            pk,
            big.join(", ")
        );
        println!("        first 30 km: {}", first30.join(" → "));
    }
}
