use rustmad_core::index::kmeans;

#[test]
fn kmeans_separates_clusters() {
    let dim = 8;
    let mut sample = Vec::new();
    let mut s = 1u64;
    for c in 0..3 {
        for _ in 0..100 {
            for j in 0..dim {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                let noise = (s % 100) as f32 / 1000.0;
                sample.push(if j == c { 1.0 } else { noise });
            }
        }
    }
    let cents = kmeans::train(&sample, dim, 3, 15, 9);
    assert_eq!(cents.len(), 3 * dim);
    let label = |i: usize| kmeans::nearest(&cents, dim, &sample[i * dim..(i + 1) * dim]);
    for c in 0..3 {
        let l0 = label(c * 100);
        for i in 0..100 {
            assert_eq!(label(c * 100 + i), l0);
        }
    }
    assert_ne!(label(0), label(100));
    assert_ne!(label(0), label(200));
    assert_ne!(label(100), label(200));
    let top = kmeans::top_n(&cents, dim, &sample[0..dim], 2);
    assert_eq!(top.len(), 2);
    assert_eq!(top[0], label(0));
}

#[test]
fn kmeans_k_for_bounds() {
    assert_eq!(kmeans::k_for(0), 1);
    assert_eq!(kmeans::k_for(50_000), 24);
    assert_eq!(kmeans::k_for(8_400_000), 4096);
    assert_eq!(kmeans::k_for(u64::MAX), 4096);
}

#[test]
fn kmeans_save_load_roundtrip() {
    let p = std::env::temp_dir().join(format!("rustmad-cents-{}.bin", std::process::id()));
    let c = vec![0.5f32, -0.5, 1.0, 0.0, 0.25, 0.75];
    kmeans::save(&p, &c, 3).unwrap();
    assert_eq!(kmeans::load(&p).unwrap(), (c, 3));
    let _ = std::fs::remove_file(&p);
}
