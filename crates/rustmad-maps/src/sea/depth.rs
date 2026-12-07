//! Depth grids. Depth is in metres, positive down; a negative value is above the datum
//! (drying or land). Real grids (EMODnet, GEBCO files) come in plan 5a-2.

/// Where a depth comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Emodnet,
    Gebco,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Self::Emodnet => "EMODnet",
            Self::Gebco => "GEBCO",
        }
    }

    /// Approximate cell size in metres.
    pub fn cell_m(self) -> f64 {
        match self {
            Self::Emodnet => 115.0,
            Self::Gebco => 450.0,
        }
    }
}

pub trait DepthGrid: Send + Sync {
    /// `[west, south, east, north]` in degrees.
    fn bbox(&self) -> [f64; 4];
    fn source(&self) -> Source;
    /// Depth of the cell that holds the point; `None` — outside or no data.
    fn depth(&self, lat: f64, lon: f64) -> Option<f32>;
}

/// A grid held in memory, row 0 = north.
pub struct MemGrid {
    bbox: [f64; 4],
    cols: usize,
    rows: usize,
    values: Vec<f32>,
    source: Source,
}

impl MemGrid {
    pub fn new(bbox: [f64; 4], cols: usize, rows: usize, values: Vec<f32>, source: Source) -> Self {
        assert_eq!(values.len(), cols * rows, "values must be cols × rows");
        MemGrid {
            bbox,
            cols,
            rows,
            values,
            source,
        }
    }
}

/// Cell index of `v` in `[lo, hi]` split into `n` cells (the high edge is in the last cell).
fn cell(v: f64, lo: f64, hi: f64, n: usize) -> Option<usize> {
    if !(lo..=hi).contains(&v) || n == 0 {
        return None;
    }
    Some((((v - lo) / (hi - lo) * n as f64) as usize).min(n - 1))
}

impl DepthGrid for MemGrid {
    fn bbox(&self) -> [f64; 4] {
        self.bbox
    }

    fn source(&self) -> Source {
        self.source
    }

    fn depth(&self, lat: f64, lon: f64) -> Option<f32> {
        let [w, s, e, n] = self.bbox;
        let c = cell(lon, w, e, self.cols)?;
        // Row 0 is north: count from the north edge.
        let r = cell(n - lat, 0.0, n - s, self.rows)?;
        let v = self.values[r * self.cols + c];
        (!v.is_nan()).then_some(v)
    }
}

/// All depth grids; the finest one with data answers.
pub struct Depths(pub Vec<Box<dyn DepthGrid>>);

impl Depths {
    pub fn sample(&self, lat: f64, lon: f64) -> Option<(f32, Source)> {
        let mut best: Option<(f32, Source)> = None;
        for g in &self.0 {
            if let Some(d) = g.depth(lat, lon) {
                if best.is_none_or(|(_, s)| g.source().cell_m() < s.cell_m()) {
                    best = Some((d, g.source()));
                }
            }
        }
        best
    }
}
