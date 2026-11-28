//! Сферический k-means для центров IVF: векторы и центры нормированы,
//! близость — скалярное произведение. Потоки — `std::thread::scope`.

use crate::index::quant::normalize;
use std::io::{self, Read, Write};
use std::path::Path;

/// Число центров для коллекции из `n` точек: `n / 2048`, от 1 до 4096.
pub fn k_for(n: u64) -> usize {
    (n / 2048).clamp(1, 4096) as usize
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn dotf(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// Выполняет `f(start, part)` над частями `0..n` в потоках; результаты по порядку.
fn par<T: Send>(n: usize, f: impl Fn(usize, usize) -> T + Sync) -> Vec<T> {
    let t = threads().min(n.max(1));
    let step = n.div_ceil(t).max(1);
    std::thread::scope(|s| {
        let hs: Vec<_> = (0..n)
            .step_by(step)
            .map(|start| {
                let f = &f;
                s.spawn(move || f(start, (start + step).min(n)))
            })
            .collect();
        hs.into_iter()
            .map(|h| h.join().expect("kmeans thread"))
            .collect()
    })
}

/// Номер ближайшего центра.
pub fn nearest(centroids: &[f32], dim: usize, v: &[f32]) -> u32 {
    let mut best = (0u32, f32::NEG_INFINITY);
    for (i, c) in centroids.chunks_exact(dim).enumerate() {
        let d = dotf(c, v);
        if d > best.1 {
            best = (i as u32, d);
        }
    }
    best.0
}

/// `n` ближайших центров, от ближнего к дальнему.
pub fn top_n(centroids: &[f32], dim: usize, q: &[f32], n: usize) -> Vec<u32> {
    let mut all: Vec<(u32, f32)> = centroids
        .chunks_exact(dim)
        .enumerate()
        .map(|(i, c)| (i as u32, dotf(c, q)))
        .collect();
    let n = n.min(all.len());
    if n == 0 {
        return Vec::new();
    }
    all.select_nth_unstable_by(n - 1, |a, b| b.1.total_cmp(&a.1));
    all.truncate(n);
    all.sort_by(|a, b| b.1.total_cmp(&a.1));
    all.into_iter().map(|(i, _)| i).collect()
}

/// Обучает `k` нормированных центров на выборке (`sample` — векторы подряд).
/// Начало — k-means++ (выбор с весом расстояния), затем `iters` шагов Ллойда.
pub fn train(sample: &[f32], dim: usize, k: usize, iters: usize, seed: u64) -> Vec<f32> {
    let mut pts = sample.to_vec();
    pts.chunks_exact_mut(dim).for_each(normalize);
    let n = pts.len() / dim;
    let mut rng = Rng(seed | 1);
    if n == 0 || k == 0 {
        return vec![0.0; k * dim];
    }
    let p = |i: usize| &pts[i * dim..(i + 1) * dim];

    // k-means++: расстояние 1 − cos до ближайшего уже выбранного центра.
    let mut cents: Vec<f32> = Vec::with_capacity(k * dim);
    cents.extend_from_slice(p(rng.below(n)));
    let mut dist: Vec<f32> = vec![f32::INFINITY; n];
    while cents.len() < k * dim {
        let last = &cents[cents.len() - dim..];
        let parts = par(n, |a, b| {
            (a..b)
                .map(|i| dist[i].min((1.0 - dotf(p(i), last)).max(0.0)))
                .collect::<Vec<f32>>()
        });
        dist = parts.concat();
        let total: f64 = dist.iter().map(|&d| d as f64).sum();
        let pick = if total > 0.0 {
            let mut r = rng.unit() * total;
            let mut pick = n - 1;
            for (i, &d) in dist.iter().enumerate() {
                r -= d as f64;
                if r <= 0.0 {
                    pick = i;
                    break;
                }
            }
            pick
        } else {
            rng.below(n)
        };
        cents.extend_from_slice(p(pick));
    }

    for _ in 0..iters {
        let parts = par(n, |a, b| {
            let mut sums = vec![0.0f32; k * dim];
            let mut counts = vec![0u64; k];
            for i in a..b {
                let c = nearest(&cents, dim, p(i)) as usize;
                counts[c] += 1;
                sums[c * dim..(c + 1) * dim]
                    .iter_mut()
                    .zip(p(i))
                    .for_each(|(s, x)| *s += x);
            }
            (sums, counts)
        });
        let mut sums = vec![0.0f32; k * dim];
        let mut counts = vec![0u64; k];
        for (s, c) in parts {
            sums.iter_mut().zip(&s).for_each(|(a, b)| *a += b);
            counts.iter_mut().zip(&c).for_each(|(a, b)| *a += b);
        }
        for c in 0..k {
            let dst = &mut cents[c * dim..(c + 1) * dim];
            if counts[c] == 0 {
                dst.copy_from_slice(p(rng.below(n)));
            } else {
                dst.copy_from_slice(&sums[c * dim..(c + 1) * dim]);
                normalize(dst);
            }
        }
    }
    cents
}

const MAGIC: &[u8; 4] = b"RMC1";

/// Пишет центры: `RMC1`, dim u32 LE, k u32 LE, f32 LE. Через временный файл.
pub fn save(path: &Path, centroids: &[f32], dim: usize) -> io::Result<()> {
    let mut buf = Vec::with_capacity(12 + centroids.len() * 4);
    buf.extend_from_slice(MAGIC);
    buf.extend_from_slice(&(dim as u32).to_le_bytes());
    buf.extend_from_slice(&((centroids.len() / dim.max(1)) as u32).to_le_bytes());
    for x in centroids {
        buf.extend_from_slice(&x.to_le_bytes());
    }
    let tmp = path.with_extension("bin.tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(&buf)?;
    f.sync_data()?;
    std::fs::rename(tmp, path)
}

pub fn load(path: &Path) -> io::Result<(Vec<f32>, usize)> {
    let mut buf = Vec::new();
    std::fs::File::open(path)?.read_to_end(&mut buf)?;
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "bad centroids file");
    if buf.len() < 12 || &buf[..4] != MAGIC {
        return Err(bad());
    }
    let dim = u32::from_le_bytes(buf[4..8].try_into().unwrap()) as usize;
    let k = u32::from_le_bytes(buf[8..12].try_into().unwrap()) as usize;
    let body = &buf[12..];
    if body.len() != k * dim * 4 {
        return Err(bad());
    }
    let c = body
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    Ok((c, dim))
}
