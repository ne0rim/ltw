//! Missions: work out a unit's objectives, then take them on one at a time.
//!
//!   no objectives yet   → make them from the mission kind (for an attack,
//!                         pick a covered form-up point to approach from)
//!   active objective    → done when its condition holds; otherwise, if the
//!                         AI finished the task anyway (e.g. assaulted but
//!                         enemy still fight on), it goes again after
//!                         `RETRY_AFTER_S` to regroup; a unit with no rifle
//!                         section still fighting doesn't attack again but
//!                         holds where it is
//!   none active         → start the next ready one as the unit's `Task`
//!   all done            → report the mission complete (once)
//!
//! Conditions read the world, so objectives complete the same way whoever
//! commands the unit: the enemy in the area are dead, the commander is in it.

use bevy_ecs::entity::Entity;
use bevy_ecs::query::{QueryData, With};
use bevy_ecs::system::{Commands, Query, Res, ResMut, SystemParam};

use crate::components::{
    Controller, Leader, LifeState, Members, Mission, MissionKind, ObjectiveKind, ObjectiveState,
    Plan, Side, Soldier, Task, TaskKind, TaskStage, Transform, Unit, UnitKind,
};
use crate::events::{SimEvent, SimEvents};
use crate::map::ActiveMap;
use crate::sim::SimClock;
use crate::tactics::choose_approach;

use super::geometry::{centre, distance};
use super::tuning;

/// A unit with a mission.
#[derive(QueryData)]
#[query_data(mutable)]
pub struct MissionUnit {
    entity: Entity,
    unit: &'static Unit,
    mission: &'static mut Mission,
    task: &'static mut Task,
    side: Option<&'static Side>,
    controller: Option<&'static Controller>,
    leader: Option<&'static Leader>,
}

/// A soldier, as the conditions see them.
type Body<'a> = (&'a Transform, &'a LifeState, Option<&'a Side>);

pub fn run_missions(
    mut commands: Commands,
    mut events: ResMut<SimEvents>,
    mut units: Query<MissionUnit>,
    world: MissionWorld,
) {
    let MissionWorld {
        members,
        kinds,
        soldiers,
        clock,
        map,
    } = world;
    let mut order: Vec<(u32, Entity)> = units.iter().map(|u| (u.unit.id, u.entity)).collect();
    order.sort_unstable();

    for (unit_id, e) in order {
        let Ok(mut u) = units.get_mut(e) else {
            continue;
        };
        let callsign = u.unit.callsign.clone();
        let side = u.side.copied().unwrap_or_default();
        let ai = u.controller.copied() == Some(Controller::Ai);
        let own = soldiers_of(e, &members, &kinds);
        let fighting = |s: &Body| !matches!(s.1, LifeState::Dead | LifeState::Incapacitated);

        // The commander, or anyone left standing if the commander is down.
        let commander = u
            .leader
            .and_then(|l| l.0)
            .filter(|l| soldiers.get(*l).is_ok_and(|s| fighting(&s)))
            .or_else(|| {
                own.iter()
                    .copied()
                    .find(|s| soldiers.get(*s).is_ok_and(|s| fighting(&s)))
            })
            .and_then(|s| soldiers.get(s).ok())
            .map(|s| s.0.position);
        let here = centre(
            own.iter()
                .filter_map(|s| soldiers.get(*s).ok())
                .filter(|s| fighting(s))
                .map(|s| s.0.position),
        );

        // First time: work out the objectives.
        if u.mission.objectives.is_empty() {
            let approach = match (&u.mission.kind, here) {
                (MissionKind::AttackArea { area }, Some(from)) => {
                    // The enemy known to be in and around the area watch it.
                    let watching: Vec<[f32; 3]> = soldiers
                        .iter()
                        .filter(|s| fighting(s) && s.2.copied().unwrap_or_default() != side)
                        .map(|s| s.0.position)
                        .filter(|p| distance(*p, area.centre) <= area.radius * 1.5)
                        .collect();
                    choose_approach(map.as_deref().map(|m| &m.0), from, area, &watching)
                        .map(|a| (a.form_up, a.facing, a.route))
                }
                _ => None,
            };
            u.mission.make_objectives(approach);
        }

        let area = u.mission.area().clone();
        let enemy_in_area = soldiers.iter().any(|s| {
            fighting(&s) && s.2.copied().unwrap_or_default() != side && area.contains(s.0.position)
        });
        let commander_in_area = commander.is_some_and(|p| area.contains(p));

        // Is the active objective done?
        if let Some(i) = u.mission.active() {
            let kind = u.mission.objectives[i].kind;
            let task = u.mission.task_for(kind);
            let stage = match u.task.0 {
                Some((k, s)) if k == task => Some(s),
                _ => None,
            };
            let done = match kind {
                ObjectiveKind::Approach { position, .. } => {
                    stage == Some(TaskStage::Done)
                        || (!ai
                            && commander
                                .is_some_and(|p| distance(p, position) <= tuning::APPROACH_REACHED))
                }
                ObjectiveKind::Clear => !enemy_in_area,
                ObjectiveKind::Capture => commander_in_area && !enemy_in_area,
                ObjectiveKind::Occupy => {
                    matches!(stage, Some(TaskStage::InPosition | TaskStage::Done))
                        || (!ai && commander_in_area)
                }
                ObjectiveKind::Hold => false,
            };
            if done {
                u.mission.objectives[i].state = ObjectiveState::Done;
                events.push(SimEvent::ObjectiveComplete {
                    unit_id,
                    callsign: callsign.clone(),
                    objective: u.mission.objectives[i].name.clone(),
                });
            } else {
                if stage == Some(TaskStage::Done) {
                    // The task ran its course but the objective isn't met
                    // (enemy still in the area).
                    if !can_assault(e, &members, &kinds, &soldiers) {
                        // Nobody left to attack with: hold where we are.
                        if let Some(position) = here {
                            *u.task = Task::new(TaskKind::Hold { position });
                            commands.entity(e).remove::<Plan>();
                        }
                    } else {
                        match u.mission.retry_tick {
                            // Regroup first, then go again with a fresh plan.
                            None => {
                                let wait = (tuning::RETRY_AFTER_S / clock.dt.max(1e-6)) as u64;
                                u.mission.retry_tick = Some(clock.tick + wait);
                            }
                            Some(t) if clock.tick >= t => {
                                u.mission.retry_tick = None;
                                *u.task = Task::new(task);
                                commands.entity(e).remove::<Plan>();
                            }
                            Some(_) => {}
                        }
                    }
                }
                continue;
            }
        }

        // Start the next one, or report the mission complete.
        match u.mission.next_ready() {
            Some(i) => {
                let objective = &mut u.mission.objectives[i];
                objective.state = ObjectiveState::Active;
                let (kind, name) = (objective.kind, objective.name.clone());
                let task = u.mission.task_for(kind);
                // Already doing it (e.g. occupy → hold): carry on, same plan.
                if u.task.kind() != Some(task) {
                    *u.task = Task::new(task);
                    commands.entity(e).remove::<Plan>();
                }
                events.push(SimEvent::ObjectiveStarted {
                    unit_id,
                    callsign,
                    objective: name,
                });
            }
            None if u.mission.is_complete() && !u.mission.reported_complete => {
                u.mission.reported_complete = true;
                events.push(SimEvent::MissionComplete {
                    unit_id,
                    callsign,
                    mission: u.mission.briefing.clone(),
                });
            }
            None => {}
        }
    }
}

/// What the mission system reads about the world, grouped to keep the
/// system's parameter list short.
#[derive(SystemParam)]
pub struct MissionWorld<'w, 's> {
    members: Query<'w, 's, &'static Members>,
    kinds: Query<'w, 's, &'static Unit>,
    soldiers: Query<'w, 's, Body<'static>, With<Soldier>>,
    clock: Res<'w, SimClock>,
    map: Option<Res<'w, ActiveMap>>,
}

/// Does the unit still have a rifle section with someone fighting in it?
/// (The HQ alone doesn't assault.)
fn can_assault(
    unit: Entity,
    members: &Query<&Members>,
    kinds: &Query<&Unit>,
    soldiers: &Query<Body, With<Soldier>>,
) -> bool {
    members.get(unit).is_ok_and(|m| {
        m.0.iter().any(|child| {
            kinds
                .get(*child)
                .is_ok_and(|u| u.kind == UnitKind::RifleSection)
                && members.get(*child).is_ok_and(|sm| {
                    sm.0.iter()
                        .any(|s| soldiers.get(*s).is_ok_and(|b| b.1.fighting()))
                })
        })
    })
}

/// Every soldier in a unit and the units below it.
fn soldiers_of(top: Entity, members: &Query<&Members>, kinds: &Query<&Unit>) -> Vec<Entity> {
    let mut out = Vec::new();
    let mut stack = vec![top];
    while let Some(e) = stack.pop() {
        for m in members.get(e).map(|m| m.0.as_slice()).unwrap_or(&[]) {
            if kinds.contains(*m) {
                stack.push(*m);
            } else {
                out.push(*m);
            }
        }
    }
    out
}
