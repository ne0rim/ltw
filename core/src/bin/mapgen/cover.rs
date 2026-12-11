//! What the ground is made of: forest floor under the trees, stones in the
//! stream, rock on the steepest slopes, worn earth round the barricades.

use ltw_core::map::{Ground, Heightfield, MapObject, ObjectKind};

use super::smooth;

/// Each square of the ground cover grid is this wide (m).
pub const CELL_M: f32 = 2.0;

/// A tree makes the ground forest floor out to about this far (m).
const TREE_REACH_M: f32 = 6.0;
/// Stones reach this far from the middle of the stream, fading over the same
/// again; damp reaches this far (m).
const STONES_M: f32 = 3.5;
const DAMP_M: f32 = 16.0;
/// Rock starts to show at this slope (rise over run), and is all there is by
/// the second.
const ROCK_SLOPE: (f32, f32) = (0.36, 0.52);
/// Worn earth this far round a barricade (m).
const WORN_M: f32 = 7.0;

/// The ground cover grid for a map `size_m` across. `water` is how far a
/// spot is from running water (m); `track` how much a spot is worn to bare
/// earth by roads and streets (0..1).
pub fn ground_cover(
    field: &Heightfield,
    objects: &[MapObject],
    size_m: f32,
    water: &dyn Fn(f32, f32) -> f32,
    track: &dyn Fn(f32, f32) -> f32,
) -> (usize, Vec<u8>) {
    #[allow(non_snake_case)]
    let (SIZE_M, CELLS) = (size_m, (size_m / CELL_M).round() as usize);
    let cell = CELL_M;
    let centre = |i: usize| (i as f32 + 0.5) * cell - SIZE_M * 0.5;
    let mut forest = vec![0.0_f32; CELLS * CELLS];
    let mut worn = vec![0.0_f32; CELLS * CELLS];
    let splat = |grid: &mut [f32], o: &MapObject, reach: f32| {
        let wide = (reach * 2.0 / cell).ceil() as i64;
        let at = |v: f32| ((v + SIZE_M * 0.5) / cell) as i64;
        let (cx, cz) = (at(o.position[0]), at(o.position[2]));
        for iz in (cz - wide).max(0)..=(cz + wide).min(CELLS as i64 - 1) {
            for ix in (cx - wide).max(0)..=(cx + wide).min(CELLS as i64 - 1) {
                let d = (centre(ix as usize) - o.position[0])
                    .hypot(centre(iz as usize) - o.position[2]);
                grid[iz as usize * CELLS + ix as usize] += (-(d / reach).powi(2)).exp();
            }
        }
    };
    for o in objects {
        match o.kind {
            ObjectKind::Tree => splat(&mut forest, o, TREE_REACH_M),
            ObjectKind::Barricade | ObjectKind::AmmoBox => splat(&mut worn, o, WORN_M),
            _ => {}
        }
    }

    let mut out = Vec::with_capacity(CELLS * CELLS * 4);
    for iz in 0..CELLS {
        for ix in 0..CELLS {
            let (x, z) = (centre(ix), centre(iz));
            let water = water(x, z);
            let stones = 1.0 - smooth(((water - STONES_M) / STONES_M).clamp(0.0, 1.0));
            let damp = 1.0 - smooth((water / DAMP_M).clamp(0.0, 1.0));
            let (lo, hi) = ROCK_SLOPE;
            let rock = smooth(((slope(field, x, z) - lo) / (hi - lo)).clamp(0.0, 1.0));
            let i = iz * CELLS + ix;
            let ground = Ground {
                forest: 1.0 - (-0.9 * forest[i]).exp(),
                bare: stones.max((worn[i] * 0.8).min(0.8)).max(track(x, z)),
                rock,
                wet: damp,
            };
            out.extend(ground.to_bytes());
        }
    }
    (CELLS, out)
}

/// How steep the lie of the land is (rise over run), ignoring small bumps.
pub fn slope(field: &Heightfield, x: f32, z: f32) -> f32 {
    let (gx, gz) = downhill(field, x, z);
    gx.hypot(gz)
}

/// The way the land falls (x, z), as rise over run.
pub fn downhill(field: &Heightfield, x: f32, z: f32) -> (f32, f32) {
    const R: f32 = 4.0;
    let h = |dx: f32, dz: f32| field.height_at(x + dx, z + dz);
    (
        (h(-R, 0.0) - h(R, 0.0)) / (2.0 * R),
        (h(0.0, -R) - h(0.0, R)) / (2.0 * R),
    )
}
