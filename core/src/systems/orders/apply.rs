//! Turning queued orders into work for each order type.

use bevy_ecs::entity::Entity;
use bevy_ecs::resource::Resource;
use bevy_ecs::system::{Query, Res, ResMut};

use crate::components::{
    Controller, CurrentOrder, Formation, Issuer, MAX_QUEUED, Order, WeaponState,
};
use crate::events::{SimEvent, SimEvents};
use crate::map::ActiveMap;
use crate::rng::SimRng;
use crate::sim::SimClock;

use super::queries::{AiSoldiers, OrderedUnit};
use super::{fire_at, move_to, take_cover};

/// When an order should start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum When {
    /// Now: replaces the current order and clears the queue.
    #[default]
    Now,
    /// After the current order and anything already queued (Shift).
    Queued,
    /// Now, as the next order from the unit's own queue (keeps the rest).
    FromQueue,
}

/// An order for some units, and who gave it.
#[derive(Debug, Clone)]
pub struct OrderRequest {
    pub units: Vec<u32>,
    pub order: Order,
    pub issuer: Issuer,
    pub when: When,
}

/// Orders waiting to be applied (from the client, the AI or a script).
#[derive(Resource, Debug, Default)]
pub struct PendingOrders(pub Vec<OrderRequest>);

/// A unit that has been given an order.
pub struct Recipient {
    pub entity: Entity,
    pub id: u32,
    pub callsign: String,
    pub members: Vec<Entity>,
    /// The unit's formation (members are placed from it when it moves).
    pub formation: Formation,
}

/// Hand each queued order to its order type, record it on the units, and
/// acknowledge it.
#[allow(clippy::too_many_arguments)]
pub fn apply_orders(
    clock: Res<SimClock>,
    map: Option<Res<ActiveMap>>,
    mut pending: ResMut<PendingOrders>,
    mut rng: ResMut<SimRng>,
    mut events: ResMut<SimEvents>,
    mut units: Query<OrderedUnit>,
    mut soldiers: AiSoldiers,
    weapons: Query<&WeaponState>,
) {
    for OrderRequest {
        units: unit_ids,
        order,
        issuer,
        when,
    } in std::mem::take(&mut pending.0)
    {
        // Orders go to sections and HQs (not the platoon itself), and only
        // from whoever controls the unit: the player can't command the enemy,
        // and the AI can't command the player's units.
        let recipients: Vec<Recipient> = units
            .iter()
            .filter(|u| {
                unit_ids.contains(&u.unit.id)
                    && u.unit.kind.accepts(order.name())
                    && issuer.may_command(*u.controller)
                    // Nobody left to carry it out (or the player alone, who
                    // moves themselves).
                    && u.members
                        .0
                        .iter()
                        .any(|m| soldiers.get(*m).is_ok_and(|s| s.life.fighting()))
            })
            .map(|u| Recipient {
                entity: u.entity,
                id: u.unit.id,
                callsign: u.unit.callsign.clone(),
                members: u.members.0.clone(),
                formation: *u.formation,
            })
            .collect();
        if recipients.is_empty() {
            continue;
        }

        // Queued: units already busy (or with orders waiting) take it later;
        // idle ones start it now. An order for now clears the queue.
        let mut now = Vec::new();
        for r in recipients {
            let Ok(mut u) = units.get_mut(r.entity) else {
                continue;
            };
            let busy = u.current.order.is_some() || !u.queue.0.is_empty();
            match when {
                When::Queued if busy => {
                    if u.queue.0.len() < MAX_QUEUED {
                        u.queue.0.push(order);
                        events.push(SimEvent::OrderQueued {
                            unit_id: r.id,
                            callsign: r.callsign.clone(),
                            order: order.name(),
                            place: u.queue.0.len() as u32,
                        });
                    }
                    continue;
                }
                When::Now => u.queue.0.clear(),
                When::Queued | When::FromQueue => {}
            }
            now.push(r);
        }
        let recipients = now;
        if recipients.is_empty() {
            continue;
        }

        if let Order::SetFireMode { mode } = order {
            for r in &recipients {
                if let Ok(mut u) = units.get_mut(r.entity) {
                    *u.fire_mode = mode;
                }
                events.push(SimEvent::OrderAcknowledged {
                    unit_id: r.id,
                    callsign: r.callsign.clone(),
                    order: "fire_mode",
                });
            }
            continue;
        }
        if let Order::SetFormation { shape, spacing } = order {
            set_formation(
                &recipients,
                Formation { shape, spacing },
                &mut units,
                &mut soldiers,
                &mut events,
            );
            continue;
        }

        match order {
            Order::SetFormation { .. } | Order::SetFireMode { .. } => {}
            Order::MoveTo { target, facing } => {
                move_to::assign(&recipients, target, facing, &mut soldiers)
            }
            Order::Perimeter {
                centre,
                radius,
                start,
                sweep,
            } => {
                move_to::assign_perimeter(&recipients, centre, radius, start, sweep, &mut soldiers)
            }
            Order::Line {
                from,
                to,
                facing,
                crouch,
            } => move_to::assign_line(&recipients, from, to, facing, crouch, &mut soldiers),
            Order::FireAt { target } => {
                fire_at::assign(&recipients, target, &mut rng, &mut soldiers, &weapons)
            }
            Order::TakeCover { threat } => take_cover::assign(
                &recipients,
                threat,
                map.as_deref().map(|m| &m.0),
                &mut soldiers,
            ),
        }

        for r in &recipients {
            if let Ok(mut u) = units.get_mut(r.entity) {
                *u.current = CurrentOrder::new(order, clock.tick);
            }
            events.push(SimEvent::OrderAcknowledged {
                unit_id: r.id,
                callsign: r.callsign.clone(),
                order: order.name(),
            });
        }
    }
}

/// Change units' formation. A unit on the move re-forms toward the same
/// destination; a halted unit re-forms where it stands (as a short move, so it
/// reports in position); a unit doing anything else (firing, holding a line)
/// just keeps the formation for its next move.
fn set_formation(
    recipients: &[Recipient],
    formation: Formation,
    units: &mut Query<OrderedUnit>,
    soldiers: &mut AiSoldiers,
    events: &mut SimEvents,
) {
    for r in recipients {
        let Ok(mut u) = units.get_mut(r.entity) else {
            continue;
        };
        *u.formation = formation;
        let current = u.current.order;
        let one = [Recipient {
            entity: r.entity,
            id: r.id,
            callsign: r.callsign.clone(),
            members: r.members.clone(),
            formation,
        }];
        match current {
            Some(Order::MoveTo { target, facing }) => {
                move_to::assign(&one, target, facing, soldiers);
            }
            None => {
                // Re-form round the unit's centre, facing the way its first
                // AI soldier (normally the commander) faces.
                if let Some((centre, facing)) = move_to::centre_and_facing(&r.members, soldiers) {
                    move_to::assign(&one, centre, facing, soldiers);
                    u.current.order = Some(Order::MoveTo {
                        target: centre,
                        facing,
                    });
                    u.current.arrived_reported = false;
                }
            }
            Some(_) => {}
        }
        events.push(SimEvent::OrderAcknowledged {
            unit_id: r.id,
            callsign: r.callsign.clone(),
            order: "formation",
        });
    }
}

/// A unit whose order is done starts the next one in its queue (applied next
/// tick, like any order), given by whoever controls it.
pub fn start_queued_orders(mut pending: ResMut<PendingOrders>, mut units: Query<OrderedUnit>) {
    let mut ready: Vec<(u32, Order, Issuer)> = Vec::new();
    for mut u in &mut units {
        if u.current.order.is_some() || u.queue.0.is_empty() {
            continue;
        }
        let order = u.queue.0.remove(0);
        let issuer = match *u.controller {
            Controller::Player => Issuer::Player,
            Controller::Ai => Issuer::Ai,
            Controller::Script => Issuer::Script,
        };
        ready.push((u.unit.id, order, issuer));
    }
    // In unit order, so runs are the same every time.
    ready.sort_by_key(|r| r.0);
    for (id, order, issuer) in ready {
        pending.0.push(OrderRequest {
            units: vec![id],
            order,
            issuer,
            when: When::FromQueue,
        });
    }
}
