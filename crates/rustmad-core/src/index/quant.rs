//! Вектор int8 со своим масштабом: `s = max|v|` (f32 LE) + `round(v / s × 127)`.
//! `v` — нормированный вектор, поэтому скалярное произведение = косинус.

/// Длина записи вектора размерности `dim`, байт.
pub fn record_len(dim: usize) -> usize {
    4 + dim
}

/// Нормирует вектор на месте. Нулевой вектор остаётся нулевым.
pub fn normalize(v: &mut [f32]) {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 && n.is_finite() {
        v.iter_mut().for_each(|x| *x /= n);
    }
}

/// Нормирует копию `v` и кодирует её в запись.
pub fn encode(v: &[f32]) -> Vec<u8> {
    let mut n = v.to_vec();
    normalize(&mut n);
    let s = n.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    let mut out = Vec::with_capacity(record_len(v.len()));
    out.extend_from_slice(&s.to_le_bytes());
    for x in &n {
        let q = if s > 0.0 {
            (x / s * 127.0).round()
        } else {
            0.0
        };
        out.push(q.clamp(-127.0, 127.0) as i8 as u8);
    }
    out
}

fn scale(rec: &[u8]) -> f32 {
    f32::from_le_bytes([rec[0], rec[1], rec[2], rec[3]])
}

/// Восстановленный (приблизительно нормированный) вектор.
pub fn decode(rec: &[u8]) -> Vec<f32> {
    let s = scale(rec) / 127.0;
    rec[4..].iter().map(|&b| b as i8 as f32 * s).collect()
}

/// Косинус нормированного запроса `q` и записи.
pub fn dot(q: &[f32], rec: &[u8]) -> f32 {
    let s = scale(rec);
    if s == 0.0 {
        return 0.0;
    }
    let sum: f32 = q
        .iter()
        .zip(&rec[4..])
        .map(|(a, &b)| a * (b as i8 as f32))
        .sum();
    sum * s / 127.0
}
