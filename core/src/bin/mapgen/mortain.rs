//! "Mortain": a hill above a small town in hedgerow country, held by a
//! battalion (after the 1944 battle for Hill 314). 2048 m square at 0.5 m.
//!
//! Drawn in Blender: `art-source/maps/mortain/mortain_sketch.blend` (made by
//! `art-source/scripts/blender/map_sketch.py`), read out by `read_sketch.py`
//! into `art-source/maps/mortain/sketch/`. The sketch gives:
//!
//! - the **ground**, every 4 m: smoothed and brought to 0.5 m here, river
//!   beds sunk where water is painted, lanes cut, small bumps added;
//! - **what's where** (painted): fields (hedgerow country, small fields
//!   walled by earth banks and bushes), woods, open ground, water;
//! - **towns and farms** (grey): a big patch is a town, its streets lined
//!   with stone houses and a church near its middle; a small one is a farm
//!   (a house and two barns round a yard);
//! - **roads** (brown), traced to lines: sunken lanes between hedgerow banks
//!   in the country, at street level in town;
//! - the **forces** (arrows): the battalion's twelve platoons, dug in where
//!   their arrows stand, facing their way; the enemy attacking.
//!
//! Fighting positions: each section has a 12 m sandbag wall at ground level
//! in front of a trench dug 0.5 m deep, so a crouched soldier has a metre of
//! cover and can fire over it. Headquarters get two-man foxholes.

use std::collections::HashMap;

use ltw_core::components::{Area, Controller, Mission, MissionKind, Side};
use ltw_core::map::{
    ForceDef, GroundDef, Heightfield, MapDef, MapObject, ObjectKind, TerrainDef, yaw_from_heading,
};
use ltw_core::rng::SimRng;

use super::landform::{cubic, layers, noise};
use super::sketch::{self, Land, PlaceKind, Sketch};
use super::{cover, erosion, smooth};

pub const SIZE_M: f32 = 2048.0;
const CELL_M: f32 = 0.5;
const SAMPLES: usize = (SIZE_M / CELL_M) as usize + 1;
const COARSE_M: f32 = 2.0;
const COARSE_N: usize = (SIZE_M / COARSE_M) as usize + 1;
const HALF: f32 = SIZE_M * 0.5;

// ------------------------------------------------------------------ the land

/// The steepest the land stands after weathering, and between neighbouring
/// samples once the bumps are on (rise over run, checked along each axis, so
/// a diagonal slope can be up to 1.4 times steeper). The player climbs 45°.
const STEEPEST: f32 = 0.85;
const STEEPEST_STEP: f32 = 0.7;
/// Small bumps on open ground (amplitude, wavelength) (m).
const BUMPS: [(f32, f32); 3] = [(0.45, 24.0), (0.3, 9.0), (0.12, 3.5)];
/// Painted water: its bed is the lowest ground this near (m), less this.
const RIVER_REACH_M: f32 = 24.0;
const RIVER_BELOW_M: f32 = 0.3;
/// The bank eases from the land to the bed over twice this, centred on the
/// painted edge (m).
const RIVER_EDGE_M: f32 = 4.0;

// ------------------------------------------------------------------ roads

const ROAD_HALF_M: f32 = 3.0;
const ROAD_BANK_M: f32 = 3.0;
/// How deep a lane is sunk between its banks in the country (m).
const LANE_SINK_M: f32 = 1.0;
/// Distances to a road are kept this far out (m); further reads as this.
const ROAD_REACH_M: f32 = 20.0;

// ------------------------------------------------------------------ towns

/// Houses: width along the street, depth, height to the ridge, how far back
/// from the middle of the road, and the chance of a gap between two (m).
const HOUSE_W: (f32, f32) = (8.0, 13.0);
const HOUSE_D: (f32, f32) = (8.0, 11.0);
const HOUSE_H: (f32, f32) = (7.0, 10.0);
const HOUSE_SETBACK_M: f32 = 6.5;
const HOUSE_GAP: f32 = 0.15;
/// A second row this far behind the first, with yards between (m, chance).
const BACK_ROW: (f32, f32) = (16.0, 0.45);

// ------------------------------------------------------------------ hedgerows

/// Fields: corners on a grid this far apart, moved up to this much (m), and
/// the chance each side has a hedgerow.
const FIELD_M: f32 = 110.0;
const FIELD_JITTER_M: f32 = 30.0;
const HEDGE_CHANCE: f32 = 0.8;
/// Each hedgerow is cut into pieces this long (so it follows the ground), with
/// a gate in some fields' sides (m).
const HEDGE_PIECE_M: f32 = 10.0;
const GATE_CHANCE: f32 = 0.5;
const GATE_M: f32 = 4.0;
/// The bank: height and thickness (m). Lanes are lined with hedgerows this
/// far out from their middle.
const BANK_H_M: f32 = 1.3;
const BANK_T_M: f32 = 2.0;
const LANE_HEDGE_M: f32 = 5.5;
/// No field banks this near water, or a platoon's position: its field of
/// fire (m).
const HEDGE_WATER_M: f32 = 30.0;
const HEDGE_POST_M: f32 = 80.0;

// ------------------------------------------------------------------ the defence

/// Each platoon's three section trenches: across its front, this far apart;
/// each wall this long (m), with the trench this deep behind it.
const SECTION_SPACING_M: f32 = 34.0;
const WALL_M: f32 = 12.0;
const TRENCH_DEPTH_M: f32 = 0.5;
/// Two-man foxholes for each platoon's headquarters, this far behind (m).
const FOXHOLE_BACK_M: f32 = 28.0;
const FOXHOLE_DEPTH_M: f32 = 0.9;
/// No rocks this near a platoon's centre: its field of fire (m).
const POST_CLEAR_M: f32 = 60.0;

/// The battalion, by the names on the sketch's arrows: callsign and what its
/// ground is called. The first is the player's platoon. Arrows with other
/// names get the next free callsign.
const ROSTER: [(&str, &str, &str); 12] = [
    // A Company: the east face, where the main attack comes.
    ("1 Platoon", "11", "the east face of Hill 314"),
    ("2 Platoon", "12", "the north-east shoulder"),
    ("3 Platoon", "13", "the south-east shoulder"),
    // B Company: the north.
    ("4 Platoon", "21", "the north face"),
    ("5 Platoon", "22", "the north-west spur"),
    ("6 Platoon", "23", "the west shoulder"),
    // C Company: the south and the rocks above the town.
    ("7 Platoon", "31", "the south face"),
    ("8 Platoon", "32", "the south-west rocks"),
    ("9 Platoon", "33", "the crags above the town"),
    // D Company: the town.
    ("10 Platoon", "41", "the north end of the town"),
    ("11 Platoon", "42", "the south end of the town"),
    ("12 Platoon", "43", "the middle of the town"),
];

/// The enemy, by arrow name: callsign and which platoon they attack. Other
/// red arrows attack the platoon they point most nearly at.
const ENEMY: [(&str, &str, &str); 6] = [
    ("Enemy Platoon 1", "E1", "1 Platoon"),
    ("Enemy Platoon 2", "E2", "2 Platoon"),
    ("Enemy Platoon 3", "E3", "4 Platoon"),
    ("Enemy Platoon 4", "E4", "7 Platoon"),
    ("Enemy Platoon 5", "E5", "10 Platoon"),
    ("Enemy Platoon 6", "E6", "11 Platoon"),
];
/// Each platoon's ground: the area it holds (or the enemy must clear) (m).
const POST_RADIUS_M: f32 = 45.0;

/// A platoon of the battalion, where its arrow stands.
struct Post {
    name: String,
    callsign: String,
    ground: String,
    at: [f32; 2],
    facing: f32,
}

// ------------------------------------------------------------------ nature

/// Trees: one tried every this many metres (twice in thick woods), never
/// closer than this to another (m).
const TREE_SPACING_M: f32 = 8.0;
const TRUNK_GAP_M: f32 = 3.0;
const TREE_HEIGHT: (f32, f32) = (9.0, 20.0);
const TRUNK_DIAMETER: (f32, f32) = (0.45, 0.9);
const CANOPY_SHARE: (f32, f32) = (0.17, 0.27);
/// Hedgerow trees: one in this many metres of bank, on average.
const HEDGE_TREE_EVERY_M: f32 = 24.0;

pub fn build() -> (MapDef, Vec<u8>, Vec<u8>) {
    let sketch = Sketch::load("mortain", SIZE_M);
    let roads = sketch.roads.clone();
    let road_map = RoadMap::new(&roads);
    let posts = posts(&sketch);

    // ---- the land: the sketch's ground, smoothed, at 2 m; river beds and
    // lanes cut; then at full detail with small bumps.
    let mut coarse = upscale(&sketch::blur(&sketch.heights), sketch::N, 2);
    sink_water(&mut coarse, &sketch);
    carve_roads(&mut coarse, &roads, &sketch);
    erosion::settle(&mut coarse, COARSE_N, COARSE_M, STEEPEST);
    let mut heights = upscale(&coarse, COARSE_N, (COARSE_M / CELL_M) as usize);
    for iz in 0..SAMPLES {
        for ix in 0..SAMPLES {
            let (x, z) = (ix as f32 * CELL_M - HALF, iz as f32 * CELL_M - HALF);
            let calm = if sketch.in_town(x, z) { 0.3 } else { 1.0 };
            let road = smooth(((road_map.at(x, z) - ROAD_HALF_M) / 3.0).clamp(0.0, 1.0));
            heights[iz * SAMPLES + ix] += layers(&BUMPS, x, z, 70) * calm * (0.2 + 0.8 * road);
        }
    }
    let field = Heightfield::new(SAMPLES, CELL_M, heights.clone());

    // ---- what's built: houses, churches, farms, the defence
    let mut objects = Vec::new();
    objects.extend(towns(&sketch, &roads, &road_map, &posts));
    objects.extend(farms(&sketch, &roads, &road_map));
    let walls = defence(&posts, &field);
    objects.extend(walls.iter().cloned());
    objects.extend(ammo_boxes(&posts));

    // Level the ground under buildings and boxes, dig the trenches and
    // foxholes, then stand everything on the new ground.
    for o in &objects {
        if matches!(o.kind, ObjectKind::Building | ObjectKind::AmmoBox) {
            let target = lowest_under(&field, o);
            let (hl, ht) = (o.length_m * 0.5, o.thickness_m * 0.5);
            flatten(&mut heights, o.position, o.yaw(), hl, ht, target, 2.0);
        }
    }
    erosion::settle_passes(&mut heights, SAMPLES, CELL_M, STEEPEST_STEP, 400);
    // Trenches and foxholes last: their sides are meant to be steep.
    let dug_from = Heightfield::new(SAMPLES, CELL_M, heights.clone());
    for o in objects.iter().filter(|o| o.kind == ObjectKind::Barricade) {
        dig_trench(&mut heights, &dug_from, o);
    }
    for p in &posts {
        dig_foxholes(&mut heights, p.at, p.facing);
    }
    let field = Heightfield::new(SAMPLES, CELL_M, heights);
    for o in &mut objects {
        o.position[1] = match o.kind {
            // Walls stand on the trench floor; their top is a metre above it.
            ObjectKind::Barricade => field.height_at(o.position[0], o.position[2]),
            _ => lowest_under(&field, o),
        };
    }
    let hedges = hedgerows(&field, &sketch, &roads, &road_map, &objects, &posts);
    objects.extend(hedges);

    // ---- trees, rocks, deadwood
    let trees = trees(&field, &objects, &sketch, &road_map);
    objects.extend(trees);
    objects.extend(boulders(&field, &objects, &sketch, &road_map, &posts));
    objects.extend(deadwood(&field, &objects));

    let (cover_cells, ground_cover) = cover::ground_cover(
        &field,
        &objects,
        SIZE_M,
        &|x, z| sketch.water_m(x, z),
        &|x, z| 1.0 - smooth(((road_map.at(x, z) - ROAD_HALF_M) / 2.0).clamp(0.0, 1.0)),
    );

    let forces = forces(&posts, &sketch, &field);
    let map = MapDef {
        id: "mortain".into(),
        name: "Mortain".into(),
        size_m: SIZE_M,
        terrain: Some(TerrainDef {
            samples: SAMPLES,
            cell_m: CELL_M,
            heights_file: "heights.bin".into(),
        }),
        ground: Some(GroundDef {
            cells: cover_cells,
            file: "ground.bin".into(),
        }),
        objects,
        forces,
        heights: None,
        cover: None,
        index: None,
    };
    (map, field.to_bytes(), ground_cover)
}

// ------------------------------------------------------------------ land

/// A square grid `n` samples a side, `ratio` times finer (smooth curves
/// between its points).
fn upscale(src: &[f32], n: usize, ratio: usize) -> Vec<f32> {
    let last = n as i64 - 1;
    let out_n = (n - 1) * ratio + 1;
    let at = |x: i64, z: i64| src[z.clamp(0, last) as usize * n + x.clamp(0, last) as usize];
    let mut out = Vec::with_capacity(out_n * out_n);
    for iz in 0..out_n {
        let (cz, tz) = ((iz / ratio) as i64, (iz % ratio) as f32 / ratio as f32);
        for ix in 0..out_n {
            let (cx, tx) = ((ix / ratio) as i64, (ix % ratio) as f32 / ratio as f32);
            let row = |z: i64| cubic([at(cx - 1, z), at(cx, z), at(cx + 1, z), at(cx + 2, z)], tx);
            out.push(cubic([row(cz - 1), row(cz), row(cz + 1), row(cz + 2)], tz));
        }
    }
    out
}

/// Where water is painted, the ground is sunk to a bed (the lowest painted
/// water near), easing down from its edge to full depth a few metres in.
fn sink_water(coarse: &mut [f32], sketch: &Sketch) {
    let n = sketch::N;
    let reach = (RIVER_REACH_M / sketch.step()).round() as i64;
    let mut bed = vec![f32::MAX; n * n];
    for z in 0..n as i64 {
        for x in 0..n as i64 {
            let i = z as usize * n + x as usize;
            if sketch.water_m_at(i) > sketch.step() * 2.0 {
                continue;
            }
            let mut low = f32::MAX;
            for dz in -reach..=reach {
                for dx in -reach..=reach {
                    let (xx, zz) = (x + dx, z + dz);
                    if xx < 0 || zz < 0 || xx >= n as i64 || zz >= n as i64 {
                        continue;
                    }
                    let j = zz as usize * n + xx as usize;
                    if sketch.is_water(j) {
                        low = low.min(sketch.heights[j]);
                    }
                }
            }
            bed[i] = low - RIVER_BELOW_M;
        }
    }
    for (i, h) in coarse.iter_mut().enumerate() {
        let (x, z) = (
            (i % COARSE_N) as f32 * COARSE_M - HALF,
            (i / COARSE_N) as f32 * COARSE_M - HALF,
        );
        // How far in from the water's edge (less how far out of it).
        let inside = sketch.inside_water_m(x, z) - sketch.water_m(x, z);
        let w = smooth(((inside + RIVER_EDGE_M) / (2.0 * RIVER_EDGE_M)).clamp(0.0, 1.0));
        if w <= 0.0 {
            continue;
        }
        let ix = ((x + HALF) / sketch.step()).round() as usize;
        let iz = ((z + HALF) / sketch.step()).round() as usize;
        let b = bed[iz.min(n - 1) * n + ix.min(n - 1)];
        if b < f32::MAX && b < *h {
            *h += (b - *h) * w;
        }
    }
}

/// Roads: graded smooth along their length, at the level of the ground
/// either side; sunk between banks in the country, at street level in town.
fn carve_roads(heights: &mut [f32], roads: &[Vec<[f32; 2]>], sketch: &Sketch) {
    let at = |heights: &[f32], x: f32, z: f32| {
        let i = |v: f32| (((v + HALF) / COARSE_M).round() as usize).min(COARSE_N - 1);
        heights[i(z) * COARSE_N + i(x)]
    };
    let mut best = vec![(f32::MAX, 0.0_f32); COARSE_N * COARSE_N];
    for road in roads {
        // Points every 4 m, and the road's level at each: the ground,
        // smoothed along the road.
        let mut pts = Vec::new();
        for w in road.windows(2) {
            let len = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
            let n = (len / 4.0).ceil().max(1.0) as usize;
            for k in 0..n {
                let t = k as f32 / n as f32;
                pts.push([
                    w[0][0] + (w[1][0] - w[0][0]) * t,
                    w[0][1] + (w[1][1] - w[0][1]) * t,
                ]);
            }
        }
        // The ground either side of the road, not in it: a lane already in the
        // sketch's ground isn't dug twice.
        let beside = ROAD_HALF_M + ROAD_BANK_M + 2.0;
        let mut level: Vec<f32> = pts
            .iter()
            .enumerate()
            .map(|(k, p)| {
                let q = pts[(k + 1).min(pts.len() - 1)];
                let o = pts[k.saturating_sub(1)];
                let (dx, dz) = (q[0] - o[0], q[1] - o[1]);
                let l = dx.hypot(dz).max(1e-3);
                let side = [-dz / l * beside, dx / l * beside];
                0.5 * (at(heights, p[0] + side[0], p[1] + side[1])
                    + at(heights, p[0] - side[0], p[1] - side[1]))
            })
            .collect();
        for _ in 0..3 {
            let prev = level.clone();
            for (k, l) in level.iter_mut().enumerate() {
                // Evenly either side, so a road's ends keep their own level.
                let r = 8.min(k).min(prev.len() - 1 - k);
                let (lo, hi) = (k - r, k + r);
                *l = prev[lo..=hi].iter().sum::<f32>() / (hi - lo + 1) as f32;
            }
        }
        for (p, l) in pts.iter().zip(&level) {
            // Through water: a ford, left at the river's bed.
            if sketch.water_m(p[0], p[1]) < ROAD_HALF_M + ROAD_BANK_M {
                continue;
            }
            let town = sketch.in_town(p[0], p[1]);
            let surface = l - if town { 0.0 } else { LANE_SINK_M };
            let reach = ROAD_HALF_M + ROAD_BANK_M + 2.0;
            let r = (reach / COARSE_M).ceil() as i64;
            let (cx, cz) = (
                ((p[0] + HALF) / COARSE_M) as i64,
                ((p[1] + HALF) / COARSE_M) as i64,
            );
            for iz in (cz - r).max(0)..=(cz + r).min(COARSE_N as i64 - 1) {
                for ix in (cx - r).max(0)..=(cx + r).min(COARSE_N as i64 - 1) {
                    let (x, z) = (ix as f32 * COARSE_M - HALF, iz as f32 * COARSE_M - HALF);
                    let d = (x - p[0]).hypot(z - p[1]);
                    let b = &mut best[iz as usize * COARSE_N + ix as usize];
                    if d < b.0 {
                        *b = (d, surface);
                    }
                }
            }
        }
    }
    for (h, (d, surface)) in heights.iter_mut().zip(best) {
        if d < f32::MAX {
            let w = 1.0 - smooth(((d - ROAD_HALF_M) / ROAD_BANK_M).clamp(0.0, 1.0));
            *h += (surface - *h) * w;
        }
    }
}

/// How far each spot is from the nearest road (m, up to `ROAD_REACH_M`), on
/// a 2 m grid worked out once.
struct RoadMap {
    d: Vec<f32>,
}

impl RoadMap {
    fn new(roads: &[Vec<[f32; 2]>]) -> RoadMap {
        let mut d = vec![ROAD_REACH_M; COARSE_N * COARSE_N];
        let r = (ROAD_REACH_M / COARSE_M).ceil() as i64 + 1;
        let last = COARSE_N as i64 - 1;
        for road in roads {
            for w in road.windows(2) {
                let (a, b) = (w[0], w[1]);
                let ab = [b[0] - a[0], b[1] - a[1]];
                let len2 = (ab[0] * ab[0] + ab[1] * ab[1]).max(1e-6);
                let cell = |v: f32| ((v + HALF) / COARSE_M) as i64;
                let (x0, x1) = (cell(a[0].min(b[0])) - r, cell(a[0].max(b[0])) + r);
                let (z0, z1) = (cell(a[1].min(b[1])) - r, cell(a[1].max(b[1])) + r);
                for iz in z0.max(0)..=z1.min(last) {
                    for ix in x0.max(0)..=x1.min(last) {
                        let p = [ix as f32 * COARSE_M - HALF, iz as f32 * COARSE_M - HALF];
                        let t = (((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1]) / len2)
                            .clamp(0.0, 1.0);
                        let dist = (p[0] - a[0] - ab[0] * t).hypot(p[1] - a[1] - ab[1] * t);
                        let v = &mut d[iz as usize * COARSE_N + ix as usize];
                        *v = v.min(dist);
                    }
                }
            }
        }
        RoadMap { d }
    }

    fn at(&self, x: f32, z: f32) -> f32 {
        let f = |v: f32| ((v + HALF) / COARSE_M).clamp(0.0, (COARSE_N - 1) as f32 - 1e-3);
        let (fx, fz) = (f(x), f(z));
        let (ix, iz) = (fx as usize, fz as usize);
        let (tx, tz) = (fx - ix as f32, fz - iz as f32);
        let g = |a: usize, b: usize| self.d[b * COARSE_N + a];
        let top = g(ix, iz) + (g(ix + 1, iz) - g(ix, iz)) * tx;
        let low = g(ix, iz + 1) + (g(ix + 1, iz + 1) - g(ix, iz + 1)) * tx;
        top + (low - top) * tz
    }
}

/// Set the ground to `target` over a turned rectangle (half sizes `hl`
/// across, `ht` front to back), blending back over `blend` metres.
#[allow(clippy::too_many_arguments)]
fn flatten(heights: &mut [f32], at: [f32; 3], yaw: f32, hl: f32, ht: f32, target: f32, blend: f32) {
    let (front, right) = ([-yaw.sin(), -yaw.cos()], [yaw.cos(), -yaw.sin()]);
    let reach = ((hl.max(ht) + blend) / CELL_M).ceil() as i64 + 1;
    let (ix0, iz0) = (
        ((at[0] + HALF) / CELL_M) as i64,
        ((at[2] + HALF) / CELL_M) as i64,
    );
    let last = SAMPLES as i64 - 1;
    for iz in (iz0 - reach).max(0)..=(iz0 + reach).min(last) {
        for ix in (ix0 - reach).max(0)..=(ix0 + reach).min(last) {
            let x = ix as f32 * CELL_M - HALF - at[0];
            let z = iz as f32 * CELL_M - HALF - at[2];
            let across = (x * right[0] + z * right[1]).abs() - hl;
            let along = (x * front[0] + z * front[1]).abs() - ht;
            let out = across.max(0.0).hypot(along.max(0.0));
            let w = 1.0 - smooth((out / blend).clamp(0.0, 1.0));
            let h = &mut heights[iz as usize * SAMPLES + ix as usize];
            *h += (target - *h) * w;
        }
    }
}

/// Lower the ground by `depth` over a turned rectangle, following its lie,
/// easing back over `blend` metres.
#[allow(clippy::too_many_arguments)]
fn dig(heights: &mut [f32], at: [f32; 3], yaw: f32, hl: f32, ht: f32, depth: f32, blend: f32) {
    let (front, right) = ([-yaw.sin(), -yaw.cos()], [yaw.cos(), -yaw.sin()]);
    let reach = ((hl.max(ht) + blend) / CELL_M).ceil() as i64 + 1;
    let (ix0, iz0) = (
        ((at[0] + HALF) / CELL_M) as i64,
        ((at[2] + HALF) / CELL_M) as i64,
    );
    let last = SAMPLES as i64 - 1;
    for iz in (iz0 - reach).max(0)..=(iz0 + reach).min(last) {
        for ix in (ix0 - reach).max(0)..=(ix0 + reach).min(last) {
            let x = ix as f32 * CELL_M - HALF - at[0];
            let z = iz as f32 * CELL_M - HALF - at[2];
            let across = (x * right[0] + z * right[1]).abs() - hl;
            let along = (x * front[0] + z * front[1]).abs() - ht;
            let out = across.max(0.0).hypot(along.max(0.0));
            heights[iz as usize * SAMPLES + ix as usize] -=
                depth * (1.0 - smooth((out / blend).clamp(0.0, 1.0)));
        }
    }
}

/// The lowest ground under an object's corners and middle.
fn lowest_under(field: &Heightfield, o: &MapObject) -> f32 {
    let yaw = o.yaw();
    let (front, right) = ([-yaw.sin(), -yaw.cos()], [yaw.cos(), -yaw.sin()]);
    let (hl, ht) = (o.length_m * 0.5, o.thickness_m * 0.5);
    [
        (0.0, 0.0),
        (-1.0, -1.0),
        (-1.0, 1.0),
        (1.0, -1.0),
        (1.0, 1.0),
    ]
    .iter()
    .map(|(a, b)| {
        let x = o.position[0] + right[0] * hl * a + front[0] * ht * b;
        let z = o.position[2] + right[1] * hl * a + front[1] * ht * b;
        field.height_at(x, z)
    })
    .fold(f32::MAX, f32::min)
}

/// A section trench: the ground under the wall and a strip behind it is dug
/// out to a level floor `TRENCH_DEPTH_M` below where the soldiers kneel.
fn dig_trench(heights: &mut [f32], field: &Heightfield, wall: &MapObject) {
    let yaw = wall.yaw();
    let back = [yaw.sin(), yaw.cos()];
    let width = 1.3;
    let centre = [
        wall.position[0] + back[0] * (width * 0.5 - wall.thickness_m * 0.5),
        0.0,
        wall.position[2] + back[1] * (width * 0.5 - wall.thickness_m * 0.5),
    ];
    let (a, b) = wall.firing_line(0.5);
    let kneel = field.height_at((a[0] + b[0]) * 0.5, (a[2] + b[2]) * 0.5);
    let (hl, ht) = (wall.length_m * 0.5 + 0.6, (wall.thickness_m + width) * 0.5);
    flatten(heights, centre, yaw, hl, ht, kneel - TRENCH_DEPTH_M, 0.45);
}

/// Two-man foxholes for a platoon's headquarters, behind its trenches.
fn dig_foxholes(heights: &mut [f32], post: [f32; 2], facing: f32) {
    let yaw = yaw_from_heading(facing);
    let (front, right) = ([-yaw.sin(), -yaw.cos()], [yaw.cos(), -yaw.sin()]);
    for across in [-9.0, 0.0, 9.0] {
        let x = post[0] - front[0] * FOXHOLE_BACK_M + right[0] * across;
        let z = post[1] - front[1] * FOXHOLE_BACK_M + right[1] * across;
        dig(heights, [x, 0.0, z], yaw, 0.9, 0.55, FOXHOLE_DEPTH_M, 0.6);
    }
}

// ------------------------------------------------------------------ towns

/// Points along a line every `step` metres, with the way it runs there.
fn along(line: &[[f32; 2]], step: f32) -> Vec<([f32; 2], [f32; 2])> {
    let mut out = Vec::new();
    let mut carry = 0.0;
    for w in line.windows(2) {
        let (dx, dz) = (w[1][0] - w[0][0], w[1][1] - w[0][1]);
        let len = dx.hypot(dz);
        if len < 1e-3 {
            continue;
        }
        let dir = [dx / len, dz / len];
        let mut s = carry;
        while s < len {
            out.push(([w[0][0] + dir[0] * s, w[0][1] + dir[1] * s], dir));
            s += step;
        }
        carry = s - len;
    }
    out
}

/// A building's front faces `toward` (a direction x, z) as a compass heading.
fn heading_of(toward: [f32; 2]) -> f32 {
    toward[0].atan2(-toward[1]).to_degrees().rem_euclid(360.0)
}

fn building(at: [f32; 2], facing_deg: f32, w: f32, d: f32, h: f32, variant: u8) -> MapObject {
    MapObject {
        kind: ObjectKind::Building,
        position: [at[0], 0.0, at[1]],
        facing_deg,
        length_m: w,
        height_m: h,
        thickness_m: d,
        variant,
        canopy_m: 0.0,
    }
}

/// Houses along every street in a town, both sides, with a second row
/// behind where there's room; a church near each town's middle.
fn towns(
    sketch: &Sketch,
    roads: &[Vec<[f32; 2]>],
    road_map: &RoadMap,
    posts: &[Post],
) -> Vec<MapObject> {
    let mut rng = SimRng::new(1944);
    let mut out: Vec<MapObject> = Vec::new();
    let mut taken: Vec<([f32; 2], f32)> = Vec::new();
    // Keep the defenders' ground open.
    for p in posts {
        taken.push((p.at, 24.0));
    }
    // A church in each town: beside the street nearest its middle, on
    // whichever side has room, facing the street.
    for place in sketch.places.iter().filter(|p| p.kind == PlaceKind::Town) {
        let mut spots: Vec<([f32; 2], [f32; 2])> = roads
            .iter()
            .flat_map(|r| along(r, 2.0))
            .filter(|(p, _)| sketch.in_town(p[0], p[1]))
            .collect();
        let d = |p: [f32; 2]| (p[0] - place.centre[0]).hypot(p[1] - place.centre[1]);
        spots.sort_by(|a, b| d(a.0).total_cmp(&d(b.0)));
        'church: for (c, dir) in spots.into_iter().take(80) {
            for side in [1.0_f32, -1.0] {
                let out_dir = [-dir[1] * side, dir[0] * side];
                let back = [-out_dir[0], -out_dir[1]];
                let nave_at = [c[0] + out_dir[0] * 20.0, c[1] + out_dir[1] * 20.0];
                let tower_at = [nave_at[0] + back[0] * 15.0, nave_at[1] + back[1] * 15.0];
                let clear = |p: [f32; 2], r: f32| {
                    sketch.in_town(p[0], p[1])
                        && road_map.at(p[0], p[1]) > r
                        && !taken
                            .iter()
                            .any(|(t, tr)| (t[0] - p[0]).hypot(t[1] - p[1]) < r + tr)
                };
                let corners = [-1.0_f32, 1.0].map(|s| {
                    [
                        nave_at[0] + dir[0] * 7.0 * s + out_dir[0] * 13.0,
                        nave_at[1] + dir[1] * 7.0 * s + out_dir[1] * 13.0,
                    ]
                });
                if !clear(nave_at, 14.0)
                    || !clear(tower_at, 4.5)
                    || !corners.iter().all(|p| clear(*p, 4.0))
                {
                    continue;
                }
                out.push(building(nave_at, heading_of(back), 12.0, 26.0, 13.0, 8));
                out.push(building(tower_at, heading_of(back), 7.0, 7.0, 28.0, 9));
                taken.push((nave_at, 18.0));
                taken.push((tower_at, 6.0));
                break 'church;
            }
        }
    }

    for street in roads {
        for side in [-1.0_f32, 1.0] {
            for &(row_back, gap_chance) in &[(0.0, HOUSE_GAP), BACK_ROW] {
                let mut gone = 0.0;
                let mut next = 0.0;
                for (p, dir) in along(street, 1.0) {
                    gone += 1.0;
                    if gone < next {
                        continue;
                    }
                    let w = rng.range(HOUSE_W);
                    let d = rng.range(HOUSE_D);
                    let h = rng.range(HOUSE_H);
                    let gap = rng.unit() < gap_chance;
                    let tone = rng.below(4) as u8;
                    let out_dir = [-dir[1] * side, dir[0] * side];
                    let back = HOUSE_SETBACK_M + row_back + d * 0.5;
                    let at = [
                        p[0] + dir[0] * w * 0.5 + out_dir[0] * back,
                        p[1] + dir[1] * w * 0.5 + out_dir[1] * back,
                    ];
                    // Its front corners and back in the town, off the streets.
                    let inside = [
                        [
                            p[0] + out_dir[0] * (back - d * 0.5),
                            p[1] + out_dir[1] * (back - d * 0.5),
                        ],
                        [at[0] + out_dir[0] * d * 0.5, at[1] + out_dir[1] * d * 0.5],
                        at,
                    ];
                    if !inside.iter().all(|q| sketch.in_town(q[0], q[1])) {
                        continue;
                    }
                    next = gone + w + if gap { 3.0 + rng.unit() * 6.0 } else { 0.4 };
                    if gap {
                        continue;
                    }
                    let r = w.max(d) * 0.55;
                    if taken
                        .iter()
                        .any(|(t, tr)| (t[0] - at[0]).hypot(t[1] - at[1]) < r + tr)
                    {
                        continue;
                    }
                    if road_map.at(at[0], at[1]) < ROAD_HALF_M + d * 0.45 {
                        continue;
                    }
                    taken.push((at, r));
                    out.push(building(
                        at,
                        heading_of([-out_dir[0], -out_dir[1]]),
                        w,
                        d,
                        h,
                        tone,
                    ));
                }
            }
        }
    }
    out
}

/// Farms: a house and two barns round a yard, the house facing the nearest
/// road.
fn farms(sketch: &Sketch, roads: &[Vec<[f32; 2]>], road_map: &RoadMap) -> Vec<MapObject> {
    let mut rng = SimRng::new(1945);
    let mut out = Vec::new();
    for place in sketch.places.iter().filter(|p| p.kind == PlaceKind::Farm) {
        let c = place.centre;
        // The way to the nearest road (or north, with none near).
        let near = roads
            .iter()
            .flat_map(|r| along(r, 2.0))
            .map(|(p, _)| p)
            .min_by(|a, b| {
                (a[0] - c[0])
                    .hypot(a[1] - c[1])
                    .total_cmp(&(b[0] - c[0]).hypot(b[1] - c[1]))
            });
        let to_road = match near {
            Some(p) if (p[0] - c[0]).hypot(p[1] - c[1]) > 1.0 => {
                let l = (p[0] - c[0]).hypot(p[1] - c[1]);
                [(p[0] - c[0]) / l, (p[1] - c[1]) / l]
            }
            _ => [0.0, -1.0],
        };
        let along_dir = [-to_road[1], to_road[0]];
        // The yard, moved back off the road if the patch sits on it.
        let mut yard = c;
        for _ in 0..30 {
            if road_map.at(yard[0], yard[1]) >= 18.0 {
                break;
            }
            yard = [yard[0] - to_road[0], yard[1] - to_road[1]];
        }
        out.push(building(
            [yard[0] + to_road[0] * 12.0, yard[1] + to_road[1] * 12.0],
            heading_of(to_road),
            13.0,
            8.0,
            8.5,
            rng.below(4) as u8,
        ));
        for s in [-1.0, 1.0] {
            let at = [
                yard[0] + along_dir[0] * 13.0 * s,
                yard[1] + along_dir[1] * 13.0 * s,
            ];
            out.push(building(
                at,
                heading_of([-along_dir[0] * s, -along_dir[1] * s]),
                16.0,
                9.0,
                7.5,
                rng.below(4) as u8,
            ));
        }
    }
    out
}

// ------------------------------------------------------------------ the defence

/// The battalion: its arrows on the sketch.
fn posts(sketch: &Sketch) -> Vec<Post> {
    let mut next_callsign = 51;
    let mut out: Vec<Post> = sketch
        .forces
        .iter()
        .filter(|f| f.side.eq_ignore_ascii_case("blue"))
        .map(|f| {
            let (callsign, ground) = match ROSTER.iter().find(|r| r.0 == f.name) {
                Some(r) => (r.1.to_string(), r.2.to_string()),
                None => {
                    next_callsign += 1;
                    (
                        (next_callsign - 1).to_string(),
                        format!("{}'s ground", f.name),
                    )
                }
            };
            Post {
                name: f.name.clone(),
                callsign,
                ground,
                at: [f.x, f.z],
                facing: f.facing.rem_euclid(360.0),
            }
        })
        .collect();
    // The player's platoon first.
    if let Some(i) = out.iter().position(|p| p.name == ROSTER[0].0) {
        out.swap(0, i);
    }
    out
}

/// Each platoon's three section walls, across its front.
fn defence(posts: &[Post], field: &Heightfield) -> Vec<MapObject> {
    let mut rng = SimRng::new(120);
    let mut out = Vec::new();
    for Post {
        at: centre, facing, ..
    } in posts
    {
        let yaw = yaw_from_heading(*facing);
        let (front, right) = ([-yaw.sin(), -yaw.cos()], [yaw.cos(), -yaw.sin()]);
        for k in [-1.0, 0.0, 1.0] {
            let forward = if k == 0.0 { 6.0 } else { 0.0 } + rng.unit() * 3.0;
            let x = centre[0] + right[0] * k * SECTION_SPACING_M + front[0] * forward;
            let z = centre[1] + right[1] * k * SECTION_SPACING_M + front[1] * forward;
            // Each wall turned a little to suit its ground.
            out.push(MapObject {
                kind: ObjectKind::Barricade,
                position: [x, field.height_at(x, z), z],
                facing_deg: (facing + k * 12.0 + (rng.unit() - 0.5) * 10.0).rem_euclid(360.0),
                length_m: WALL_M,
                height_m: 1.0,
                thickness_m: 0.7,
                ..Default::default()
            });
        }
    }
    out
}

/// Ammo: one behind each company's first platoon (callsigns ending in 1).
fn ammo_boxes(posts: &[Post]) -> Vec<MapObject> {
    posts
        .iter()
        .filter(|p| p.callsign.ends_with('1'))
        .map(|p| {
            let yaw = yaw_from_heading(p.facing);
            let back = FOXHOLE_BACK_M + 10.0;
            MapObject {
                kind: ObjectKind::AmmoBox,
                position: [p.at[0] + yaw.sin() * back, 0.0, p.at[1] + yaw.cos() * back],
                facing_deg: p.facing,
                length_m: 0.9,
                height_m: 0.5,
                thickness_m: 0.55,
                ..Default::default()
            }
        })
        .collect()
}

/// The battalion and the enemy.
fn forces(posts: &[Post], sketch: &Sketch, field: &Heightfield) -> Vec<ForceDef> {
    let on_ground = |p: [f32; 2]| [p[0], field.height_at(p[0], p[1]), p[1]];
    let area = |p: &Post| Area {
        name: p.ground.clone(),
        centre: on_ground(p.at),
        radius: POST_RADIUS_M,
    };
    let mut out: Vec<ForceDef> = posts
        .iter()
        .enumerate()
        .map(|(i, p)| ForceDef {
            side: Side::Blue,
            controller: if i == 0 {
                Controller::Player
            } else {
                Controller::Ai
            },
            led_by_player: i == 0,
            name: p.name.clone(),
            callsign: p.callsign.clone(),
            position: on_ground(p.at),
            facing_deg: p.facing,
            task: None,
            mission: Some(Mission::new(
                &format!("Hold {}", p.ground),
                MissionKind::DefendArea {
                    area: area(p),
                    facing: yaw_from_heading(p.facing),
                },
            )),
        })
        .collect();
    if posts.is_empty() {
        return out;
    }
    let reds = sketch
        .forces
        .iter()
        .filter(|f| f.side.eq_ignore_ascii_case("red"));
    for (k, f) in reds.enumerate() {
        let start = [f.x, f.z];
        let named = ENEMY.iter().find(|e| e.0 == f.name);
        let target = named
            .and_then(|e| posts.iter().find(|p| p.name == e.2))
            .unwrap_or_else(|| {
                // The platoon the arrow points most nearly at.
                let b = f.facing.to_radians();
                let dir = [b.sin(), -b.cos()];
                posts
                    .iter()
                    .min_by(|a, b| {
                        let off = |p: &Post| {
                            let v = [p.at[0] - start[0], p.at[1] - start[1]];
                            let l = v[0].hypot(v[1]).max(1.0);
                            (1.0 - (v[0] * dir[0] + v[1] * dir[1]) / l) * 1000.0 + l * 0.1
                        };
                        off(a).total_cmp(&off(b))
                    })
                    .expect("a platoon")
            });
        let callsign = named.map_or(format!("E{}", k + 1), |e| e.1.to_string());
        out.push(ForceDef {
            side: Side::Red,
            controller: Controller::Ai,
            led_by_player: false,
            name: f.name.clone(),
            callsign,
            position: on_ground(start),
            facing_deg: heading_of([target.at[0] - start[0], target.at[1] - start[1]]),
            task: None,
            mission: Some(Mission::new(
                &format!("Take {}", target.ground),
                MissionKind::AttackArea { area: area(target) },
            )),
        });
    }
    out
}

// ------------------------------------------------------------------ hedgerows

/// Is a spot hedgerow country? (Fields, or the edge of a road painted wide,
/// out of the towns and farms, off the riverside, not on a platoon's ground.)
fn farmland(field: &Heightfield, sketch: &Sketch, posts: &[Post], x: f32, z: f32) -> bool {
    x.abs() < HALF - 10.0
        && z.abs() < HALF - 10.0
        && matches!(sketch.land(x, z), Land::Fields | Land::Road)
        && !posts
            .iter()
            .any(|p| (p.at[0] - x).hypot(p.at[1] - z) < HEDGE_POST_M)
        && sketch.place(x, z).is_none()
        && sketch.water_m(x, z) > HEDGE_WATER_M
        && cover::slope(field, x, z) < 0.25
}

/// Field banks on a jittered grid, and banks along the lanes; each cut into
/// short pieces that follow the ground.
fn hedgerows(
    field: &Heightfield,
    sketch: &Sketch,
    roads: &[Vec<[f32; 2]>],
    road_map: &RoadMap,
    built: &[MapObject],
    posts: &[Post],
) -> Vec<MapObject> {
    let mut rng = SimRng::new(31);
    let n = (SIZE_M / FIELD_M) as i32 + 2;
    let corner: Vec<[f32; 2]> = (0..n * n)
        .map(|i| {
            let (cx, cz) = (i % n, i / n);
            [
                -HALF + cx as f32 * FIELD_M + (rng.unit() - 0.5) * 2.0 * FIELD_JITTER_M,
                -HALF + cz as f32 * FIELD_M + (rng.unit() - 0.5) * 2.0 * FIELD_JITTER_M,
            ]
        })
        .collect();
    let mut lines: Vec<([f32; 2], [f32; 2])> = Vec::new();
    for cz in 0..n {
        for cx in 0..n {
            let a = corner[(cz * n + cx) as usize];
            for (dx, dz) in [(1, 0), (0, 1)] {
                let keep = rng.unit();
                let gate = rng.unit();
                if cx + dx >= n || cz + dz >= n || keep >= HEDGE_CHANCE {
                    continue;
                }
                let b = corner[((cz + dz) * n + cx + dx) as usize];
                if gate < GATE_CHANCE {
                    // A gate somewhere along it.
                    let len = (b[0] - a[0]).hypot(b[1] - a[1]);
                    let t = 0.2 + 0.6 * rng.unit();
                    let g = GATE_M * 0.5 / len;
                    let lerp = |t: f32| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                    lines.push((a, lerp(t - g)));
                    lines.push((lerp(t + g), b));
                } else {
                    lines.push((a, b));
                }
            }
        }
    }
    // Lanes: a bank either side in the country.
    for road in roads {
        for (p, dir) in along(road, HEDGE_PIECE_M) {
            for side in [-1.0, 1.0] {
                let o = [-dir[1] * side * LANE_HEDGE_M, dir[0] * side * LANE_HEDGE_M];
                let a = [p[0] + o[0], p[1] + o[1]];
                let b = [
                    a[0] + dir[0] * (HEDGE_PIECE_M - 1.0),
                    a[1] + dir[1] * (HEDGE_PIECE_M - 1.0),
                ];
                lines.push((a, b));
            }
        }
    }
    let blocked = |p: [f32; 2]| {
        !farmland(field, sketch, posts, p[0], p[1])
            || road_map.at(p[0], p[1]) < LANE_HEDGE_M - 1.0
            || built.iter().any(|o| {
                (o.position[0] - p[0]).hypot(o.position[2] - p[1])
                    < o.length_m.max(o.thickness_m) * 0.75 + 3.0
            })
    };
    let mut out = Vec::new();
    for (a, b) in lines {
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        let pieces = (len / HEDGE_PIECE_M).ceil().max(1.0) as usize;
        let dir = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
        for k in 0..pieces {
            let (t0, t1) = (
                k as f32 * len / pieces as f32,
                (k + 1) as f32 * len / pieces as f32,
            );
            let mid = [
                a[0] + dir[0] * (t0 + t1) * 0.5,
                a[1] + dir[1] * (t0 + t1) * 0.5,
            ];
            let ends = [
                [a[0] + dir[0] * t0, a[1] + dir[1] * t0],
                [a[0] + dir[0] * t1, a[1] + dir[1] * t1],
            ];
            if blocked(mid) || ends.iter().any(|e| blocked(*e)) {
                continue;
            }
            let hs: Vec<f32> = ends
                .iter()
                .chain(std::iter::once(&mid))
                .map(|p| field.height_at(p[0], p[1]))
                .collect();
            let (lo, avg) = (
                hs.iter().copied().fold(f32::MAX, f32::min),
                hs.iter().sum::<f32>() / 3.0,
            );
            out.push(MapObject {
                kind: ObjectKind::Hedgerow,
                position: [mid[0], lo, mid[1]],
                facing_deg: heading_of([-dir[1], dir[0]]),
                length_m: t1 - t0 + 0.3,
                height_m: BANK_H_M + (avg - lo),
                thickness_m: BANK_T_M,
                variant: rng.below(4) as u8,
                canopy_m: 0.0,
            });
        }
    }
    out
}

// ------------------------------------------------------------------ nature

/// Points kept apart: a grid of buckets for quick "anything near?" checks.
struct Spread {
    cell: f32,
    buckets: HashMap<(i32, i32), Vec<[f32; 2]>>,
}

impl Spread {
    fn new(cell: f32) -> Self {
        Self {
            cell,
            buckets: HashMap::new(),
        }
    }
    fn key(&self, p: [f32; 2]) -> (i32, i32) {
        (
            (p[0] / self.cell).floor() as i32,
            (p[1] / self.cell).floor() as i32,
        )
    }
    fn near(&self, p: [f32; 2], r: f32) -> bool {
        let (kx, kz) = self.key(p);
        let reach = (r / self.cell).ceil() as i32;
        (-reach..=reach).any(|dx| {
            (-reach..=reach).any(|dz| {
                self.buckets
                    .get(&(kx + dx, kz + dz))
                    .is_some_and(|v| v.iter().any(|q| (q[0] - p[0]).hypot(q[1] - p[1]) < r))
            })
        })
    }
    fn add(&mut self, p: [f32; 2]) {
        let k = self.key(p);
        self.buckets.entry(k).or_default().push(p);
    }
}

trait Range {
    fn range(&mut self, r: (f32, f32)) -> f32;
}

impl Range for SimRng {
    fn range(&mut self, r: (f32, f32)) -> f32 {
        r.0 + (r.1 - r.0) * self.unit()
    }
}

/// Everything already placed, by how much room it needs, for spacing.
fn occupied(objects: &[MapObject]) -> Spread {
    let mut s = Spread::new(8.0);
    for o in objects {
        let r = o.length_m.max(o.thickness_m);
        // Long objects: a point every few metres along them.
        let n = (r / 4.0).ceil().max(1.0) as i32;
        let yaw = o.yaw();
        let right = [yaw.cos(), -yaw.sin()];
        for k in 0..n {
            let t = (k as f32 + 0.5) / n as f32 - 0.5;
            let along = if o.length_m >= o.thickness_m {
                o.length_m
            } else {
                0.0
            };
            s.add([
                o.position[0] + right[0] * along * t,
                o.position[2] + right[1] * along * t,
            ]);
        }
    }
    s
}

/// How wooded a spot is (0 open .. 1 thick woods), from the painted woods
/// with ragged edges; below 0 where nothing grows (water, streets, roads).
fn woods(sketch: &Sketch, road_map: &RoadMap, x: f32, z: f32) -> f32 {
    if sketch.in_town(x, z)
        || sketch.place(x, z).is_some()
        || road_map.at(x, z) < ROAD_HALF_M + 3.0
        || sketch.water_m(x, z) < 6.0
    {
        return -1.0;
    }
    let share = sketch.woods(x, z);
    let ragged = noise(x / 40.0, z / 40.0, 34) * 0.5 + noise(x / 13.0, z / 13.0, 35) * 0.2;
    smooth(((share - 0.5 + ragged * 0.35) / 0.3 + 0.5).clamp(0.0, 1.0))
}

fn trees(
    field: &Heightfield,
    placed: &[MapObject],
    sketch: &Sketch,
    road_map: &RoadMap,
) -> Vec<MapObject> {
    let mut rng = SimRng::new(2026);
    let busy = occupied(placed);
    let mut trunks = Spread::new(8.0);
    let mut out = Vec::new();
    let tree = |x: f32, z: f32, rng: &mut SimRng, out: &mut Vec<MapObject>, trunks: &mut Spread| {
        let height = rng.range(TREE_HEIGHT);
        let trunk = rng.range(TRUNK_DIAMETER);
        let canopy = rng.range(CANOPY_SHARE);
        let (facing, variant) = (rng.unit() * 360.0, rng.below(4) as u8);
        trunks.add([x, z]);
        out.push(MapObject {
            kind: ObjectKind::Tree,
            position: [x, field.height_at(x, z), z],
            facing_deg: facing,
            length_m: trunk,
            height_m: height,
            thickness_m: trunk,
            variant,
            canopy_m: height * canopy,
        });
    };
    let cells = (SIZE_M / TREE_SPACING_M) as i32;
    for pass in 0..2 {
        for cz in 0..cells {
            for cx in 0..cells {
                let (jx, jz, keep) = (rng.unit(), rng.unit(), rng.unit());
                let off = if pass == 0 { 0.0 } else { 0.5 };
                let x = -HALF + 4.0 + (cx as f32 + off + jx) * TREE_SPACING_M;
                let z = -HALF + 4.0 + (cz as f32 + off + jz) * TREE_SPACING_M;
                if x.abs() > HALF - 4.0 || z.abs() > HALF - 4.0 {
                    continue;
                }
                let w = woods(sketch, road_map, x, z);
                if w < 0.0 {
                    continue;
                }
                let chance = if pass == 0 {
                    0.006 + w * 0.92
                } else {
                    w * w * 0.8
                };
                if keep >= chance || trunks.near([x, z], TRUNK_GAP_M) || busy.near([x, z], 6.0) {
                    continue;
                }
                tree(x, z, &mut rng, &mut out, &mut trunks);
            }
        }
    }
    // Trees along the hedgerows.
    for o in placed.iter().filter(|o| o.kind == ObjectKind::Hedgerow) {
        if rng.unit() >= o.length_m / HEDGE_TREE_EVERY_M {
            continue;
        }
        let yaw = o.yaw();
        let t = (rng.unit() - 0.5) * o.length_m * 0.8;
        let (x, z) = (o.position[0] + yaw.cos() * t, o.position[2] - yaw.sin() * t);
        if trunks.near([x, z], 6.0) {
            continue;
        }
        tree(x, z, &mut rng, &mut out, &mut trunks);
    }
    out
}

fn boulders(
    field: &Heightfield,
    placed: &[MapObject],
    sketch: &Sketch,
    road_map: &RoadMap,
    posts: &[Post],
) -> Vec<MapObject> {
    let mut rng = SimRng::new(78);
    let busy = occupied(placed);
    let mut out = Vec::new();
    for _ in 0..90_000 {
        let (x, z) = (
            rng.range((-HALF + 5.0, HALF - 5.0)),
            rng.range((-HALF + 5.0, HALF - 5.0)),
        );
        let keep = rng.unit();
        let size = rng.range((0.6, 2.6));
        let (deep, tall) = (rng.range((0.6, 1.0)), rng.range((0.5, 0.8)));
        let (facing, variant) = (rng.unit() * 360.0, rng.below(4) as u8);
        let slope = cover::slope(field, x, z);
        let water_d = sketch.water_m(x, z);
        let chance = if sketch.land(x, z) == Land::Water {
            0.0
        } else if water_d < 12.0 {
            0.2
        } else if slope > 0.5 {
            0.12
        } else if slope > 0.3 {
            0.04
        } else {
            0.003
        };
        if keep >= chance
            || road_map.at(x, z) < 6.0
            || busy.near([x, z], 4.0)
            || sketch.in_town(x, z)
            || posts
                .iter()
                .any(|p| (p.at[0] - x).hypot(p.at[1] - z) < POST_CLEAR_M)
        {
            continue;
        }
        let height = size * tall;
        out.push(MapObject {
            kind: ObjectKind::Boulder,
            position: [x, field.height_at(x, z) - height * 0.25, z],
            facing_deg: facing,
            length_m: size,
            height_m: height,
            thickness_m: size * deep,
            variant,
            canopy_m: 0.0,
        });
    }
    out
}

/// Fallen logs and stumps where the trees are thick.
fn deadwood(field: &Heightfield, placed: &[MapObject]) -> Vec<MapObject> {
    let mut rng = SimRng::new(412);
    let mut trees = Spread::new(8.0);
    for o in placed.iter().filter(|o| o.kind == ObjectKind::Tree) {
        trees.add([o.position[0], o.position[2]]);
    }
    let mut busy = occupied(placed);
    let mut out = Vec::new();
    for _ in 0..60_000 {
        let (x, z) = (
            rng.range((-HALF + 6.0, HALF - 6.0)),
            rng.range((-HALF + 6.0, HALF - 6.0)),
        );
        let (keep, big, turn) = (rng.unit(), rng.unit(), rng.unit());
        let key = trees.key([x, z]);
        let count: usize = (-2..=2)
            .flat_map(|dx| (-2..=2).map(move |dz| (dx, dz)))
            .filter_map(|(dx, dz)| trees.buckets.get(&(key.0 + dx, key.1 + dz)))
            .map(|v| {
                v.iter()
                    .filter(|q| (q[0] - x).hypot(q[1] - z) < 14.0)
                    .count()
            })
            .sum();
        let thick = (count as f32 / 5.0).min(1.0);
        if count < 2 || keep >= thick * 0.1 || busy.near([x, z], 2.0) {
            continue;
        }
        busy.add([x, z]);
        let ground = field.height_at(x, z);
        out.push(if keep < thick * 0.05 {
            let s = 1.3 + 0.7 * big;
            let (dx, dz) = cover::downhill(field, x, z);
            MapObject {
                kind: ObjectKind::Log,
                position: [x, ground - 0.06, z],
                facing_deg: (dx.atan2(-dz).to_degrees() + (turn - 0.5) * 30.0).rem_euclid(360.0),
                length_m: 3.05 * s,
                height_m: 0.28 * s,
                thickness_m: 0.28 * s,
                ..Default::default()
            }
        } else {
            let s = 0.7 + 0.4 * big;
            MapObject {
                kind: ObjectKind::Stump,
                position: [x, ground - 0.08, z],
                facing_deg: turn * 360.0,
                length_m: 1.59 * s,
                height_m: 0.57 * s,
                thickness_m: 1.43 * s,
                ..Default::default()
            }
        });
    }
    out
}
