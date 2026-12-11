//! What the ground offers: where there is cover, where trees hide you, and
//! where the enemy can see you.
//!
//! The map is split into `CELL_M` cells. Each cell's cover and exposure are
//! worked out the first time they're asked for, then remembered, so a route
//! search only pays for the cells it actually looks at.

use crate::map::{MapDef, ObjectKind};

use super::weights;

/// The ground as seen from some enemy positions ("watchers").
pub struct Ground<'a> {
    map: &'a MapDef,
    /// Watchers' eye positions.
    watchers: Vec<[f32; 3]>,
    /// Cells per side.
    n: usize,
    /// World x/z of cell (0, 0)'s corner.
    origin: f32,
    /// Remembered values (NaN = not worked out yet).
    exposure: Vec<f32>,
    cover: Vec<f32>,
}

impl<'a> Ground<'a> {
    /// `watchers` are where the enemy stand (on the ground); they look from
    /// `WATCHER_EYE_M` above it. Only the first `MAX_WATCHERS` are used.
    pub fn new(map: &'a MapDef, watchers: &[[f32; 3]]) -> Self {
        let n = (map.size_m / weights::CELL_M).ceil().max(1.0) as usize;
        let eye = |p: &[f32; 3]| {
            [
                p[0],
                map.height_at(p[0], p[2]) + weights::WATCHER_EYE_M,
                p[2],
            ]
        };
        Self {
            map,
            watchers: watchers
                .iter()
                .take(weights::MAX_WATCHERS)
                .map(eye)
                .collect(),
            n,
            origin: -(n as f32) * weights::CELL_M / 2.0,
            exposure: vec![f32::NAN; n * n],
            cover: vec![f32::NAN; n * n],
        }
    }

    pub fn map(&self) -> &MapDef {
        self.map
    }

    pub fn side(&self) -> usize {
        self.n
    }

    /// The cell a point is in (points off the map are clamped onto it).
    pub fn cell_of(&self, p: [f32; 3]) -> usize {
        let i = |v: f32| {
            (((v - self.origin) / weights::CELL_M).floor().max(0.0) as usize).min(self.n - 1)
        };
        i(p[2]) * self.n + i(p[0])
    }

    /// The middle of a cell, on the ground.
    pub fn centre(&self, cell: usize) -> [f32; 3] {
        let (row, col) = (cell / self.n, cell % self.n);
        let x = self.origin + (col as f32 + 0.5) * weights::CELL_M;
        let z = self.origin + (row as f32 + 0.5) * weights::CELL_M;
        [x, self.map.height_at(x, z), z]
    }

    /// Cells next to `cell` (eight ways), with the distance to each.
    pub fn neighbours(&self, cell: usize) -> impl Iterator<Item = (usize, f32)> + '_ {
        let (row, col) = ((cell / self.n) as i64, (cell % self.n) as i64);
        let n = self.n as i64;
        [
            (-1, -1),
            (-1, 0),
            (-1, 1),
            (0, -1),
            (0, 1),
            (1, -1),
            (1, 0),
            (1, 1),
        ]
        .into_iter()
        .filter_map(move |(dr, dc): (i64, i64)| {
            let (r, c) = (row + dr, col + dc);
            ((0..n).contains(&r) && (0..n).contains(&c)).then(|| {
                let len = if dr != 0 && dc != 0 {
                    weights::CELL_M * std::f32::consts::SQRT_2
                } else {
                    weights::CELL_M
                };
                ((r * n + c) as usize, len)
            })
        })
    }

    /// Cover at a cell (0 none .. 1 full), remembered.
    pub fn cover_at(&mut self, cell: usize) -> f32 {
        if self.cover[cell].is_nan() {
            self.cover[cell] = self.cover_near(self.centre(cell));
        }
        self.cover[cell]
    }

    /// How much the enemy see of a cell (0 hidden .. 1 seen by every
    /// watcher), remembered.
    pub fn exposure_at(&mut self, cell: usize) -> f32 {
        if self.exposure[cell].is_nan() {
            self.exposure[cell] = self.exposure_of(self.centre(cell));
        }
        self.exposure[cell]
    }

    /// Cover near a point: boulders, logs and barricades are full cover, trees
    /// half. 0 none .. 1 full.
    pub fn cover_near(&self, p: [f32; 3]) -> f32 {
        let mut cover = 0.0;
        for (_, o) in self.map.objects_within(p, weights::COVER_RADIUS_M) {
            cover += match o.kind {
                ObjectKind::Boulder
                | ObjectKind::Barricade
                | ObjectKind::Log
                | ObjectKind::Stump
                | ObjectKind::Hedgerow
                | ObjectKind::Building => weights::HARD_COVER,
                ObjectKind::Tree => weights::SOFT_COVER,
                ObjectKind::AmmoBox => 0.0,
            };
        }
        f32::min(cover, 1.0)
    }

    /// Is a point under a tree's canopy?
    pub fn concealed(&self, p: [f32; 3]) -> bool {
        concealed(self.map, p)
    }

    /// How much the watchers see of someone standing at `p` (0..1). Canopy
    /// hides part of them.
    pub fn exposure_of(&self, p: [f32; 3]) -> f32 {
        if self.watchers.is_empty() {
            return 0.0;
        }
        let body = [p[0], p[1] + weights::MOVER_HEIGHT_M, p[2]];
        let seen = self
            .watchers
            .iter()
            .filter(|w| self.can_see(**w, body))
            .count() as f32
            / self.watchers.len() as f32;
        if seen > 0.0 && self.concealed(p) {
            seen * (1.0 - weights::CONCEALMENT)
        } else {
            seen
        }
    }

    /// Can someone with eyes at `eye` see the point `at`? (In range, and
    /// neither the ground nor an object in between.)
    pub fn can_see(&self, eye: [f32; 3], at: [f32; 3]) -> bool {
        flat(eye, at) <= weights::SIGHT_MAX_M && clear_sight(self.map, eye, at)
    }
}

/// Is a point under a tree's canopy?
pub fn concealed(map: &MapDef, p: [f32; 3]) -> bool {
    map.objects_within(p, 12.0)
        .into_iter()
        .any(|(_, o)| o.kind == ObjectKind::Tree && flat(o.position, p) < o.canopy_m)
}

/// Is the straight line from `a` to `b` free of ground and objects?
pub fn clear_sight(map: &MapDef, a: [f32; 3], b: [f32; 3]) -> bool {
    let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    if len < 0.5 {
        return true;
    }
    // The ground, sampled along the line (cheap, so first).
    let steps = (flat(a, b) / weights::SIGHT_STEP_M).ceil().max(1.0) as usize;
    for k in 1..steps {
        let t = k as f32 / steps as f32;
        let p = [a[0] + d[0] * t, a[1] + d[1] * t, a[2] + d[2] * t];
        if map.height_at(p[0], p[2]) > p[1] {
            return false;
        }
    }
    // Objects: only those in the cells the line passes through. Cover right
    // at either end doesn't count: people lean over or round their own
    // sandbags, and round the tree they're hiding behind.
    let dir = [d[0] / len, d[1] / len, d[2] / len];
    let near = weights::OWN_COVER_M;
    if len <= 2.0 * near {
        return true;
    }
    let from = [
        a[0] + dir[0] * near,
        a[1] + dir[1] * near,
        a[2] + dir[2] * near,
    ];
    let span = len - 2.0 * near;
    let ids: Vec<u32> = match &map.index {
        Some(index) => index.along_ray(from, dir, span),
        None => (0..map.objects.len() as u32).collect(),
    };
    !ids.into_iter()
        .any(|id| map.objects[id as usize].raycast(from, dir, span).is_some())
}

/// Horizontal distance.
pub fn flat(a: [f32; 3], b: [f32; 3]) -> f32 {
    let (dx, dz) = (b[0] - a[0], b[2] - a[2]);
    (dx * dx + dz * dz).sqrt()
}
