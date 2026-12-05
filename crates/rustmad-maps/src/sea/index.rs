//! Loaded sea data with R-trees: objects near a point, search by name, first coastline
//! crossing of a leg.

use super::{CoastSeg, SeaKind, SeaObject};
use rstar::primitives::{GeomWithData, Rectangle};
use rstar::{RTree, AABB};

type ObjPoint = GeomWithData<[f64; 2], usize>;
type SegBox = GeomWithData<Rectangle<[f64; 2]>, usize>;

const M_PER_DEG: f64 = 111_320.0;

/// Distance in metres between two points (equirectangular; good to well under 1 % for
/// the short distances of hazard checks).
pub fn dist_m(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let k = ((lat1 + lat2) / 2.0).to_radians().cos();
    let dx = (lon2 - lon1) * k;
    let dy = lat2 - lat1;
    (dx * dx + dy * dy).sqrt() * M_PER_DEG
}

/// Sea objects and coastline of all selected regions.
pub struct SeaData {
    pub objects: Vec<SeaObject>,
    coast: Vec<CoastSeg>,
    obj_tree: RTree<ObjPoint>,
    coast_tree: RTree<SegBox>,
}

impl SeaData {
    pub fn new(objects: Vec<SeaObject>, coast: Vec<CoastSeg>) -> Self {
        let obj_tree = RTree::bulk_load(
            objects
                .iter()
                .enumerate()
                .map(|(i, o)| GeomWithData::new([o.lon, o.lat], i))
                .collect(),
        );
        let coast_tree = RTree::bulk_load(
            coast
                .iter()
                .enumerate()
                .map(|(i, s)| GeomWithData::new(Rectangle::from_corners(s.a, s.b), i))
                .collect(),
        );
        SeaData {
            objects,
            coast,
            obj_tree,
            coast_tree,
        }
    }

    pub fn coast(&self) -> &[CoastSeg] {
        &self.coast
    }

    /// Objects within `radius_m` of the point, nearest first.
    pub fn near(&self, lat: f64, lon: f64, radius_m: f64) -> Vec<&SeaObject> {
        let dlat = radius_m / M_PER_DEG;
        let dlon = dlat / lat.to_radians().cos().max(0.01);
        let env = AABB::from_corners([lon - dlon, lat - dlat], [lon + dlon, lat + dlat]);
        let mut hits: Vec<(f64, &SeaObject)> = self
            .obj_tree
            .locate_in_envelope(&env)
            .map(|p| &self.objects[p.data])
            .map(|o| (dist_m(lat, lon, o.lat, o.lon), o))
            .filter(|(d, _)| *d <= radius_m)
            .collect();
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        hits.into_iter().map(|(_, o)| o).collect()
    }

    /// Objects whose name matches `q` (folded: case and accents ignored): exact names
    /// first, then prefixes, then other matches.
    pub fn find(&self, q: &str, kind: Option<SeaKind>, limit: usize) -> Vec<&SeaObject> {
        let q = crate::geo::fold(q);
        if q.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<(u8, &SeaObject)> = self
            .objects
            .iter()
            .filter(|o| kind.is_none_or(|k| o.kind == k))
            .filter_map(|o| {
                let n = crate::geo::fold(o.name.as_deref()?);
                let rank = if n == q {
                    0
                } else if n.starts_with(&q) {
                    1
                } else if n.contains(&q) {
                    2
                } else {
                    return None;
                };
                Some((rank, o))
            })
            .collect();
        hits.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
        // One object per (name, kind, osm): hazard ways give one object per node.
        hits.dedup_by(|a, b| a.1.osm == b.1.osm && a.1.kind == b.1.kind);
        hits.into_iter().take(limit).map(|(_, o)| o).collect()
    }

    /// The first point (from `p`) where the leg `p`→`q` (`[lon, lat]`) crosses the
    /// coastline; `None` when it does not.
    pub fn crossing(&self, p: [f64; 2], q: [f64; 2]) -> Option<[f64; 2]> {
        let env = AABB::from_corners(p, q);
        let r = [q[0] - p[0], q[1] - p[1]];
        self.coast_tree
            .locate_in_envelope_intersecting(&env)
            .filter_map(|b| {
                let s = &self.coast[b.data];
                let d = [s.b[0] - s.a[0], s.b[1] - s.a[1]];
                let den = r[0] * d[1] - r[1] * d[0];
                if den.abs() < 1e-15 {
                    return None; // parallel
                }
                let w = [s.a[0] - p[0], s.a[1] - p[1]];
                let t = (w[0] * d[1] - w[1] * d[0]) / den;
                let u = (w[0] * r[1] - w[1] * r[0]) / den;
                ((0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u)).then_some(t)
            })
            .min_by(f64::total_cmp)
            .map(|t| [p[0] + t * r[0], p[1] + t * r[1]])
    }
}
