//! AI units without sub-units (sections, platoon HQ): carry out the task by
//! giving themselves orders.
//!
//!   New      → order the move the task needs                    → Moving
//!   Moving   → arrived (the move order cleared):
//!                SupportByFire             → order a fire mission → Firing
//!                Defend, Hold, Perimeter,
//!                Occupy                    →                      → InPosition
//!                Attack, MoveTo, Withdraw  →                      → Done
//!                Patrol                    → next waypoint        → New
//!   Firing   → fire mission finished → fire again while anyone has ammo
//!
//! A unit handed to the AI while it still had the player's orders
//! (`FinishingOrders`) carries them out first: its task waits until its
//! current order and queue are done.
//!
//! "The move the task needs" is a formation move (`Order::MoveTo`) for most
//! tasks, a perimeter (`Order::Perimeter`, everyone facing outward) for Hold
//! and Perimeter, and a crouched line (`Order::Line`) for Occupy.

use std::f32::consts::TAU;

use bevy_ecs::entity::Entity;
use bevy_ecs::query::{Has, QueryData};
use bevy_ecs::system::{Commands, Query, ResMut};

use crate::components::{
    Controller, CurrentOrder, FinishingOrders, FireControl, FireMode, Formation, Issuer, LifeState,
    Members, Order, OrderQueue, Task, TaskKind, TaskStage, Transform, Unit, UnitKind,
};
use crate::formation::{FormationShape, Spacing};
use crate::systems::orders::{OrderRequest, PendingOrders, When};

use super::geometry::{centre, direction, facing};
use super::tuning;

/// An AI unit carrying out a task itself.
#[derive(QueryData)]
#[query_data(mutable)]
pub struct TaskedUnit {
    entity: Entity,
    unit: &'static Unit,
    controller: &'static Controller,
    members: &'static Members,
    current: &'static CurrentOrder,
    queue: Option<&'static OrderQueue>,
    finishing: Has<FinishingOrders>,
    task: &'static mut Task,
    formation: Option<&'static Formation>,
    fire_mode: Option<&'static FireMode>,
}

pub fn command_sections(
    mut commands: Commands,
    mut pending: ResMut<PendingOrders>,
    mut units: Query<TaskedUnit>,
    soldiers: Query<&Transform>,
    fire: Query<(&FireControl, &LifeState)>,
) {
    let mut order: Vec<(u32, Entity)> = units
        .iter()
        .filter(|u| *u.controller == Controller::Ai && u.unit.kind != UnitKind::Platoon)
        .filter(|u| u.task.0.is_some())
        .map(|u| (u.unit.id, u.entity))
        .collect();
    order.sort_unstable();

    for (id, e) in order {
        let Ok(mut u) = units.get_mut(e) else {
            continue;
        };
        let Some((kind, stage)) = u.task.0 else {
            continue;
        };
        // Still carrying out the player's orders (one may be on its way from
        // the queue): the task waits.
        if u.finishing {
            let waiting = pending.0.iter().any(|r| r.units.contains(&id));
            if u.current.order.is_some() || u.queue.is_some_and(|q| !q.0.is_empty()) || waiting {
                continue;
            }
            commands.entity(e).remove::<FinishingOrders>();
        }
        // Nobody left standing: the task is over; no more orders.
        let fighting = |m: &Entity| fire.get(*m).is_ok_and(|(_, life)| life.fighting());
        if !u.members.0.iter().any(fighting) {
            if stage != TaskStage::Done {
                u.task.set_stage(TaskStage::Done);
            }
            continue;
        }
        let here = centre(
            u.members
                .0
                .iter()
                .filter_map(|m| soldiers.get(*m).ok())
                .map(|t| t.position),
        );
        let mut issue = |o: Order| {
            pending.0.push(OrderRequest {
                units: vec![id],
                order: o,
                issuer: Issuer::Ai,
                when: When::Now,
            })
        };

        match stage {
            TaskStage::New => {
                // Shake out into the formation the task calls for first.
                let wanted = formation_for(kind);
                if u.formation.is_some_and(|f| *f != wanted) {
                    issue(Order::SetFormation {
                        shape: wanted.shape,
                        spacing: wanted.spacing,
                    });
                }
                let mode = fire_mode_for(kind);
                if u.fire_mode.is_some_and(|m| *m != mode) {
                    issue(Order::SetFireMode { mode });
                }
                issue(move_order(kind, here));
                u.task.set_stage(TaskStage::Moving);
            }
            TaskStage::Moving if u.current.order.is_none() => match kind {
                TaskKind::SupportByFire { target, .. } => {
                    issue(Order::FireAt { target });
                    u.task.set_stage(TaskStage::Firing);
                }
                TaskKind::Defend { .. }
                | TaskKind::Hold { .. }
                | TaskKind::Perimeter { .. }
                | TaskKind::Occupy { .. } => u.task.set_stage(TaskStage::InPosition),
                TaskKind::Attack { .. } | TaskKind::MoveTo { .. } | TaskKind::Withdraw { .. } => {
                    u.task.set_stage(TaskStage::Done)
                }
                TaskKind::Advance { route, leg, facing } => {
                    // On to the next waypoint, or there.
                    if (leg as usize) + 1 < route.len() {
                        *u.task = Task::new(TaskKind::Advance {
                            route,
                            leg: leg + 1,
                            facing,
                        });
                    } else {
                        u.task.set_stage(TaskStage::Done);
                    }
                }
                TaskKind::Patrol { route, leg } => {
                    // On to the next waypoint (looping), issued next tick.
                    let next = ((leg as usize + 1) % route.len().max(1)) as u8;
                    *u.task = Task::new(TaskKind::Patrol { route, leg: next });
                }
            },
            TaskStage::Firing if u.current.order.is_none() => {
                // Keep suppressing while anyone still standing has rounds.
                let any_ammo = u.members.0.iter().any(|m| {
                    fire.get(*m)
                        .is_ok_and(|(f, life)| life.fighting() && !f.out_of_ammo)
                });
                if let (true, TaskKind::SupportByFire { target, .. }) = (any_ammo, kind) {
                    issue(Order::FireAt { target });
                } else {
                    u.task.set_stage(TaskStage::InPosition);
                }
            }
            _ => {}
        }
    }
}

/// The move that starts a task, given where the unit is now.
/// The formation a section moves in for a task: an extended line when it
/// expects to fight on arrival, an open arrowhead otherwise. The line is in
/// close order so it fits the platoon's section spacing (`SECTION_SPACING`).
fn formation_for(kind: TaskKind) -> Formation {
    match kind {
        TaskKind::Attack { .. } | TaskKind::SupportByFire { .. } | TaskKind::Defend { .. } => {
            Formation {
                shape: FormationShape::ExtendedLine,
                spacing: Spacing::Close,
            }
        }
        // Along a covered route: a file keeps everyone in the cover.
        TaskKind::Advance { .. } => Formation {
            shape: FormationShape::File,
            spacing: Spacing::Open,
        },
        _ => Formation {
            shape: FormationShape::Arrowhead,
            spacing: Spacing::Open,
        },
    }
}

/// The fire mode an AI section takes for a task: ready to shoot at anything
/// seen when it's there to fight (attacking, defending, holding ground),
/// returning fire only while it moves.
fn fire_mode_for(kind: TaskKind) -> FireMode {
    match kind {
        TaskKind::Attack { .. }
        | TaskKind::Defend { .. }
        | TaskKind::Hold { .. }
        | TaskKind::Perimeter { .. }
        | TaskKind::Occupy { .. }
        | TaskKind::SupportByFire { .. } => FireMode::Alert,
        TaskKind::MoveTo { .. }
        | TaskKind::Patrol { .. }
        | TaskKind::Withdraw { .. }
        | TaskKind::Advance { .. } => FireMode::ReturnFire,
    }
}

fn move_order(kind: TaskKind, here: Option<[f32; 3]>) -> Order {
    let walk = |target: [f32; 3], facing: f32| Order::MoveTo { target, facing };
    let toward = |to: [f32; 3]| facing(direction(here.unwrap_or(to), to));
    match kind {
        TaskKind::Attack { objective } => walk(objective, toward(objective)),
        TaskKind::SupportByFire { position, target } => {
            walk(position, facing(direction(position, target)))
        }
        TaskKind::Defend { position, facing }
        | TaskKind::MoveTo { position, facing }
        | TaskKind::Withdraw { position, facing } => walk(position, facing),
        TaskKind::Patrol { route, leg } => {
            let to = route.get(leg as usize);
            walk(to, toward(to))
        }
        TaskKind::Advance { route, leg, facing } => {
            let to = route.get(leg as usize);
            let last = leg as usize + 1 >= route.len();
            walk(to, if last { facing } else { toward(to) })
        }
        TaskKind::Occupy { from, to, facing } => Order::Line {
            from,
            to,
            facing,
            crouch: true,
        },
        TaskKind::Hold { position } => Order::Perimeter {
            centre: position,
            radius: tuning::SECTION_HOLD_RADIUS,
            start: 0.0,
            sweep: TAU,
        },
        TaskKind::Perimeter {
            centre,
            radius,
            start,
            sweep,
        } => Order::Perimeter {
            centre,
            radius,
            start,
            sweep,
        },
    }
}
