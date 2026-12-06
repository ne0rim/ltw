//! Fire modes: soldiers spotting the enemy and shooting on their own.
//!
//! Every section and HQ has a `FireMode`:
//!
//! - `HoldFire`  : never fire on their own (an explicit fire order still
//!   goes through: "hold fire unless ordered").
//! - `ReturnFire`: once the unit is fired on, soldiers who can see an enemy
//!   fire back. Soldiers not on a move order crouch and get behind the
//!   nearest cover (rock, tree, sandbags) on the far side from the shooter.
//! - `Alert`     : fire at any enemy they can see in range.
//!
//! The mode is the unit's standing rule, so it holds through moves: a unit
//! on Alert shoots while it walks (less accurately).
//!
//! **Spotting.** A soldier sees an enemy within `SIGHT_MAX_M` if nothing on
//! the map is in the way and the enemy is within their *detection range*:
//! shorter for crouched, prone or under-canopy targets, longer for moving
//! ones, and the full range for anyone who has just fired (muzzle flash).
//!
//! Each soldier looks again every `LOOK_EVERY_TICKS` ticks; soldiers are
//! spread over those ticks so the work is even. A soldier on an ordered fire
//! mission is left to it.

use bevy_ecs::entity::Entity;
use bevy_ecs::query::{QueryData, With, Without};
use bevy_ecs::system::{Query, Res, ResMut};

use crate::ballistics;
use crate::components::{
    Activity, CurrentOrder, FireControl, FireMode, GoalFacing, LifeState, Members, MoveGoal, Order,
    PlayerControlled, Role, Side, Soldier, Stance, Suppression, Transform, Unit, Velocity,
    yaw_towards,
};
use crate::map::{ActiveMap, MapDef, ObjectKind};
use crate::rng::SimRng;
use crate::sim::SimClock;
use crate::tactics::ground::{clear_sight, concealed, flat};

/// Tuning for spotting and engaging. They'll move into data files later.
pub mod tuning {
    /// Nobody spots a soldier beyond this (m).
    pub const SIGHT_MAX_M: f32 = 750.0;
    /// Detection range, as a share of `SIGHT_MAX_M`, for a target who is...
    pub const STANDING: f32 = 1.0;
    pub const CROUCHING: f32 = 0.6;
    pub const PRONE: f32 = 0.3;
    /// ...times this if they're moving...
    pub const MOVING: f32 = 1.4;
    /// ...times this under tree canopy.
    pub const UNDER_CANOPY: f32 = 0.5;
    /// Someone who fired this recently can be seen out to `SIGHT_MAX_M` (s).
    pub const MUZZLE_FLASH_S: f64 = 4.0;
    /// Soldiers open fire at enemy this close (m).
    pub const ENGAGE_RANGE_M: f32 = 450.0;
    /// A unit counts as under fire for this long after a round comes close (s).
    pub const UNDER_FIRE_S: f64 = 15.0;
    /// Each soldier looks around every this many ticks.
    pub const LOOK_EVERY_TICKS: u64 = 15;
    /// At most this many of the nearest enemy are checked each look.
    pub const MAX_CHECKS: usize = 8;
    /// Rounds a rifleman fires before looking again; a gunner's burst.
    pub const RIFLE_ROUNDS: u32 = 3;
    pub const GUNNER_ROUNDS: u32 = 9;
    /// Under fire, soldiers look for cover this close to them (m)...
    pub const COVER_SEEK_M: f32 = 15.0;
    /// ...and get this far behind it (m).
    pub const BEHIND_COVER_M: f32 = 0.9;
}

/// Eye height above the feet in each stance (m).
fn eye_height(stance: Stance) -> f32 {
    match stance {
        Stance::Standing => 1.6,
        Stance::Crouching => 1.1,
        Stance::Prone => 0.35,
    }
}

/// A soldier as the fire modes see them.
#[derive(QueryData)]
#[query_data(mutable)]
pub struct Rifleman {
    entity: Entity,
    soldier: &'static Soldier,
    side: &'static Side,
    life: &'static LifeState,
    transform: &'static Transform,
    velocity: &'static Velocity,
    stance: &'static mut Stance,
    fire: &'static mut FireControl,
    goal: &'static mut MoveGoal,
    goal_facing: &'static mut GoalFacing,
    activity: &'static mut Activity,
    suppression: &'static Suppression,
}

/// The player's soldier, as someone the enemy may spot.
#[derive(QueryData)]
pub struct PlayerBodyView {
    entity: Entity,
    side: &'static Side,
    life: &'static LifeState,
    transform: &'static Transform,
    stance: &'static Stance,
    velocity: &'static Velocity,
    fire: &'static FireControl,
}

/// What a looker knows about a possible target.
#[derive(Clone, Copy)]
struct Seen {
    entity: Entity,
    side: Side,
    at: [f32; 3],
    stance: Stance,
    moving: bool,
    fired_recently: bool,
}

/// A unit with a fire mode.
type ModeUnit<'a> = (
    Entity,
    &'a Unit,
    &'a Members,
    &'a FireMode,
    Option<&'a CurrentOrder>,
);

pub fn engage(
    clock: Res<SimClock>,
    mut rng: ResMut<SimRng>,
    map: Option<Res<ActiveMap>>,
    units: Query<ModeUnit>,
    mut soldiers: Query<Rifleman, (With<Soldier>, Without<PlayerControlled>)>,
    player: Query<PlayerBodyView, (With<Soldier>, With<PlayerControlled>)>,
) {
    let map = map.as_deref().map(|m| &m.0);
    // Seconds since a tick.
    let ago = |t: u64| clock.tick.saturating_sub(t) as f64 * clock.dt;
    let flash = |f: &FireControl| {
        f.fired_tick
            .is_some_and(|t| ago(t) <= tuning::MUZZLE_FLASH_S)
    };
    // Everyone who could be a target (the player too), once per tick.
    let mut people: Vec<Seen> = soldiers
        .iter()
        .filter(|p| !matches!(p.life, LifeState::Dead | LifeState::Incapacitated))
        .map(|p| Seen {
            entity: p.entity,
            side: *p.side,
            at: p.transform.position,
            stance: *p.stance,
            moving: p.velocity.horizontal_speed() > 0.3,
            fired_recently: flash(p.fire),
        })
        .collect();
    people.extend(
        player
            .iter()
            .filter(|p| !matches!(p.life, LifeState::Dead | LifeState::Incapacitated))
            .map(|p| Seen {
                entity: p.entity,
                side: *p.side,
                at: p.transform.position,
                stance: *p.stance,
                moving: p.velocity.horizontal_speed() > 0.3,
                fired_recently: flash(p.fire),
            }),
    );

    let mut order: Vec<(u32, Entity)> = units.iter().map(|u| (u.1.id, u.0)).collect();
    order.sort_unstable();
    for (_, unit_e) in order {
        let Ok((_, _, members, mode, current)) = units.get(unit_e) else {
            continue;
        };
        let current = current.and_then(|c| c.order);
        let on_fire_mission = matches!(current, Some(Order::FireAt { .. }));
        let moving = matches!(
            current,
            Some(Order::MoveTo { .. } | Order::Perimeter { .. } | Order::Line { .. })
        );
        // Fired on lately? Where from (the latest)?
        let mut threat: Option<(u64, [f32; 3])> = None;
        for m in &members.0 {
            if let Ok(s) = soldiers.get(*m)
                && let Some(t) = s.fire.under_fire_tick
                && ago(t) <= tuning::UNDER_FIRE_S
                && threat.is_none_or(|(best, _)| t > best)
            {
                threat = Some((t, s.fire.under_fire_from));
            }
        }
        let allowed = match *mode {
            FireMode::HoldFire => false,
            FireMode::ReturnFire => threat.is_some(),
            FireMode::Alert => true,
        };

        for m in &members.0 {
            let Ok(mut s) = soldiers.get_mut(*m) else {
                continue;
            };
            if matches!(*s.life, LifeState::Dead | LifeState::Incapacitated) {
                continue;
            }
            // Return fire: get down, and into cover if not on the move.
            if *mode == FireMode::ReturnFire
                && let Some((_, from)) = threat
                && !moving
                && s.goal.0.is_none()
            {
                take_cover(&mut s, from, map);
            }
            if on_fire_mission {
                continue;
            }
            // Each soldier looks on their own tick.
            if !(clock.tick + s.soldier.id as u64).is_multiple_of(tuning::LOOK_EVERY_TICKS) {
                continue;
            }
            if !allowed {
                stop_own_fire(&mut s);
                continue;
            }
            let eye = {
                let p = s.transform.position;
                [p[0], p[1] + eye_height(*s.stance), p[2]]
            };
            let target = nearest_seen(map, eye, *s.side, &people);
            match target {
                Some(t) => {
                    s.fire.target = Some(t);
                    s.fire.auto = true;
                    if s.fire.rounds_left == 0 {
                        let gunner = matches!(
                            s.soldier.role,
                            Role::LightMachineGunner | Role::MachineGunner
                        );
                        s.fire.rounds_left = if gunner {
                            tuning::GUNNER_ROUNDS
                        } else {
                            tuning::RIFLE_ROUNDS
                        };
                        s.fire.cooldown = s.fire.cooldown.max(rng.unit() * 0.5);
                        s.fire.out_of_ammo = false;
                    }
                }
                None => stop_own_fire(&mut s),
            }
        }
    }
}

/// Stop firing at a target the soldier chose themselves (not an ordered fire
/// mission).
fn stop_own_fire(s: &mut RiflemanItem) {
    if s.fire.auto {
        s.fire.target = None;
        s.fire.rounds_left = 0;
        s.fire.auto = false;
    }
}

/// The nearest enemy someone with eyes at `eye` can see and is in range.
fn nearest_seen(
    map: Option<&MapDef>,
    eye: [f32; 3],
    side: Side,
    people: &[Seen],
) -> Option<[f32; 3]> {
    let mut near: Vec<(f32, &Seen)> = people
        .iter()
        .filter(|p| p.side != side)
        .map(|p| (flat(eye, p.at), p))
        .filter(|(d, _)| *d <= tuning::ENGAGE_RANGE_M)
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.entity.cmp(&b.1.entity)));
    near.into_iter()
        .take(tuning::MAX_CHECKS)
        .find(|(d, p)| can_spot(map, eye, *d, p))
        .map(|(_, p)| {
            [
                p.at[0],
                p.at[1] + ballistics::body_height(p.stance) * 0.5,
                p.at[2],
            ]
        })
}

/// Can someone at `eye` spot `p`, `d` metres away?
fn can_spot(map: Option<&MapDef>, eye: [f32; 3], d: f32, p: &Seen) -> bool {
    let range = if p.fired_recently {
        tuning::SIGHT_MAX_M
    } else {
        let stance = match p.stance {
            Stance::Standing => tuning::STANDING,
            Stance::Crouching => tuning::CROUCHING,
            Stance::Prone => tuning::PRONE,
        };
        let moving = if p.moving { tuning::MOVING } else { 1.0 };
        let canopy = if map.is_some_and(|m| concealed(m, p.at)) {
            tuning::UNDER_CANOPY
        } else {
            1.0
        };
        tuning::SIGHT_MAX_M * stance * moving * canopy
    };
    if d > range.min(tuning::SIGHT_MAX_M) {
        return false;
    }
    let body = [
        p.at[0],
        p.at[1] + ballistics::body_height(p.stance) * 0.6,
        p.at[2],
    ];
    map.is_none_or(|m| clear_sight(m, eye, body))
}

/// Under fire: crouch (or lie down if badly suppressed), and if there's cover
/// close by, move behind it, away from `from`, facing the threat.
fn take_cover(s: &mut RiflemanItem, from: [f32; 3], map: Option<&MapDef>) {
    let want = if s.suppression.0 > 0.5 {
        Stance::Prone
    } else {
        Stance::Crouching
    };
    if *s.stance == Stance::Standing || want == Stance::Prone {
        *s.stance = want;
    }
    let here = s.transform.position;
    let Some(map) = map else { return };
    if covered(map, here, from) {
        return;
    }
    let spot = map
        .objects_within(here, tuning::COVER_SEEK_M)
        .into_iter()
        .filter(|(_, o)| {
            matches!(
                o.kind,
                ObjectKind::Boulder | ObjectKind::Tree | ObjectKind::Barricade
            )
        })
        .map(|(_, o)| {
            // Behind the object, on the far side from the shooter.
            let (dx, dz) = (o.position[0] - from[0], o.position[2] - from[2]);
            let len = (dx * dx + dz * dz).sqrt().max(0.01);
            let back = o.length_m.max(o.thickness_m) * 0.5 + tuning::BEHIND_COVER_M;
            [
                o.position[0] + dx / len * back,
                o.position[1],
                o.position[2] + dz / len * back,
            ]
        })
        .min_by(|a, b| flat(here, *a).total_cmp(&flat(here, *b)));
    if let Some(p) = spot {
        let (dx, dz) = (from[0] - p[0], from[2] - p[2]);
        s.goal.0 = Some(p);
        s.goal_facing.0 = Some(yaw_towards(dx, dz));
        *s.activity = Activity::Moving;
    }
}

/// Is a soldier at `here` already behind something from `from`? (An object
/// within a couple of metres, between them and the shooter.)
fn covered(map: &MapDef, here: [f32; 3], from: [f32; 3]) -> bool {
    let (tx, tz) = (from[0] - here[0], from[2] - here[2]);
    map.objects_within(here, 2.5).into_iter().any(|(_, o)| {
        let (ox, oz) = (o.position[0] - here[0], o.position[2] - here[2]);
        o.kind != ObjectKind::AmmoBox && ox * tx + oz * tz > 0.0
    })
}
