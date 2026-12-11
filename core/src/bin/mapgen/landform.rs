//! The shape of the ground, built in the order nature does it:
//!
//! ```text
//!   design   the hill, its spurs and knolls, the draws between them
//!   erode    rain running off it cuts gullies and drops silt (`erosion`)
//!   stream   a valley and stream bed along the foot of the hill
//!   detail   small bumps and hummocks, enough to hide a prone man
//! ```
//!
//! The first three are worked out on a coarse grid (`COARSE_M`), then
//! smoothly enlarged to the map's own grid before the detail goes on.
//!
//! What it makes for the fight, looking up from Blue's start (south-west):
//!
//! - a stream valley to cross on the way to the hill;
//! - the **central draw**, up the middle under the forest: dead ground
//!   most of the way to the summit;
//! - the **west spur** and **south spur** either side of it, each with a
//!   knoll that looks across at the summit (natural fire bases);
//! - a **west draw** and **south draw** beyond them: the flanking routes.

use std::f32::consts::{PI, TAU};

use ltw_core::rng::SimRng;

use super::erosion;
use super::{
    BLUE_START, CELL_M, FOREST_FROM_M, SAMPLES, SIZE_M, SUMMIT, forest_line, lattice, smooth,
};

/// Grid the landforms are worked out on (m). A multiple of `CELL_M`.
const COARSE_M: f32 = 2.0;
const COARSE_N: usize = (SIZE_M / COARSE_M) as usize + 1;

/// The hill: height, flat top, and two slopes added together: a broad, gentle
/// one over the whole map and a steeper one round the summit.
const HILL_HEIGHT_M: f32 = 100.0;
const SUMMIT_FLAT_M: f32 = 35.0;
const HILL_FOOT_M: f32 = 1000.0;
const UPPER_FOOT_M: f32 = 480.0;
/// How much of the height is in the steeper, upper part.
const UPPER_SHARE: f32 = 0.4;

/// A ridge or a draw: a winding line across the ground.
struct Line {
    points: Vec<[f32; 2]>,
    /// How far it stands above (or is cut below) the hill (m).
    height: f32,
    /// How far it reaches to the side (m).
    width: f32,
    /// Share of `height` left at the bottom end.
    end: f32,
}

/// A rounded rise: where, how high, how wide (m).
const KNOLLS: [([f32; 2], f32, f32); 6] = [
    ([185.0, -345.0], 10.0, 62.0), // on the west spur
    ([375.0, -165.0], 10.0, 60.0), // on the south spur
    ([-215.0, 215.0], 5.0, 55.0),  // by Blue's start: a look at the hill
    ([40.0, 470.0], 6.0, 60.0),    // low rises south and west of the stream
    ([-430.0, 60.0], 6.0, 70.0),
    ([-60.0, -330.0], 8.0, 75.0), // further down the west spur
];

/// Broad rolling ground: (amplitude m, wavelength m).
const ROLL: [(f32, f32); 3] = [(4.5, 260.0), (2.6, 120.0), (0.9, 55.0)];
/// Lines bend by up to this much, over this wavelength (m).
const WARP: (f32, f32) = (14.0, 110.0);

/// The stream at the foot of the hill, upstream (west edge) to downstream
/// (south edge), and the height of its bed at either end (m).
const STREAM: [[f32; 2]; 8] = [
    [-540.0, -340.0],
    [-400.0, -235.0],
    [-285.0, -60.0],
    [-150.0, 95.0],
    [-20.0, 215.0],
    [110.0, 300.0],
    [285.0, 385.0],
    [400.0, 540.0],
];
const STREAM_BED_M: (f32, f32) = (-4.0, -8.0);
/// The stream wanders this far either side, over this distance (m).
const MEANDER: (f32, f32) = (30.0, 95.0);
/// Half the width of the bed, its banks' height and width, the flat beside
/// it, and how steeply the valley's sides climb (m, m, m, m, rise/run).
const BED_HALF_M: f32 = 2.5;
const BANK_M: (f32, f32) = (1.4, 4.0);
const FLOOD_PLAIN_M: f32 = 12.0;
const VALLEY_SLOPE: f32 = 0.24;

/// Small bumps: (amplitude m, wavelength m), broad to fine.
const BUMPS: [(f32, f32); 4] = [(0.55, 24.0), (0.4, 10.0), (0.2, 4.0), (0.06, 1.5)];
/// Hummocks: how many, their radius and height ranges (m). Never steeper
/// than `HUMMOCK_STEEPEST` (height over radius), so anyone can walk over.
const HUMMOCKS: usize = 5000;
const HUMMOCK_RADIUS: (f32, f32) = (1.5, 5.0);
const HUMMOCK_HEIGHT: (f32, f32) = (0.2, 1.0);
const HUMMOCK_STEEPEST: f32 = 0.3;

/// Steepest the landforms stand, and steepest between any two neighbouring
/// samples once the bumps are on (rise over run: 0.62 is about 32 degrees).
/// The player can't walk up more than 45 degrees.
const STEEPEST: f32 = 0.62;
const STEEPEST_STEP: f32 = 0.68;

/// The ground is left as designed (no erosion) this close to the summit and
/// Blue's start, easing in over the same distance again (m).
const CALM_M: f32 = 60.0;

/// The whole map's heights, before anything is placed on it.
pub fn ground() -> Vec<f32> {
    let mut coarse = design();
    let before = coarse.clone();
    erosion::erode(&mut coarse, COARSE_N, COARSE_M);
    // Leave the summit and the start as designed.
    for (i, h) in coarse.iter_mut().enumerate() {
        let (x, z) = coarse_point(i);
        *h = before[i] + (*h - before[i]) * calm(x, z);
    }
    carve_stream(&mut coarse);
    erosion::settle(&mut coarse, COARSE_N, COARSE_M, STEEPEST);

    let mut out = enlarge(&coarse);
    let half = SIZE_M * 0.5;
    for iz in 0..SAMPLES {
        for ix in 0..SAMPLES {
            let (x, z) = (ix as f32 * CELL_M - half, iz as f32 * CELL_M - half);
            out[iz * SAMPLES + ix] += layers(&BUMPS, x, z, 60);
        }
    }
    add_hummocks(&mut out);
    erosion::settle(&mut out, SAMPLES, CELL_M, STEEPEST_STEP);
    out
}

/// The hill alone: flat on top, gentle at the foot, steeper near the top.
pub fn hill(x: f32, z: f32) -> f32 {
    let d = flat([x, z], SUMMIT);
    let slope = |foot: f32| {
        let t = ((d - SUMMIT_FLAT_M) / (foot - SUMMIT_FLAT_M)).clamp(0.0, 1.0);
        0.5 * (1.0 + (PI * t).cos())
    };
    HILL_HEIGHT_M * ((1.0 - UPPER_SHARE) * slope(HILL_FOOT_M) + UPPER_SHARE * slope(UPPER_FOOT_M))
}

/// Distance from a spot to the middle of the stream (m).
pub fn stream_distance(stream: &[[f32; 2]], x: f32, z: f32) -> f32 {
    nearest(stream, meander(x, z)).0
}

/// The stream's winding line, to measure from (`stream_distance`).
pub fn stream_line() -> Vec<[f32; 2]> {
    curve(&STREAM)
}

// ------------------------------------------------------------- landforms

/// The land before rain: hill, spurs, knolls, draws, rolling ground.
fn design() -> Vec<f32> {
    let spurs = [
        // West spur: down from the summit past two knolls.
        Line {
            points: curve(&[
                [370.0, -425.0],
                [280.0, -385.0],
                [185.0, -345.0],
                [60.0, -330.0],
                [-60.0, -330.0],
                [-200.0, -270.0],
            ]),
            height: 7.0,
            width: 60.0,
            end: 0.4,
        },
        // South spur.
        Line {
            points: curve(&[
                [425.0, -370.0],
                [400.0, -270.0],
                [375.0, -165.0],
                [310.0, -20.0],
                [270.0, 130.0],
            ]),
            height: 7.0,
            width: 55.0,
            end: 0.4,
        },
    ];
    // The central draw runs up the middle of the forest.
    let central: Vec<[f32; 2]> = (0..=34)
        .map(|i| forest_line(FOREST_FROM_M + 5.0 + i as f32 * 20.0))
        .collect();
    let draws = [
        Line {
            points: central,
            height: 11.0,
            width: 34.0,
            end: 0.35,
        },
        // West draw, north of the west spur.
        Line {
            points: curve(&[
                [340.0, -475.0],
                [200.0, -455.0],
                [30.0, -430.0],
                [-150.0, -390.0],
                [-330.0, -290.0],
                [-390.0, -230.0],
            ]),
            height: 10.0,
            width: 32.0,
            end: 0.3,
        },
        // South draw, east of the south spur.
        Line {
            points: curve(&[
                [470.0, -340.0],
                [465.0, -190.0],
                [430.0, -20.0],
                [390.0, 150.0],
                [300.0, 300.0],
                [270.0, 375.0],
            ]),
            height: 10.0,
            width: 32.0,
            end: 0.3,
        },
    ];
    (0..COARSE_N * COARSE_N)
        .map(|i| {
            let (x, z) = coarse_point(i);
            let p = warp(x, z);
            let mut h = hill(x, z);
            // The rolling ground and the spurs fade out on the summit.
            let off_top = smooth(((flat([x, z], SUMMIT) - 40.0) / 110.0).clamp(0.0, 1.0));
            h += layers(&ROLL, x, z, 30) * off_top;
            for s in &spurs {
                let (d, t) = nearest(&s.points, p);
                h += s.height * swell(t, s.end) * (-(d / s.width).powi(2)).exp() * off_top;
            }
            for (at, height, radius) in KNOLLS {
                h += height * (-(flat(p, at) / radius).powi(2)).exp();
            }
            for s in &draws {
                let (d, t) = nearest(&s.points, p);
                // A rounded V.
                let side = ((d * d + 36.0).sqrt() - 6.0) / s.width;
                h -= s.height * swell(t, s.end) * (-side).exp() * off_top;
            }
            h
        })
        .collect()
}

/// How much of a line's height shows `t` of the way along it: none at the top
/// end, all of it from a third of the way, easing to `end` at the bottom.
fn swell(t: f32, end: f32) -> f32 {
    let up = smooth((t / 0.33).clamp(0.0, 1.0));
    let down = smooth(((t - 0.55) / 0.45).clamp(0.0, 1.0));
    up * (1.0 - (1.0 - end) * down)
}

/// Cut the stream's bed and valley: nothing stands above its sides.
fn carve_stream(heights: &mut [f32]) {
    let line = stream_line();
    for (i, h) in heights.iter_mut().enumerate() {
        let (x, z) = coarse_point(i);
        let (d, t) = nearest(&line, meander(x, z));
        let out = (d - BED_HALF_M).max(0.0);
        let bank = BANK_M.0 * smooth((out / BANK_M.1).clamp(0.0, 1.0));
        let side = (out - BANK_M.1 - FLOOD_PLAIN_M).max(0.0) * VALLEY_SLOPE;
        let valley = STREAM_BED_M.0 + (STREAM_BED_M.1 - STREAM_BED_M.0) * t + bank + side;
        // Blend the two where they meet (a smooth minimum), away from the bed.
        let k = (side * 0.6).min(3.0);
        *h = if k > 0.01 {
            let m = (0.5 + 0.5 * (*h - valley) / k).clamp(0.0, 1.0);
            *h + (valley - *h) * m - k * m * (1.0 - m)
        } else {
            h.min(valley)
        };
    }
}

/// How much erosion a spot takes: none at the summit and Blue's start.
fn calm(x: f32, z: f32) -> f32 {
    let d = flat([x, z], SUMMIT).min(flat([x, z], BLUE_START));
    smooth(((d - CALM_M) / CALM_M).clamp(0.0, 1.0))
}

/// Scattered mounds, long or round, turned every way.
fn add_hummocks(heights: &mut [f32]) {
    let half = SIZE_M * 0.5;
    let mut rng = SimRng::new(1985);
    let mut range = |r: (f32, f32)| r.0 + (r.1 - r.0) * rng.unit();
    for _ in 0..HUMMOCKS {
        let (cx, cz) = (range((-half, half)), range((-half, half)));
        let radius = range(HUMMOCK_RADIUS);
        let height = range(HUMMOCK_HEIGHT).min(radius * HUMMOCK_STEEPEST);
        let long = range((1.0, 2.2));
        let (s, c) = range((0.0, TAU)).sin_cos();
        let reach = (radius * long / CELL_M).ceil() as i64;
        let (ix0, iz0) = (((cx + half) / CELL_M) as i64, ((cz + half) / CELL_M) as i64);
        let last = SAMPLES as i64 - 1;
        for iz in (iz0 - reach).max(0)..=(iz0 + reach).min(last) {
            for ix in (ix0 - reach).max(0)..=(ix0 + reach).min(last) {
                let dx = ix as f32 * CELL_M - half - cx;
                let dz = iz as f32 * CELL_M - half - cz;
                let (u, v) = ((dx * c + dz * s) / long, dz * c - dx * s);
                let d = u.hypot(v) / radius;
                if d < 1.0 {
                    heights[iz as usize * SAMPLES + ix as usize] +=
                        height * 0.5 * (1.0 + (PI * d).cos());
                }
            }
        }
    }
}

// ------------------------------------------------------------- the grid

fn coarse_point(i: usize) -> (f32, f32) {
    let half = SIZE_M * 0.5;
    (
        (i % COARSE_N) as f32 * COARSE_M - half,
        (i / COARSE_N) as f32 * COARSE_M - half,
    )
}

/// The coarse grid at the map's own detail: smooth curves (Catmull-Rom)
/// between its points, so no facets show.
fn enlarge(coarse: &[f32]) -> Vec<f32> {
    let ratio = (COARSE_M / CELL_M) as usize;
    let last = COARSE_N as i64 - 1;
    let at =
        |x: i64, z: i64| coarse[z.clamp(0, last) as usize * COARSE_N + x.clamp(0, last) as usize];
    let mut out = Vec::with_capacity(SAMPLES * SAMPLES);
    for iz in 0..SAMPLES {
        let (cz, tz) = ((iz / ratio) as i64, (iz % ratio) as f32 / ratio as f32);
        for ix in 0..SAMPLES {
            let (cx, tx) = ((ix / ratio) as i64, (ix % ratio) as f32 / ratio as f32);
            let row = |z: i64| cubic([at(cx - 1, z), at(cx, z), at(cx + 1, z), at(cx + 2, z)], tx);
            out.push(cubic([row(cz - 1), row(cz), row(cz + 1), row(cz + 2)], tz));
        }
    }
    out
}

/// A smooth curve through four evenly spaced values, `t` (0..1) of the way
/// from the second to the third.
pub(super) fn cubic(p: [f32; 4], t: f32) -> f32 {
    let a = 2.0 * p[1];
    let b = p[2] - p[0];
    let c = 2.0 * p[0] - 5.0 * p[1] + 4.0 * p[2] - p[3];
    let d = 3.0 * p[1] - p[0] - 3.0 * p[2] + p[3];
    0.5 * (a + (b + (c + d * t) * t) * t)
}

// ------------------------------------------------------------- lines

fn flat(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// A smooth curve through `points`.
pub(super) fn curve(points: &[[f32; 2]]) -> Vec<[f32; 2]> {
    const STEPS: usize = 6;
    let at = |i: i64| points[i.clamp(0, points.len() as i64 - 1) as usize];
    let mut out = Vec::new();
    for i in 0..points.len() as i64 - 1 {
        let p = [at(i - 1), at(i), at(i + 1), at(i + 2)];
        for k in 0..STEPS {
            let t = k as f32 / STEPS as f32;
            out.push([0, 1].map(|a| cubic(p.map(|q| q[a]), t)));
        }
    }
    out.push(points[points.len() - 1]);
    out
}

/// Distance from a point to a line, and how far along it that is (0..1).
pub(super) fn nearest(line: &[[f32; 2]], p: [f32; 2]) -> (f32, f32) {
    let (mut best, mut best_at, mut gone) = (f32::MAX, 0.0, 0.0);
    for w in line.windows(2) {
        let (a, b) = (w[0], w[1]);
        let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
        let len = dx.hypot(dz).max(1e-6);
        let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dz) / (len * len)).clamp(0.0, 1.0);
        let d = flat(p, [a[0] + dx * t, a[1] + dz * t]);
        if d < best {
            (best, best_at) = (d, gone + len * t);
        }
        gone += len;
    }
    (best, best_at / gone.max(1e-6))
}

// ------------------------------------------------------------- noise

/// As `warp`, with the stream's wider wandering added.
fn meander(x: f32, z: f32) -> [f32; 2] {
    let p = warp(x, z);
    let (amp, wave) = MEANDER;
    [
        p[0] + amp * noise(x / wave, z / wave, 52),
        p[1] + amp * noise(x / wave, z / wave, 53),
    ]
}

/// Where a spot is after bending the ground a little, so that lines wander.
fn warp(x: f32, z: f32) -> [f32; 2] {
    let (amp, wave) = WARP;
    [
        x + amp * noise(x / wave, z / wave, 50),
        z + amp * noise(x / wave, z / wave, 51),
    ]
}

pub(super) fn layers(of: &[(f32, f32)], x: f32, z: f32, seed: u32) -> f32 {
    of.iter()
        .enumerate()
        .map(|(i, (amp, wave))| amp * noise(x / wave, z / wave, seed + i as u32))
        .sum()
}

/// Gradient noise, about -1..1: unlike value noise it has no visible grid.
pub(super) fn noise(x: f32, z: f32, seed: u32) -> f32 {
    let (x0, z0) = (x.floor(), z.floor());
    let (fx, fz) = (x - x0, z - z0);
    let corner = |dx: f32, dz: f32| {
        let a = lattice((x0 + dx) as i32, (z0 + dz) as i32, seed) * PI;
        a.cos() * (fx - dx) + a.sin() * (fz - dz)
    };
    let fade = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let (u, v) = (fade(fx), fade(fz));
    let top = corner(0.0, 0.0) + (corner(1.0, 0.0) - corner(0.0, 0.0)) * u;
    let low = corner(0.0, 1.0) + (corner(1.0, 1.0) - corner(0.0, 1.0)) * u;
    (top + (low - top) * v) * 1.5
}
