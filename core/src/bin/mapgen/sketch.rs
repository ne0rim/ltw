//! A map sketch, as `art-source/scripts/blender/read_sketch.py` reads it out
//! of the drawing in Blender: the ground every 4 m, what's where, the towns
//! and farms, the roads traced to lines, and the forces.

use std::fs;
use std::path::PathBuf;

use serde::Deserialize;

/// Samples per side, 4 m apart.
pub const N: usize = 513;

/// What's where (the colours of the sketch's "Map" palette).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Land {
    Fields,
    Woods,
    Town,
    Road,
    Water,
    Open,
}

impl Land {
    fn from(v: u8) -> Land {
        match v {
            1 => Land::Woods,
            2 => Land::Town,
            3 => Land::Road,
            4 => Land::Water,
            5 => Land::Open,
            _ => Land::Fields,
        }
    }
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum PlaceKind {
    Town,
    Farm,
}

/// A town or a farm: a grey patch on the sketch.
#[derive(Deserialize, Clone, Debug)]
pub struct Place {
    pub kind: PlaceKind,
    pub centre: [f32; 2],
}

/// A platoon's arrow: where it starts (x, z) and its compass facing.
#[derive(Deserialize, Clone, Debug)]
pub struct Force {
    pub name: String,
    pub side: String,
    pub x: f32,
    pub z: f32,
    pub facing: f32,
}

pub struct Sketch {
    pub size_m: f32,
    pub heights: Vec<f32>,
    land: Vec<u8>,
    places_at: Vec<u8>,
    pub places: Vec<Place>,
    pub roads: Vec<Vec<[f32; 2]>>,
    pub forces: Vec<Force>,
    /// How far each sample is from water (m).
    water_m: Vec<f32>,
    /// How far each sample is inside water, from its edge (m).
    inside_water_m: Vec<f32>,
    /// How much of the ground round each sample is woods (0..1).
    woods: Vec<f32>,
}

impl Sketch {
    pub fn load(map: &str, size_m: f32) -> Sketch {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../art-source/maps")
            .join(map)
            .join("sketch");
        let read = |name: &str| {
            fs::read(dir.join(name)).unwrap_or_else(|e| {
                panic!(
                    "{}: {e}. Read the sketch first (art-source/scripts/blender/read_sketch.py)",
                    dir.join(name).display()
                )
            })
        };
        let json = |name: &str| String::from_utf8(read(name)).expect("UTF-8");
        let heights: Vec<f32> = read("heights.f32")
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        let land = read("land.u8");
        let places_at = read("places.u8");
        assert!(heights.len() == N * N && land.len() == N * N && places_at.len() == N * N);
        let mut sketch = Sketch {
            size_m,
            heights,
            land,
            places_at,
            places: serde_json::from_str(&json("places.json")).expect("places.json"),
            roads: serde_json::from_str(&json("roads.json")).expect("roads.json"),
            forces: serde_json::from_str(&json("forces.json")).expect("forces.json"),
            water_m: Vec::new(),
            inside_water_m: Vec::new(),
            woods: Vec::new(),
        };
        let step = sketch.step();
        let water: Vec<bool> = sketch.land.iter().map(|&v| v == 4).collect();
        sketch.water_m = distance(&water, step);
        let dry: Vec<bool> = water.iter().map(|w| !w).collect();
        sketch.inside_water_m = distance(&dry, step);
        let woods: Vec<f32> = sketch
            .land
            .iter()
            .map(|&v| if v == 1 { 1.0 } else { 0.0 })
            .collect();
        sketch.woods = blur(&blur(&woods));
        sketch
    }

    pub fn step(&self) -> f32 {
        self.size_m / (N - 1) as f32
    }

    /// The nearest sample to a spot.
    fn index(&self, x: f32, z: f32) -> usize {
        let i = |v: f32| {
            ((v + self.size_m * 0.5) / self.step())
                .round()
                .clamp(0.0, (N - 1) as f32) as usize
        };
        i(z) * N + i(x)
    }

    /// A smooth value between the four samples round a spot.
    fn between(&self, grid: &[f32], x: f32, z: f32) -> f32 {
        let f = |v: f32| ((v + self.size_m * 0.5) / self.step()).clamp(0.0, (N - 1) as f32 - 1e-3);
        let (fx, fz) = (f(x), f(z));
        let (ix, iz) = (fx as usize, fz as usize);
        let (tx, tz) = (fx - ix as f32, fz - iz as f32);
        let g = |a: usize, b: usize| grid[b * N + a];
        let top = g(ix, iz) + (g(ix + 1, iz) - g(ix, iz)) * tx;
        let low = g(ix, iz + 1) + (g(ix + 1, iz + 1) - g(ix, iz + 1)) * tx;
        top + (low - top) * tz
    }

    pub fn land(&self, x: f32, z: f32) -> Land {
        Land::from(self.land[self.index(x, z)])
    }

    /// The town or farm a spot is in.
    pub fn place(&self, x: f32, z: f32) -> Option<&Place> {
        match self.places_at[self.index(x, z)] {
            0 => None,
            k => self.places.get(k as usize - 1),
        }
    }

    pub fn in_town(&self, x: f32, z: f32) -> bool {
        self.place(x, z).is_some_and(|p| p.kind == PlaceKind::Town)
    }

    pub fn water_m(&self, x: f32, z: f32) -> f32 {
        self.between(&self.water_m, x, z)
    }

    pub fn inside_water_m(&self, x: f32, z: f32) -> f32 {
        self.between(&self.inside_water_m, x, z)
    }

    pub fn water_m_at(&self, i: usize) -> f32 {
        self.water_m[i]
    }

    pub fn woods(&self, x: f32, z: f32) -> f32 {
        self.between(&self.woods, x, z)
    }

    pub fn is_water(&self, i: usize) -> bool {
        self.land[i] == 4
    }
}

/// How far each sample is from the nearest marked one (m): two sweeps.
fn distance(marked: &[bool], step: f32) -> Vec<f32> {
    let big = f32::MAX / 4.0;
    let mut d: Vec<f32> = marked.iter().map(|&m| if m { 0.0 } else { big }).collect();
    let (s, diag) = (step, step * std::f32::consts::SQRT_2);
    for z in 0..N {
        for x in 0..N {
            let mut v = d[z * N + x];
            if x > 0 {
                v = v.min(d[z * N + x - 1] + s);
            }
            if z > 0 {
                v = v.min(d[(z - 1) * N + x] + s);
                if x > 0 {
                    v = v.min(d[(z - 1) * N + x - 1] + diag);
                }
                if x + 1 < N {
                    v = v.min(d[(z - 1) * N + x + 1] + diag);
                }
            }
            d[z * N + x] = v;
        }
    }
    for z in (0..N).rev() {
        for x in (0..N).rev() {
            let mut v = d[z * N + x];
            if x + 1 < N {
                v = v.min(d[z * N + x + 1] + s);
            }
            if z + 1 < N {
                v = v.min(d[(z + 1) * N + x] + s);
                if x + 1 < N {
                    v = v.min(d[(z + 1) * N + x + 1] + diag);
                }
                if x > 0 {
                    v = v.min(d[(z + 1) * N + x - 1] + diag);
                }
            }
            d[z * N + x] = v;
        }
    }
    d
}

/// Each sample averaged with its neighbours (3 x 3).
pub fn blur(v: &[f32]) -> Vec<f32> {
    let at = |x: i64, z: i64| {
        v[z.clamp(0, N as i64 - 1) as usize * N + x.clamp(0, N as i64 - 1) as usize]
    };
    (0..N * N)
        .map(|i| {
            let (x, z) = ((i % N) as i64, (i / N) as i64);
            let mut sum = 0.0;
            for dz in -1..=1 {
                for dx in -1..=1 {
                    sum += at(x + dx, z + dz);
                }
            }
            sum / 9.0
        })
        .collect()
}
