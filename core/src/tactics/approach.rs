//! The approach: where to form up before an attack, and the covered route
//! there.
//!
//! Form-up points are tried on a ring `APPROACH_STANDOFF` outside the area,
//! up to `APPROACH_ARC_DEG` either side of the direct line. One route search
//! from the unit prices them all: the cost of the most covered way there,
//! plus `FUP_SEEN` if the enemy can see the point itself.

use crate::components::{Area, Route, yaw_towards};
use crate::map::MapDef;
use crate::systems::command::tuning;

use super::ground::{Ground, flat};
use super::route::CostField;
use super::sites::bearing;
use super::weights;

/// A chosen form-up point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Approach {
    pub form_up: [f32; 3],
    /// Facing toward the area.
    pub facing: f32,
    /// The way there, ending at the form-up point.
    pub route: Route,
}

/// Choose a form-up point for an attack on `area` by troops at `from`, with
/// the enemy at `enemies` (the area's middle is watched too). None if `from`
/// is already close enough (no approach needed).
pub fn choose_approach(
    map: Option<&MapDef>,
    from: [f32; 3],
    area: &Area,
    enemies: &[[f32; 3]],
) -> Option<Approach> {
    let ring = area.radius + tuning::APPROACH_STANDOFF;
    if flat(from, area.centre) <= ring + tuning::APPROACH_REACHED {
        return None;
    }
    let toward_us = bearing(area.centre, from);
    let half = map.map_or(f32::MAX, |m| m.size_m / 2.0 - tuning::MAP_EDGE_MARGIN);
    let height = |x: f32, z: f32| map.map_or(0.0, |m| m.height_at(x, z));
    let step = tuning::APPROACH_STEP_DEG;
    let n = (tuning::APPROACH_ARC_DEG / step) as i32;
    let candidates: Vec<[f32; 3]> = (-n..=n)
        .map(|k| toward_us + (k as f32 * step).to_radians())
        .map(|b| {
            let (x, z) = (
                area.centre[0] + ring * b.sin(),
                area.centre[2] - ring * b.cos(),
            );
            [x, height(x, z), z]
        })
        .filter(|p| p[0].abs() <= half && p[2].abs() <= half)
        .collect();
    let facing_from = |p: [f32; 3]| {
        let (dx, dz) = (area.centre[0] - p[0], area.centre[2] - p[2]);
        yaw_towards(dx, dz)
    };

    let Some(map) = map else {
        // No ground to read: the nearest point, straight there.
        let p = *candidates
            .iter()
            .min_by(|a, b| flat(from, **a).total_cmp(&flat(from, **b)))?;
        return Some(Approach {
            form_up: p,
            facing: facing_from(p),
            route: Route::new(&[p]),
        });
    };

    let mut watchers = vec![area.centre];
    watchers.extend(spread_out(enemies, area.centre, weights::MAX_WATCHERS - 1));
    let mut ground = Ground::new(map, &watchers);
    let cells: Vec<usize> = candidates.iter().map(|p| ground.cell_of(*p)).collect();
    let field = CostField::search(&mut ground, from, &cells);
    let (cell, p, _) = candidates
        .iter()
        .zip(&cells)
        .map(|(p, c)| {
            let cost = field.cost(*c) + weights::FUP_SEEN * ground.exposure_of(*p);
            (*c, *p, cost)
        })
        .filter(|(_, _, cost)| cost.is_finite())
        .min_by(|a, b| a.2.total_cmp(&b.2))?;
    Some(Approach {
        form_up: p,
        facing: facing_from(p),
        route: field.route_to(&ground, cell, p)?,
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
