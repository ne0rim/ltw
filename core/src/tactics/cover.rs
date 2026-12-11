//! Cover for one soldier against one threat: a tree trunk, a boulder or a
//! sandbag wall between them and the enemy.
//!
//! [`find_cover`] looks at every object near the soldier, picks the spot
//! right behind it on the far side from the threat, and keeps the spots that
//! really block the line of fire. That is checked the same way a bullet is
//! stopped (`MapDef::obstruction`), so a spot counts as cover only if rounds
//! from the threat would hit the object (or the ground) first. A body is wider
//! than a thin trunk, so each spot is checked along three lines (the body's
//! middle and both edges); thick trunks and rocks cover all three.
//!
//! The ground counts too: a spot in dead ground (behind a rise) is covered
//! whatever stands there.

use crate::ballistics::{BODY_RADIUS, body_height};
use crate::components::{Stance, place, yaw_towards};
use crate::map::{MapDef, MapObject, ObjectKind};

use super::ground::flat;

/// Tuning for taking cover. They'll move into data files later.
pub mod tuning {
    /// Gap between the object and the soldier's body (m).
    pub const GAP_M: f32 = 0.15;
    /// Spots along a sandbag wall are this far apart (m).
    pub const WALL_SPOT_EVERY_M: f32 = 1.2;
    /// Two soldiers don't share a spot closer than this (m).
    pub const SPOT_SPACING_M: f32 = 1.0;
    /// A spot that covers only part of the body costs this many metres of
    /// walking for each line that's open (of three).
    pub const PARTLY_OPEN: f32 = 12.0;
    /// The line of fire is checked starting this far from the threat, so
    /// the shooter's own cover doesn't count (m).
    pub const SHOOTER_COVER_M: f32 = 2.0;
    /// A boulder this tall (above the ground) hides someone crouching (m);
    /// a lower one, only someone lying down.
    pub const CROUCH_BEHIND_M: f32 = 1.0;
}

/// A place to take cover.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoverSpot {
    /// Where to stand (on the ground).
    pub at: [f32; 3],
    /// Facing (yaw) toward the threat.
    pub facing: f32,
    /// The stance that keeps the body behind the object.
    pub stance: Stance,
    /// Lines of fire blocked, of three (3 = fully covered).
    pub blocked: u8,
}

/// The best cover within `radius` of `here` against a threat at `threat`
/// (the enemy's eye or muzzle). Spots within `SPOT_SPACING_M` of one in
/// `taken` are left for whoever took them. `None` if nothing near gives any
/// cover.
pub fn find_cover(
    map: &MapDef,
    here: [f32; 3],
    threat: [f32; 3],
    radius: f32,
    taken: &[[f32; 3]],
) -> Option<CoverSpot> {
    let mut best: Option<(f32, CoverSpot)> = None;
    for (_, o) in map.objects_within(here, radius) {
        for (at, stance) in spots_behind(map, o, threat) {
            let walk = flat(here, at);
            if walk > radius || taken.iter().any(|t| flat(*t, at) < tuning::SPOT_SPACING_M) {
                continue;
            }
            let blocked = lines_blocked(map, at, stance, threat);
            if blocked == 0 {
                continue;
            }
            let cost = walk + f32::from(3 - blocked) * tuning::PARTLY_OPEN;
            if best.is_none_or(|(c, _)| cost < c) {
                let (dx, dz) = (threat[0] - at[0], threat[2] - at[2]);
                best = Some((
                    cost,
                    CoverSpot {
                        at,
                        facing: yaw_towards(dx, dz),
                        stance,
                        blocked,
                    },
                ));
            }
        }
    }
    best.map(|(_, s)| s)
}

/// Is someone at `at` in `stance` fully covered from `threat`?
pub fn is_covered(map: &MapDef, at: [f32; 3], stance: Stance, threat: [f32; 3]) -> bool {
    lines_blocked(map, at, stance, threat) == 3
}

/// Where to get behind an object, away from `threat`, and how low to get.
fn spots_behind(map: &MapDef, o: &MapObject, threat: [f32; 3]) -> Vec<([f32; 3], Stance)> {
    let on_ground = |p: [f32; 3]| [p[0], map.height_at(p[0], p[2]), p[2]];
    // Straight back from the object, away from the threat.
    let (dx, dz) = (o.position[0] - threat[0], o.position[2] - threat[2]);
    let len = (dx * dx + dz * dz).sqrt().max(0.01);
    let away = [dx / len, dz / len];
    let behind = |depth: f32| {
        let back = depth + tuning::GAP_M + BODY_RADIUS;
        on_ground([
            o.position[0] + away[0] * back,
            o.position[1],
            o.position[2] + away[1] * back,
        ])
    };
    match o.kind {
        ObjectKind::AmmoBox => Vec::new(),
        // Crouched behind the trunk: low enough to stay behind it, ready to
        // lean out and fire.
        ObjectKind::Tree => vec![(
            behind(o.length_m.max(o.thickness_m) * 0.5),
            Stance::Crouching,
        )],
        ObjectKind::Boulder | ObjectKind::Stump => {
            let top = o.position[1] + o.height_m - map.height_at(o.position[0], o.position[2]);
            let stance = if top >= tuning::CROUCH_BEHIND_M {
                Stance::Crouching
            } else {
                Stance::Prone
            };
            vec![(behind(o.length_m.max(o.thickness_m) * 0.5), stance)]
        }
        // Along the wall, log, hedgerow or building, on the side away from
        // the threat.
        ObjectKind::Barricade | ObjectKind::Log | ObjectKind::Hedgerow | ObjectKind::Building => {
            let stance = if o.height_m >= tuning::CROUCH_BEHIND_M {
                Stance::Crouching
            } else {
                Stance::Prone
            };
            let yaw = o.yaw();
            let ahead = place(o.position, yaw, 0.0, 1.0);
            let front = [ahead[0] - o.position[0], ahead[2] - o.position[2]];
            let threat_in_front = (threat[0] - o.position[0]) * front[0]
                + (threat[2] - o.position[2]) * front[1]
                > 0.0;
            let off = o.thickness_m * 0.5 + tuning::GAP_M + BODY_RADIUS;
            let forward = if threat_in_front { -off } else { off };
            let n = (o.length_m / tuning::WALL_SPOT_EVERY_M).floor().max(1.0) as usize;
            (0..n)
                .map(|i| {
                    let along = -o.length_m * 0.5 + o.length_m * (i as f32 + 0.5) / n as f32;
                    (on_ground(place(o.position, yaw, along, forward)), stance)
                })
                .collect()
        }
    }
}

/// How many of three lines of fire from `threat` to a body at `at` are
/// blocked: through the body's middle and its left and right edges, at
/// chest height for the stance.
fn lines_blocked(map: &MapDef, at: [f32; 3], stance: Stance, threat: [f32; 3]) -> u8 {
    let chest = at[1] + body_height(stance) * 0.6;
    let (dx, dz) = (at[0] - threat[0], at[2] - threat[2]);
    let len = (dx * dx + dz * dz).sqrt().max(0.01);
    // Across the line of fire.
    let side = [-dz / len, dx / len];
    let edge = BODY_RADIUS * 0.8;
    [-edge, 0.0, edge]
        .into_iter()
        .filter(|o| {
            let target = [at[0] + side[0] * o, chest, at[2] + side[1] * o];
            blocked(map, threat, target)
        })
        .count() as u8
}

/// Does something stop a round from `from` before it reaches `to`?
fn blocked(map: &MapDef, from: [f32; 3], to: [f32; 3]) -> bool {
    let d = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
    let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    if len <= tuning::SHOOTER_COVER_M {
        return false;
    }
    let dir = [d[0] / len, d[1] / len, d[2] / len];
    let skip = tuning::SHOOTER_COVER_M;
    let start = [
        from[0] + dir[0] * skip,
        from[1] + dir[1] * skip,
        from[2] + dir[2] * skip,
    ];
    let span = len - skip;
    // Stopped short of the body (with a little room for the body itself).
    map.obstruction(start, dir, span)
        .is_some_and(|t| t < span - BODY_RADIUS * 0.5)
}
