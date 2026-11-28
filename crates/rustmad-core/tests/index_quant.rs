use rustmad_core::index::{ids, quant};
use rustmad_core::qdrant::PointId;

fn rand_vec(n: usize, mut seed: u64) -> Vec<f32> {
    (0..n)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % 2000) as f32 / 1000.0 - 1.0
        })
        .collect()
}

#[test]
fn quant_roundtrip_cosine_close() {
    let v = rand_vec(768, 42);
    let mut q = v.clone();
    quant::normalize(&mut q);
    let rec = quant::encode(&v);
    assert_eq!(rec.len(), quant::record_len(768));
    assert!(quant::dot(&q, &rec) > 0.999);
}

#[test]
fn quant_small_components_keep_precision() {
    let mut v: Vec<f32> = rand_vec(768, 7).iter().map(|x| x * 0.01).collect();
    v[3] = 0.05;
    let back = quant::decode(&quant::encode(&v));
    let mut n = v.clone();
    quant::normalize(&mut n);
    let cos: f32 = n.iter().zip(&back).map(|(a, b)| a * b).sum();
    assert!(cos > 0.99, "{cos}");
}

#[test]
fn quant_zero_vector_no_nan() {
    let v = vec![0.0f32; 16];
    let rec = quant::encode(&v);
    let q = vec![0.25f32; 16];
    let d = quant::dot(&q, &rec);
    assert_eq!(d, 0.0);
}

#[test]
fn ids_roundtrip_uuid_and_num() {
    let u = PointId::Uuid("0a1b2c3d-4e5f-6071-8293-a4b5c6d7e8f9".into());
    assert_eq!(ids::decode(ids::encode(&u).unwrap()), u);
    let n = PointId::Num(123456789);
    assert_eq!(ids::decode(ids::encode(&n).unwrap()), n);
    assert!(ids::encode(&PointId::Uuid("not-a-uuid".into())).is_err());
}
