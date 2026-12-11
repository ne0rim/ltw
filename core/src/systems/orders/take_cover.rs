//! Taking cover: the `Order::TakeCover` order, and the drill every unit on
//! the move follows when it comes under fire.
//!
//! **The order.** Each soldier gets behind the nearest cover from the threat
//! (`tactics::cover`): a tree trunk, a rock or sandbags, crouched or prone,
//! facing the enemy. No two soldiers take the same spot. Anyone with no
//! cover within `ORDER_SEARCH_M` drops where they are. The order ends when
//! everyone is there; the unit then stays in cover until ordered on.
//!
//! **Under fire on the move.** A unit walking somewhere (`MoveTo`,
//! `Perimeter`, `Line`) that has a round come close breaks off and takes
//! cover from where it came from (searching `HALT_SEARCH_M`, closer than for
//! the order: they grab what's at hand). It keeps its order, so it can carry
//! on once the firing dies down: when no round has come close for
//! `QUIET_S`, or after `MAX_IN_COVER_S` whatever happens (so an advance
//! isn't stopped for good by one rifleman). After carrying on, a unit pushes
//! on for at least `PUSH_ON_S` before it goes to ground again: fire and
//! movement in bounds, not a crawl. A new order is also given
//! `PUSH_ON_S` before the unit will break it off.
//!
//! While it's in cover its soldiers shoot back as its fire mode allows
//! (`systems::engage`), and the AI commanding it waits, since its order isn't
//! finished.

use bevy_ecs::entity::Entity;
use bevy_ecs::system::{Query, Res, ResMut};

use crate::components::{Activity, Controller, Issuer, Order, Stance, yaw_towards};
use crate::events::{SimEvent, SimEvents};
use crate::map::{ActiveMap, MapDef};
use crate::sim::SimClock;
use crate::tactics::cover::find_cover;

use super::apply::{OrderRequest, PendingOrders, Recipient, When};
use super::queries::{AiSoldiers, OrderedSoldierItem, OrderedUnit};

/// Tuning for taking cover. They'll move into data files later.
pub mod tuning {
    /// On a take-cover order, soldiers look for cover this far away (m).
    pub const ORDER_SEARCH_M: f32 = 30.0;
    /// Caught on the move, soldiers grab cover this close (m).
    pub const HALT_SEARCH_M: f32 = 18.0;
    /// A unit in cover carries on with its move after this long without
    /// rounds coming close (s)...
    pub const QUIET_S: f64 = 8.0;
    /// ...or after this long in cover, whatever happens (s).
    pub const MAX_IN_COVER_S: f64 = 40.0;
    /// After a new order, or carrying on, a unit keeps going this long before
    /// fire makes it take cover again (s).
    pub const PUSH_ON_S: f64 = 6.0;
    /// A threat given as a point on the ground (the take-cover order) is
    /// taken to be an enemy's eyes this high above it (m).
    pub const THREAT_EYE_M: f32 = 1.4;
    /// Soldiers this suppressed go prone in cover, whatever the cover.
    pub const PRONE_WHEN_SUPPRESSED: f32 = 0.5;
}

/// Give every soldier of the units a spot in cover from `threat` (a point on
/// the ground where the enemy is).
pub fn assign(
    units: &[Recipient],
    threat: [f32; 3],
    map: Option<&MapDef>,
    soldiers: &mut AiSoldiers,
) {
    let ground = map.map_or(threat[1], |m| m.height_at(threat[0], threat[2]));
    let eye = [threat[0], ground + tuning::THREAT_EYE_M, threat[2]];
    let members: Vec<Entity> = units
        .iter()
        .flat_map(|u| u.members.iter().copied())
        .collect();
    send_to_cover(&members, eye, tuning::ORDER_SEARCH_M, map, soldiers);
}

/// Send soldiers into cover from a threat whose eyes (or muzzle) are at
/// `threat`. Returns (soldiers who found cover, soldiers sent).
fn send_to_cover(
    members: &[Entity],
    threat: [f32; 3],
    radius: f32,
    map: Option<&MapDef>,
    soldiers: &mut AiSoldiers,
) -> (u32, u32) {
    let mut taken: Vec<[f32; 3]> = Vec::new();
    let (mut covered, mut sent) = (0, 0);
    for m in members {
        let Ok(mut s) = soldiers.get_mut(*m) else {
            continue;
        };
        if !s.life.fighting() {
            continue;
        }
        sent += 1;
        let here = s.transform.position;
        let spot = map.and_then(|map| find_cover(map, here, threat, radius, &taken));
        let (dx, dz) = (threat[0] - here[0], threat[2] - here[2]);
        match spot {
            Some(spot) => {
                taken.push(spot.at);
                covered += 1;
                s.goal.0 = Some(spot.at);
                s.goal_facing.0 = Some(spot.facing);
                set_stance(&mut s, spot.stance);
                *s.activity = Activity::Moving;
            }
            None => {
                // Nothing near: get down right here.
                s.goal.0 = None;
                s.goal_facing.0 = Some(yaw_towards(dx, dz));
                set_stance(&mut s, Stance::Prone);
                *s.activity = Activity::Idle;
            }
        }
        // Ordered fire missions stop; the fire mode decides who shoots back.
        if !s.fire.auto {
            s.fire.target = None;
        }
    }
    (covered, sent)
}

/// Get down to `stance`, or lower if badly suppressed.
fn set_stance(s: &mut OrderedSoldierItem, stance: Stance) {
    let pinned = s
        .suppression
        .is_some_and(|p| p.0 > tuning::PRONE_WHEN_SUPPRESSED);
    *s.stance = if pinned { Stance::Prone } else { stance };
}

/// Units on the move take cover when fired on, and carry on when it's quiet.
pub fn react_to_fire(
    clock: Res<SimClock>,
    map: Option<Res<ActiveMap>>,
    mut pending: ResMut<PendingOrders>,
    mut events: ResMut<SimEvents>,
    mut units: Query<OrderedUnit>,
    mut soldiers: AiSoldiers,
) {
    let map = map.as_deref().map(|m| &m.0);
    let since = |t: u64| clock.tick.saturating_sub(t) as f64 * clock.dt;

    let mut order: Vec<(u32, Entity)> = units.iter().map(|u| (u.unit.id, u.entity)).collect();
    order.sort_unstable();
    for (id, e) in order {
        let Ok(mut u) = units.get_mut(e) else {
            continue;
        };
        let Some(current) = u.current.order.filter(Order::halts_under_fire) else {
            continue;
        };
        // The latest round to come close to any of its soldiers.
        let threat = u
            .members
            .0
            .iter()
            .filter_map(|m| soldiers.get(*m).ok())
            .filter_map(|s| s.fire.under_fire_tick.map(|t| (t, s.fire.under_fire_from)))
            .max_by_key(|(t, _)| *t);

        match u.current.in_cover_since {
            None => {
                // Fired on since the unit set off (and it has pushed on long
                // enough)?
                let Some((t, from)) = threat else { continue };
                if t <= u.current.given_tick || since(u.current.given_tick) < tuning::PUSH_ON_S {
                    continue;
                }
                let members = u.members.0.clone();
                let (in_cover, sent) =
                    send_to_cover(&members, from, tuning::HALT_SEARCH_M, map, &mut soldiers);
                if sent == 0 {
                    continue;
                }
                u.current.in_cover_since = Some(clock.tick);
                events.push(SimEvent::TakingCover {
                    unit_id: id,
                    callsign: u.unit.callsign.clone(),
                    in_cover,
                    soldiers: sent,
                });
            }
            Some(went_to_ground) => {
                let quiet = threat.is_none_or(|(t, _)| since(t) >= tuning::QUIET_S);
                let too_long = since(went_to_ground) >= tuning::MAX_IN_COVER_S;
                if !(quiet || too_long) {
                    continue;
                }
                // Carry on: give the same order again (keeping the queue), as
                // whoever controls the unit.
                u.current.in_cover_since = None;
                let issuer = match *u.controller {
                    Controller::Player => Issuer::Player,
                    Controller::Ai => Issuer::Ai,
                    Controller::Script => Issuer::Script,
                };
                pending.0.push(OrderRequest {
                    units: vec![id],
                    order: current,
                    issuer,
                    when: When::FromQueue,
                });
                events.push(SimEvent::MovingOn {
                    unit_id: id,
                    callsign: u.unit.callsign.clone(),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::components::{FireControl, Order, Stance, UnitKind};
    use crate::events::SimEvent;
    use crate::map::{MapDef, MapObject, ObjectKind};
    use crate::sim::{Sim, SimConfig};
    use crate::tactics::cover::is_covered;

    fn run(sim: &mut Sim, seconds: f64) -> Vec<SimEvent> {
        let mut events = Vec::new();
        for _ in 0..(seconds * sim.config.tick_rate_hz) as u32 {
            sim.step();
            events.extend(sim.drain_events());
        }
        events
    }

    /// Flat ground with a wood of thick trees (every 7 m) starting 15 m
    /// north of the player's platoon, which stands at the origin facing
    /// north.
    fn wooded() -> (Sim, u32) {
        let objects = (0..15 * 12)
            .map(|i| MapObject {
                kind: ObjectKind::Tree,
                position: [
                    -52.0 + (i % 15) as f32 * 7.0,
                    0.0,
                    -15.0 - (i / 15) as f32 * 7.0,
                ],
                length_m: 0.7,
                thickness_m: 0.7,
                height_m: 12.0,
                canopy_m: 3.0,
                ..Default::default()
            })
            .collect();
        let mut sim = Sim::new(SimConfig::default());
        sim.start_map_def(MapDef {
            id: "woods".into(),
            name: "woods".into(),
            size_m: 600.0,
            terrain: None,
            objects,
            forces: Vec::new(),
            heights: None,
            index: None,
            ground: None,
            cover: None,
        });
        sim.spawn_platoon([0.0, 0.0, 0.0], 0.0);
        let section = sim
            .units()
            .into_iter()
            .find(|u| u.kind == UnitKind::RifleSection)
            .unwrap()
            .id;
        (sim, section)
    }

    #[test]
    fn take_cover_puts_every_soldier_behind_a_tree() {
        let (mut sim, section) = wooded();
        let threat = [0.0, 0.0, -250.0];
        sim.player_order(&[section], Order::TakeCover { threat }, false);
        let events = run(&mut sim, 20.0);
        assert!(
            events.iter().any(
                |e| matches!(e, SimEvent::UnitInPosition { unit_id, .. } if *unit_id == section)
            ),
            "never got into cover"
        );
        let map = sim.map().unwrap().clone();
        let eye = [threat[0], 1.4, threat[2]];
        for s in sim.soldiers().iter().filter(|s| s.unit_id == section) {
            assert_eq!(s.stance, Stance::Crouching, "soldier {}", s.id);
            assert!(
                is_covered(&map, s.position, s.stance, eye),
                "soldier {} in the open at {:?}",
                s.id,
                s.position
            );
        }
        // One soldier per tree.
        let spots: Vec<[f32; 3]> = sim
            .soldiers()
            .iter()
            .filter(|s| s.unit_id == section)
            .map(|s| s.position)
            .collect();
        for (i, a) in spots.iter().enumerate() {
            for b in &spots[i + 1..] {
                assert!(crate::tactics::ground::flat(*a, *b) > 0.9);
            }
        }
    }

    #[test]
    fn a_unit_fired_on_while_moving_takes_cover_then_carries_on() {
        let (mut sim, section) = wooded();
        let target = [0.0, 0.0, -80.0];
        sim.player_order(
            &[section],
            Order::MoveTo {
                target,
                facing: 0.0,
            },
            false,
        );
        run(&mut sim, 7.0);

        // A round cracks past one of them, from the north.
        let shooter = [0.0, 1.4, -300.0];
        let tick = sim.clock().tick;
        let soldier = sim
            .soldiers()
            .into_iter()
            .find(|s| s.unit_id == section)
            .unwrap();
        let e = sim.soldier_entity(soldier.id).unwrap();
        let mut f = *sim.world().get::<FireControl>(e).unwrap();
        f.under_fire_tick = Some(tick);
        f.under_fire_from = shooter;
        sim.world_mut().entity_mut(e).insert(f);

        let events = run(&mut sim, 1.0);
        assert!(
            events.iter().any(
                |e| matches!(e, SimEvent::TakingCover { unit_id, in_cover, .. }
                if *unit_id == section && *in_cover > 0)
            ),
            "didn't take cover: {events:?}"
        );
        let unit = sim.units().into_iter().find(|u| u.id == section).unwrap();
        assert!(
            matches!(unit.order, Some(Order::MoveTo { .. })),
            "the move was dropped"
        );
        assert_eq!(unit.status, "taking cover");

        // Still in cover a few seconds on: not "in position" yet.
        let events = run(&mut sim, 5.0);
        assert!(
            !events.iter().any(
                |e| matches!(e, SimEvent::UnitInPosition { unit_id, .. } if *unit_id == section)
            )
        );
        let map = sim.map().unwrap().clone();
        let section_soldiers: Vec<_> = sim
            .soldiers()
            .into_iter()
            .filter(|s| s.unit_id == section)
            .collect();
        let covered = section_soldiers
            .iter()
            .filter(|s| is_covered(&map, s.position, s.stance, shooter))
            .count();
        assert!(covered >= 8, "only {covered} in cover");

        // Quiet: they carry on and get there.
        let events = run(&mut sim, 60.0);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, SimEvent::MovingOn { unit_id, .. } if *unit_id == section))
        );
        assert!(
            events.iter().any(
                |e| matches!(e, SimEvent::UnitInPosition { unit_id, .. } if *unit_id == section)
            )
        );
    }

    #[test]
    fn a_new_move_is_not_broken_off_straight_away() {
        let (mut sim, section) = wooded();
        let shooter = [0.0, 1.4, -300.0];
        // Under fire just before the order is given.
        let soldier = sim
            .soldiers()
            .into_iter()
            .find(|s| s.unit_id == section)
            .unwrap();
        let e = sim.soldier_entity(soldier.id).unwrap();
        let mut f = *sim.world().get::<FireControl>(e).unwrap();
        f.under_fire_tick = Some(sim.clock().tick);
        f.under_fire_from = shooter;
        sim.world_mut().entity_mut(e).insert(f);
        run(&mut sim, 0.2);

        sim.player_order(
            &[section],
            Order::MoveTo {
                target: [0.0, 0.0, 60.0],
                facing: 0.0,
            },
            false,
        );
        let events = run(&mut sim, 10.0);
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, SimEvent::TakingCover { .. }))
        );
    }
}
