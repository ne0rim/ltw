//! Where to put the fire bases and the assault for an attack, chosen from
//! the ground.
//!
//! - Fire bases sit on a ring `FIRE_BASE_RANGE` out, on our side of the
//!   objective. A spot must see the enemy (or at least the objective): you
//!   can't pin what you can't shoot at. More enemy in view and more cover is
//!   better; a long walk is worse. A second fire base wants to be well round
//!   from the first, so their fire crosses.
//! - The assault forms up on a ring `FORM_UP_BACK` out, at least
//!   `MIN_ATTACK_ANGLE_DEG` round from every fire base (two directions of
//!   attack), best at `BEST_ATTACK_ANGLE_DEG`. Dead ground (the enemy can't
//!   see it), cover and a short walk are better.
//!
//! Fire bases and assault are chosen together (every combination scored), so
//! the fire bases never take the only ground the assault could use. If two
//! fire bases leave no room for a second direction, one is used.
//!
//! Every score has a little randomness (`JITTER`) so attacks vary.

use crate::rng::SimRng;
use crate::systems::command::tuning;

use super::ground::{Ground, flat};
use super::weights;

/// Where an attack's pieces go.
#[derive(Debug, Clone, PartialEq)]
pub struct AttackSites {
    /// Fire base positions, best first.
    pub fire_bases: Vec<[f32; 3]>,
    /// What each fire base shoots at: the middle of the enemy it can see
    /// (or the objective).
    pub targets: Vec<[f32; 3]>,
    /// Where the assault forms up.
    pub form_up: [f32; 3],
}

/// Distance between assault sites on the ring (deg).
const STEP_DEG: f32 = 10.0;
/// Fire base spots are tried this far either side of our line (deg).
const FIRE_BASE_ARC_DEG: f32 = 100.0;

/// Choose `fire_bases` fire base spots (1 or 2) and an assault form-up for
/// an attack on `objective` by troops now at `from`. `enemies` are the enemy
/// near the objective. None if no spot can see the objective at all.
pub fn attack_sites(
    ground: &Ground,
    objective: [f32; 3],
    from: [f32; 3],
    enemies: &[[f32; 3]],
    fire_bases: usize,
    rng: &mut SimRng,
) -> Option<AttackSites> {
    let map = ground.map();
    let on_ground = |p: [f32; 2]| [p[0], map.height_at(p[0], p[1]), p[1]];
    let half = map.size_m / 2.0 - 10.0;
    let on_map = |p: [f32; 3]| p[0].abs() < half && p[2].abs() < half;
    let toward_us = bearing(objective, from);
    let ring = |r: f32, b: f32| on_ground([objective[0] + r * b.sin(), objective[2] - r * b.cos()]);
    let eye = |p: [f32; 3]| [p[0], p[1] + weights::MOVER_HEIGHT_M, p[2]];
    let aim = |p: [f32; 3]| [p[0], p[1] + 1.0, p[2]];

    // Fire base candidates: (score, bearing, spot, target).
    let n = (FIRE_BASE_ARC_DEG / STEP_DEG) as i32;
    let mut candidates: Vec<(f32, f32, [f32; 3], [f32; 3])> = Vec::new();
    for k in -n..=n {
        let b = toward_us + (k as f32 * STEP_DEG).to_radians();
        let spot = ring(tuning::FIRE_BASE_RANGE, b);
        if !on_map(spot) {
            continue;
        }
        let seen: Vec<[f32; 3]> = enemies
            .iter()
            .copied()
            .filter(|e| ground.can_see(eye(spot), aim(*e)))
            .collect();
        let sees_objective = ground.can_see(eye(spot), aim(objective));
        if seen.is_empty() && !sees_objective {
            continue;
        }
        let share = if enemies.is_empty() {
            1.0
        } else {
            seen.len() as f32 / enemies.len() as f32
        };
        let target = centre(&seen).unwrap_or(objective);
        let score = weights::FIRE_BASE_SEES_ENEMY * share
            + weights::FIRE_BASE_COVER * ground.cover_near(spot)
            - flat(from, spot)
            + rng.unit() * weights::JITTER;
        candidates.push((score, b, spot, target));
    }
    if candidates.is_empty() {
        return None;
    }

    // Assault form-up candidates anywhere round the ring: (score, bearing,
    // spot), scored without the angle (that depends on the fire bases).
    let mut assaults: Vec<(f32, f32, [f32; 3])> = Vec::new();
    for k in 0..(360.0 / STEP_DEG) as i32 {
        let b = (k as f32 * STEP_DEG).to_radians();
        let spot = ring(tuning::FORM_UP_BACK, b);
        if !on_map(spot) {
            continue;
        }
        let score = weights::FORM_UP_HIDDEN * (1.0 - ground.exposure_of(spot))
            + weights::FORM_UP_COVER * ground.cover_near(spot)
            - flat(from, spot)
            + rng.unit() * weights::JITTER;
        assaults.push((score, b, spot));
    }
    if assaults.is_empty() {
        return None;
    }

    // Choose fire bases and assault together, so the fire bases never take
    // the only ground the assault could come in from.
    let min_angle = weights::MIN_ATTACK_ANGLE_DEG.to_radians();
    let best_angle = weights::BEST_ATTACK_ANGLE_DEG.to_radians();
    let min_spread = weights::FIRE_BASE_MIN_SPREAD_DEG.to_radians();
    let angle_value = |apart: f32| {
        weights::ATTACK_ANGLE * (1.0 - (apart - best_angle).abs() / best_angle).max(0.0)
    };
    let spread_value = |a: f32, b: f32| {
        weights::FIRE_BASE_SPREAD * (angle_between(a, b) / 60f32.to_radians()).min(1.0)
    };
    // (total, fire base indices, assault index)
    let mut best: Option<(f32, Vec<usize>, usize)> = None;
    let mut consider = |total: f32, fbs: Vec<usize>, a: usize| {
        if best.as_ref().is_none_or(|b| total > b.0) {
            best = Some((total, fbs, a));
        }
    };
    let pairs: Vec<Vec<usize>> = if fire_bases >= 2 {
        (0..candidates.len())
            .flat_map(|i| ((i + 1)..candidates.len()).map(move |j| vec![i, j]))
            .filter(|p| angle_between(candidates[p[0]].1, candidates[p[1]].1) >= min_spread)
            .collect()
    } else {
        (0..candidates.len()).map(|i| vec![i]).collect()
    };
    for fbs in &pairs {
        let fire: f32 = fbs.iter().map(|i| candidates[*i].0).sum::<f32>()
            + if fbs.len() == 2 {
                spread_value(candidates[fbs[0]].1, candidates[fbs[1]].1)
            } else {
                0.0
            };
        for (a, assault) in assaults.iter().enumerate() {
            let apart = fbs
                .iter()
                .map(|i| angle_between(candidates[*i].1, assault.1))
                .fold(f32::MAX, f32::min);
            if apart >= min_angle {
                consider(fire + assault.0 + angle_value(apart), fbs.clone(), a);
            }
        }
    }

    let (fbs, a) = match best {
        Some((_, fbs, a)) => (fbs, a),
        // Two fire bases leave no room for a second direction: try one.
        None if fire_bases >= 2 => {
            return attack_sites(ground, objective, from, enemies, 1, rng);
        }
        // Hemmed in (a map edge): the best fire base, and the assault from as
        // far round from it as there is.
        None => {
            let fb = (0..candidates.len())
                .max_by(|x, y| candidates[*x].0.total_cmp(&candidates[*y].0))?;
            let a = (0..assaults.len()).max_by(|x, y| {
                angle_between(candidates[fb].1, assaults[*x].1)
                    .total_cmp(&angle_between(candidates[fb].1, assaults[*y].1))
            })?;
            (vec![fb], a)
        }
    };
    Some(AttackSites {
        fire_bases: fbs.iter().map(|i| candidates[*i].2).collect(),
        targets: fbs.iter().map(|i| candidates[*i].3).collect(),
        form_up: assaults[a].2,
    })
}

/// Up to `n` of `points`, spread round `centre` by bearing (so a ring of
/// defenders is watched from all sides, not just one).
pub fn spread_out(points: &[[f32; 3]], centre: [f32; 3], n: usize) -> Vec<[f32; 3]> {
    if points.len() <= n {
        return points.to_vec();
    }
    let mut by_bearing: Vec<(f32, [f32; 3])> =
        points.iter().map(|p| (bearing(centre, *p), *p)).collect();
    by_bearing.sort_by(|a, b| a.0.total_cmp(&b.0));
    (0..n)
        .map(|i| by_bearing[i * by_bearing.len() / n].1)
        .collect()
}

/// Compass bearing (radians, clockwise from north = -Z) from `a` to `b`.
pub fn bearing(a: [f32; 3], b: [f32; 3]) -> f32 {
    (b[0] - a[0]).atan2(-(b[2] - a[2]))
}

/// Angle between two bearings (0..PI).
pub fn angle_between(a: f32, b: f32) -> f32 {
    let d = (a - b).rem_euclid(std::f32::consts::TAU);
    d.min(std::f32::consts::TAU - d)
}

fn centre(points: &[[f32; 3]]) -> Option<[f32; 3]> {
    if points.is_empty() {
        return None;
    }
    let n = points.len() as f32;
    let s = points
        .iter()
        .fold([0.0; 3], |a, p| [a[0] + p[0], a[1] + p[1], a[2] + p[2]]);
    Some([s[0] / n, s[1] / n, s[2] / n])
}
