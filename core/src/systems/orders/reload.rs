//! Magazine changes for AI soldiers. Anyone whose rifle is empty reloads from
//! their own pouches, whether they are firing, moving or standing idle. It
//! takes `tuning::RELOAD_SECONDS`, and a soldier can't fire while doing it.

use bevy_ecs::query::{QueryData, Without};
use bevy_ecs::system::{Query, Res, ResMut};

use crate::components::{
    Activity, FireControl, Inventory, LifeState, PlayerControlled, Soldier, WeaponState,
    swap_magazine,
};
use crate::events::{SimEvent, SimEvents};
use crate::sim::SimClock;

use super::tuning;

/// A soldier who may need to change magazines.
#[derive(QueryData)]
#[query_data(mutable)]
pub struct Reloader {
    soldier: &'static Soldier,
    life: &'static LifeState,
    fire: &'static mut FireControl,
    activity: &'static mut Activity,
    inventory: &'static mut Inventory,
}

/// Start a magazine change when a rifle runs dry, and finish it once the time
/// is up.
pub fn reload_weapons(
    clock: Res<SimClock>,
    mut events: ResMut<SimEvents>,
    mut soldiers: Query<Reloader, Without<PlayerControlled>>,
    mut weapons: Query<&mut WeaponState>,
) {
    let dt = clock.dt as f32;
    for s in &mut soldiers {
        let ReloaderItem {
            soldier,
            life,
            mut fire,
            mut activity,
            mut inventory,
        } = s;
        if matches!(*life, LifeState::Incapacitated | LifeState::Dead) {
            continue;
        }
        let Some(weapon_e) = inventory.primary else {
            continue;
        };
        let Ok(mut weapon) = weapons.get_mut(weapon_e) else {
            continue;
        };

        if fire.reload_left > 0.0 {
            // Mid-change. Walking soldiers reload on the move.
            fire.reload_left -= dt;
            if *activity != Activity::Moving {
                *activity = Activity::Reloading;
            }
            if fire.reload_left <= 0.0 {
                fire.reload_left = 0.0;
                match swap_magazine(&mut inventory, &mut weapon) {
                    Some(rounds) => events.push(SimEvent::Reloaded {
                        soldier_id: soldier.id,
                        rounds,
                        magazines_left: inventory.magazines.len() as u32,
                    }),
                    None => fire.out_of_ammo = true,
                }
                if *activity == Activity::Reloading {
                    *activity = Activity::Idle;
                }
            }
            continue;
        }

        let empty = weapon.magazine.unwrap_or(0) == 0;
        if empty && inventory.magazines.iter().any(|r| *r > 0) {
            fire.reload_left = tuning::RELOAD_SECONDS;
            if *activity != Activity::Moving {
                *activity = Activity::Reloading;
            }
        }
    }
}
