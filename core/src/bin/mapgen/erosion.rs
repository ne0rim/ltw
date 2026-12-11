//! Weathering. Rain: drops land at random, run downhill picking up soil where
//! it's steep and dropping it where it's flat, which cuts branching gullies
//! and fills hollows. Settling: anything steeper than loose ground can stand
//! slumps until it isn't.
//!
//! Deterministic: the same ground always weathers the same way.

use ltw_core::rng::SimRng;

/// Drops of rain, and the most steps each runs.
const DROPS: usize = 55_000;
const STEPS: usize = 64;
/// How much a drop keeps its direction (0 always downhill .. 1 never turns).
const INERTIA: f32 = 0.25;
/// Soil a drop can carry, per unit of slope, speed and water.
const CAPACITY: f32 = 4.0;
const MIN_CAPACITY: f32 = 0.01;
/// Share of the difference dropped or picked up each step.
const DEPOSIT: f32 = 0.3;
const PICK_UP: f32 = 0.25;
const EVAPORATE: f32 = 0.015;
const GRAVITY: f32 = 4.0;
/// Soil comes from this many cells round the drop.
const BRUSH: i64 = 4;
/// The change is smoothed this many times, so gullies have round edges.
const SMOOTHING: usize = 2;
/// Rain never changes the ground by more than this: cut, filled (m).
const MOST: (f32, f32) = (4.0, 1.5);

/// Most times over the ground when settling it.
const SETTLE_PASSES: usize = 30;

/// Rain on an `n` by `n` grid of heights, `cell` metres apart.
pub fn erode(heights: &mut [f32], n: usize, cell: f32) {
    let before = heights.to_vec();
    // Work in cells, so slopes are rise over run.
    let mut g: Vec<f32> = heights.iter().map(|h| h / cell).collect();
    let brush: Vec<(i64, i64, f32)> = {
        let all: Vec<_> = (-BRUSH..=BRUSH)
            .flat_map(|z| (-BRUSH..=BRUSH).map(move |x| (x, z)))
            .map(|(x, z)| (x, z, BRUSH as f32 - ((x * x + z * z) as f32).sqrt()))
            .filter(|b| b.2 > 0.0)
            .collect();
        let total: f32 = all.iter().map(|b| b.2).sum();
        all.into_iter().map(|(x, z, w)| (x, z, w / total)).collect()
    };
    let edge = (n - 2) as f32;
    let mut rng = SimRng::new(806);
    for _ in 0..DROPS {
        let (mut x, mut z) = (rng.unit() * edge, rng.unit() * edge);
        let (mut dx, mut dz) = (0.0_f32, 0.0_f32);
        let (mut speed, mut water, mut soil) = (1.0_f32, 1.0_f32, 0.0_f32);
        for _ in 0..STEPS {
            let (ix, iz) = (x as usize, z as usize);
            let (fx, fz) = (x - ix as f32, z - iz as f32);
            let (height, gx, gz) = sample(&g, n, x, z);
            dx = dx * INERTIA - gx * (1.0 - INERTIA);
            dz = dz * INERTIA - gz * (1.0 - INERTIA);
            let len = dx.hypot(dz);
            if len < 1e-6 {
                break;
            }
            (dx, dz) = (dx / len, dz / len);
            (x, z) = (x + dx, z + dz);
            if x < 0.0 || z < 0.0 || x >= edge || z >= edge {
                break;
            }
            let drop = sample(&g, n, x, z).0 - height;
            let carry = (-drop * speed * water * CAPACITY).max(MIN_CAPACITY);
            if soil > carry || drop > 0.0 {
                // Uphill: fill the hollow behind; else drop the excess.
                let d = if drop > 0.0 {
                    soil.min(drop)
                } else {
                    (soil - carry) * DEPOSIT
                };
                soil -= d;
                let i = iz * n + ix;
                g[i] += d * (1.0 - fx) * (1.0 - fz);
                g[i + 1] += d * fx * (1.0 - fz);
                g[i + n] += d * (1.0 - fx) * fz;
                g[i + n + 1] += d * fx * fz;
            } else {
                let take = ((carry - soil) * PICK_UP).min(-drop);
                for (bx, bz, w) in &brush {
                    let (cx, cz) = (ix as i64 + bx, iz as i64 + bz);
                    if cx >= 0 && cz >= 0 && cx < n as i64 && cz < n as i64 {
                        g[cz as usize * n + cx as usize] -= take * w;
                    }
                }
                soil += take;
            }
            speed = (speed * speed - drop * GRAVITY).max(0.0).sqrt();
            water *= 1.0 - EVAPORATE;
        }
    }
    let mut change: Vec<f32> = g
        .iter()
        .zip(&before)
        .map(|(g, b)| (g * cell - b).clamp(-MOST.0, MOST.1))
        .collect();
    for _ in 0..SMOOTHING {
        change = smoothed(&change, n);
    }
    for (h, c) in heights.iter_mut().zip(&change) {
        *h += c;
    }
}

/// Every value averaged with its neighbours.
fn smoothed(v: &[f32], n: usize) -> Vec<f32> {
    let last = n as i64 - 1;
    (0..n * n)
        .map(|i| {
            let (x, z) = ((i % n) as i64, (i / n) as i64);
            let mut sum = 0.0;
            for dz in -1..=1_i64 {
                for dx in -1..=1_i64 {
                    let w = [2.0, 1.0][dx.unsigned_abs() as usize]
                        * [2.0, 1.0][dz.unsigned_abs() as usize];
                    let (cx, cz) = ((x + dx).clamp(0, last), (z + dz).clamp(0, last));
                    sum += w * v[cz as usize * n + cx as usize];
                }
            }
            sum / 16.0
        })
        .collect()
}

/// Height and slope (x, z) at a spot between grid points.
fn sample(g: &[f32], n: usize, x: f32, z: f32) -> (f32, f32, f32) {
    let (ix, iz) = (x as usize, z as usize);
    let (fx, fz) = (x - ix as f32, z - iz as f32);
    let i = iz * n + ix;
    let (a, b, c, d) = (g[i], g[i + 1], g[i + n], g[i + n + 1]);
    (
        (a * (1.0 - fx) + b * fx) * (1.0 - fz) + (c * (1.0 - fx) + d * fx) * fz,
        (b - a) * (1.0 - fz) + (d - c) * fz,
        (c - a) * (1.0 - fx) + (d - b) * fx,
    )
}

/// Let anything steeper than `steepest` (rise over run) slump downhill.
pub fn settle(heights: &mut [f32], n: usize, cell: f32, steepest: f32) {
    settle_passes(heights, n, cell, steepest, SETTLE_PASSES);
}

/// As `settle`, going over the ground up to `passes` times.
pub fn settle_passes(heights: &mut [f32], n: usize, cell: f32, steepest: f32, passes: usize) {
    let most = steepest * cell;
    for _ in 0..passes {
        let mut moved = false;
        for z in 0..n {
            for x in 0..n {
                let i = z * n + x;
                for j in [(x + 1 < n).then_some(i + 1), (z + 1 < n).then_some(i + n)] {
                    let Some(j) = j else { continue };
                    let diff = heights[i] - heights[j];
                    if diff.abs() > most {
                        let shift = (diff.abs() - most) * 0.5 * diff.signum();
                        heights[i] -= shift;
                        heights[j] += shift;
                        moved = true;
                    }
                }
            }
        }
        if !moved {
            break;
        }
    }
}
