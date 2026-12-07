//! Save files: turn the sim's world into plain data and back.
//!
//! Entities refer to each other with `Entity` handles, which are only valid
//! while the game is running. In the file, every link is stored as a stable id
//! instead (soldier ids and unit ids). Loading happens in two passes: first
//! spawn every unit and soldier, then reconnect the links by id. A link whose
//! id no longer exists is dropped rather than crashing the load.
//!
//! Weapons are saved with the soldier holding them: weapon id, rounds loaded
//! and the weapon's own stats. A save keeps the stats its weapons had, so
//! rebalancing `core/data/weapons.json` changes new weapons, not saved ones.
//! (Saves from before stats were saved take them from the data file.)
//!
//! Godot owns the player's movement. After loading, the client reads
//! `Sim::player_state()` and moves the player body to that position.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;

use bevy_ecs::entity::Entity;
use bevy_ecs::query::Has;
use bevy_ecs::world::World;
use serde::{Deserialize, Serialize};

use crate::components::{
    Activity, CommissionedOfficer, Controller, CurrentOrder, FinishingOrders, FireControl,
    FireMode, FireTeam, Formation, FormationSlot, Gait, GoalFacing, Health, Holder, Inventory,
    Leader, LifeState, Members, Mission, MoveGoal, Order, OrderQueue, ParentUnit, Plan, PlayerBody,
    Rank, Role, Side, Soldier, SquadMember, Stance, Suppression, Task, Transform, Unit, UnitKind,
    Velocity, Veterancy, WeaponState, WeaponStats, weapon_spec,
};
use crate::entities::platoon::NextIds;
use crate::entities::soldier::{BodyBundle, SoldierBundle, upgraded_rifle};
use crate::entities::unit::UnitBundle;
use crate::entities::weapon::WeaponBundle;
use crate::map::ActiveMap;
use crate::rng::SimRng;
use crate::sim::SimClock;

/// Bump this when the file format changes in a way old files can't be read.
pub const SAVE_VERSION: u32 = 1;

/// Everything needed to rebuild the sim.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SaveGame {
    pub version: u32,
    pub tick: u64,
    pub elapsed: f64,
    pub rng_state: u64,
    /// Id of the map being played (None for saves made before maps existed).
    #[serde(default)]
    pub map_id: Option<String>,
    pub next_soldier_id: u32,
    pub next_unit_id: u32,
    /// The player's body. Also present as a soldier below once a platoon exists.
    pub player: PlayerSave,
    /// Sorted by id.
    pub units: Vec<UnitSave>,
    /// Sorted by id.
    pub soldiers: Vec<SoldierSave>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PlayerSave {
    pub transform: Transform,
    pub stance: Stance,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnitSave {
    pub id: u32,
    pub kind: UnitKind,
    pub name: String,
    pub callsign: String,
    pub parent: Option<u32>,
    pub leader: Option<u32>,
    /// Sub-unit ids for a platoon.
    pub child_units: Vec<u32>,
    /// Soldier ids for a section or platoon HQ.
    pub soldiers: Vec<u32>,
    pub order: Option<Order>,
    pub arrived_reported: bool,
    // Added after version 1 shipped: defaults keep older saves loading.
    #[serde(default)]
    pub side: Side,
    #[serde(default)]
    pub controller: Controller,
    #[serde(default)]
    pub task: Task,
    #[serde(default)]
    pub plan: Option<Plan>,
    #[serde(default)]
    pub formation: Formation,
    #[serde(default)]
    pub mission: Option<Mission>,
    /// Orders waiting their turn.
    #[serde(default)]
    pub queue: Vec<Order>,
    #[serde(default)]
    pub fire_mode: FireMode,
    /// When the current order was given, and since when the unit has been
    /// in cover from fire, breaking off its move (ticks).
    #[serde(default)]
    pub order_given_tick: u64,
    #[serde(default)]
    pub in_cover_since: Option<u64>,
    /// Handed to the AI while still carrying out the player's orders.
    #[serde(default)]
    pub finishing_orders: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SoldierSave {
    pub id: u32,
    #[serde(default)]
    pub veterancy: Veterancy,
    #[serde(default)]
    pub suppression: f32,
    #[serde(default)]
    pub side: Side,
    pub name: String,
    pub rank: Rank,
    pub role: Role,
    pub is_player: bool,
    pub is_officer: bool,
    pub squad: u32,
    pub fire_team: Option<FireTeam>,
    pub slot: u8,
    /// Formation offset (right, forward) in metres.
    pub formation: [f32; 2],
    pub transform: Transform,
    pub stance: Stance,
    pub health: Health,
    pub life: LifeState,
    pub move_goal: Option<[f32; 3]>,
    #[serde(default)]
    pub goal_facing: Option<f32>,
    pub activity: Activity,
    pub fire: FireControl,
    pub weapon: Option<WeaponSave>,
    pub magazines: Vec<u32>,
    pub loose_rounds: u32,
    pub frag_grenades: u32,
    pub smoke_grenades: u32,
    pub field_dressings: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WeaponSave {
    pub weapon_id: String,
    /// Rounds in the inserted magazine (None = no magazine).
    pub magazine: Option<u32>,
    /// None in saves made before weapon stats were saved.
    #[serde(default)]
    pub stats: Option<WeaponStats>,
}

#[derive(Debug)]
pub enum SaveError {
    Io(io::Error),
    Format(serde_json::Error),
    /// The file was written by a version of the game this build can't read.
    Version {
        found: u32,
        expected: u32,
    },
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Format(e) => write!(f, "bad save file: {e}"),
            Self::Version { found, expected } => {
                write!(f, "save version {found}, this build reads {expected}")
            }
        }
    }
}

impl std::error::Error for SaveError {}

impl From<io::Error> for SaveError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<serde_json::Error> for SaveError {
    fn from(e: serde_json::Error) -> Self {
        Self::Format(e)
    }
}

// ------------------------------------------------------------------ files

/// Write `save` to `path`. Writes a temporary file first and renames it over
/// the old save, so a crash mid-write never leaves a half-written save.
pub fn write_file(path: &Path, save: &SaveGame) -> Result<(), SaveError> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_string_pretty(save)?)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

/// Read a save from `path`. `Ok(None)` if there is no save file yet.
pub fn read_file(path: &Path) -> Result<Option<SaveGame>, SaveError> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let save: SaveGame = serde_json::from_str(&text)?;
    if save.version != SAVE_VERSION {
        return Err(SaveError::Version {
            found: save.version,
            expected: SAVE_VERSION,
        });
    }
    Ok(Some(save))
}

// ------------------------------------------------------------------ world -> save

/// Snapshot the world. `player` is the player-controlled entity.
pub fn capture(world: &mut World, player: Entity) -> SaveGame {
    let clock = *world.resource::<SimClock>();
    let rng_state = world.resource::<SimRng>().state();
    let ids = world.get_resource::<NextIds>().copied().unwrap_or_default();

    let soldier_id = |w: &World, e: Entity| w.get::<Soldier>(e).map(|s| s.id);
    let unit_id = |w: &World, e: Entity| w.get::<Unit>(e).map(|u| u.id);

    let mut uq = world.query::<(
        &Unit,
        &Members,
        &Leader,
        Option<&ParentUnit>,
        Option<&CurrentOrder>,
        (
            Option<&Side>,
            Option<&Controller>,
            Option<&Task>,
            Option<&Plan>,
            Option<&Formation>,
            Option<&Mission>,
            Option<&OrderQueue>,
            Option<&FireMode>,
        ),
        Has<FinishingOrders>,
    )>();
    let mut units: Vec<UnitSave> = uq
        .iter(world)
        .map(
            |(
                u,
                m,
                l,
                p,
                o,
                (side, controller, task, plan, formation, mission, queue, fire_mode),
                finishing,
            )| {
                let o = o.copied().unwrap_or_default();
                UnitSave {
                    id: u.id,
                    kind: u.kind,
                    name: u.name.clone(),
                    callsign: u.callsign.clone(),
                    parent: p.and_then(|p| unit_id(world, p.0)),
                    leader: l.0.and_then(|e| soldier_id(world, e)),
                    child_units: m.0.iter().filter_map(|e| unit_id(world, *e)).collect(),
                    soldiers: m.0.iter().filter_map(|e| soldier_id(world, *e)).collect(),
                    order: o.order,
                    arrived_reported: o.arrived_reported,
                    side: side.copied().unwrap_or_default(),
                    controller: controller.copied().unwrap_or_default(),
                    task: task.copied().unwrap_or_default(),
                    plan: plan.cloned(),
                    formation: formation.copied().unwrap_or_default(),
                    mission: mission.cloned(),
                    queue: queue.map_or_else(Vec::new, |q| q.0.clone()),
                    fire_mode: fire_mode.copied().unwrap_or_default(),
                    order_given_tick: o.given_tick,
                    in_cover_since: o.in_cover_since,
                    finishing_orders: finishing,
                }
            },
        )
        .collect();
    units.sort_by_key(|u| u.id);

    let mut sq = world.query::<(
        &Soldier,
        &SquadMember,
        &FormationSlot,
        &Transform,
        &Stance,
        &Health,
        &LifeState,
        Option<&MoveGoal>,
        Option<&GoalFacing>,
        Option<&Activity>,
        Option<&FireControl>,
        Option<&Inventory>,
        Has<PlayerBody>,
        Has<CommissionedOfficer>,
        (Option<&Side>, Option<&Veterancy>, Option<&Suppression>),
    )>();
    let mut soldiers: Vec<SoldierSave> = sq
        .iter(world)
        .map(
            |(
                s,
                m,
                f,
                t,
                st,
                h,
                l,
                goal,
                gface,
                act,
                fire,
                inv,
                is_player,
                is_officer,
                (side, vet, sup),
            )| {
                let inv = inv.cloned().unwrap_or_default();
                let weapon = inv
                    .primary
                    .and_then(|w| world.get::<WeaponState>(w))
                    .map(|w| WeaponSave {
                        weapon_id: w.weapon_id.clone(),
                        magazine: w.magazine,
                        stats: Some(w.stats),
                    });
                SoldierSave {
                    id: s.id,
                    veterancy: vet.copied().unwrap_or_default(),
                    suppression: sup.map_or(0.0, |s| s.0),
                    side: side.copied().unwrap_or_default(),
                    name: s.name.clone(),
                    rank: s.rank,
                    role: s.role,
                    is_player,
                    is_officer,
                    squad: unit_id(world, m.squad).unwrap_or(0),
                    fire_team: m.fire_team,
                    slot: m.slot,
                    formation: [f.right, f.forward],
                    transform: *t,
                    stance: *st,
                    health: *h,
                    life: *l,
                    move_goal: goal.and_then(|g| g.0),
                    goal_facing: gface.and_then(|g| g.0),
                    activity: act.copied().unwrap_or_default(),
                    fire: fire.copied().unwrap_or_default(),
                    weapon,
                    magazines: inv.magazines,
                    loose_rounds: inv.loose_rounds,
                    frag_grenades: inv.frag_grenades,
                    smoke_grenades: inv.smoke_grenades,
                    field_dressings: inv.field_dressings,
                }
            },
        )
        .collect();
    soldiers.sort_by_key(|s| s.id);

    let p = world.entity(player);
    SaveGame {
        version: SAVE_VERSION,
        tick: clock.tick,
        elapsed: clock.elapsed,
        rng_state,
        map_id: world.get_resource::<ActiveMap>().map(|m| m.0.id.clone()),
        next_soldier_id: ids.soldier,
        next_unit_id: ids.unit,
        player: PlayerSave {
            transform: p.get::<Transform>().copied().unwrap_or_default(),
            stance: p.get::<Stance>().copied().unwrap_or_default(),
        },
        units,
        soldiers,
    }
}

// ------------------------------------------------------------------ save -> world

/// Rebuild a save into `world`, which must already hold the sim's resources
/// and the bare `player` entity (see `Sim::from_save`).
pub fn restore(world: &mut World, player: Entity, save: &SaveGame) {
    world.insert_resource(SimClock {
        tick: save.tick,
        dt: 0.0,
        elapsed: save.elapsed,
    });
    world.insert_resource(SimRng::new(save.rng_state));
    // The map's definition comes from its data file, like weapon stats do.
    if let Some(def) = save.map_id.as_deref().and_then(crate::data::map) {
        world.insert_resource(ActiveMap(def));
    }
    world.insert_resource(NextIds {
        soldier: save.next_soldier_id,
        unit: save.next_unit_id,
    });
    world.entity_mut(player).insert((
        save.player.transform,
        Velocity::default(),
        save.player.stance,
        Gait::Still,
    ));

    // Pass 1: spawn every unit and soldier, with links left empty.
    let mut units: HashMap<u32, Entity> = HashMap::new();
    for u in &save.units {
        let mut bundle = UnitBundle::new(u.id, u.kind, &u.name, &u.callsign);
        bundle.order = CurrentOrder {
            order: u.order,
            arrived_reported: u.arrived_reported,
            given_tick: u.order_given_tick,
            in_cover_since: u.in_cover_since,
        };
        bundle.side = u.side;
        bundle.controller = u.controller;
        bundle.task = u.task;
        bundle.formation = u.formation;
        bundle.queue = OrderQueue(u.queue.clone());
        bundle.fire_mode = u.fire_mode;
        let e = world.spawn(bundle).id();
        if let Some(plan) = &u.plan {
            world.entity_mut(e).insert(plan.clone());
        }
        if let Some(mission) = &u.mission {
            world.entity_mut(e).insert(mission.clone());
        }
        if u.finishing_orders {
            world.entity_mut(e).insert(FinishingOrders);
        }
        units.insert(u.id, e);
    }

    let mut soldiers: HashMap<u32, Entity> = HashMap::new();
    for s in &save.soldiers {
        // A soldier must belong to a unit; skip any whose unit is missing.
        let Some(&squad) = units.get(&s.squad) else {
            continue;
        };
        let mut bundle = SoldierBundle::new(
            Soldier {
                id: s.id,
                name: s.name.clone(),
                rank: s.rank,
                role: s.role,
            },
            SquadMember {
                squad,
                fire_team: s.fire_team,
                slot: s.slot,
            },
            FormationSlot {
                right: s.formation[0],
                forward: s.formation[1],
            },
        );
        bundle.health = s.health;
        bundle.life = s.life;
        bundle.goal = MoveGoal(s.move_goal);
        bundle.goal_facing = GoalFacing(s.goal_facing);
        bundle.activity = s.activity;
        bundle.fire = s.fire;
        bundle.side = s.side;
        bundle.veterancy = s.veterancy;
        bundle.suppression = Suppression(s.suppression);

        let e = if s.is_player {
            // The player keeps the body the client reports.
            world.entity_mut(player).insert(bundle);
            player
        } else {
            world
                .spawn((
                    bundle,
                    BodyBundle {
                        transform: s.transform,
                        stance: s.stance,
                        ..Default::default()
                    },
                ))
                .id()
        };
        if s.is_officer {
            world.entity_mut(e).insert(CommissionedOfficer);
        }

        // The saved stats; for older saves, the data file's. A weapon with
        // neither (an old save of a type since removed) is dropped.
        // Older saves: the officer's plain rifle becomes the scoped one.
        let primary = s.weapon.as_ref().and_then(|w| {
            let weapon_id = upgraded_rifle(s.role, &w.weapon_id);
            let stats = w
                .stats
                .or_else(|| weapon_spec(weapon_id).map(|spec| spec.stats))?;
            Some(
                world
                    .spawn(WeaponBundle {
                        state: WeaponState {
                            weapon_id: weapon_id.to_string(),
                            stats,
                            magazine: w.magazine.map(|r| r.min(stats.magazine_capacity)),
                        },
                        holder: Holder(Some(e)),
                    })
                    .id(),
            )
        });
        world.entity_mut(e).insert(Inventory {
            primary,
            magazines: s.magazines.clone(),
            loose_rounds: s.loose_rounds,
            frag_grenades: s.frag_grenades,
            smoke_grenades: s.smoke_grenades,
            field_dressings: s.field_dressings,
        });
        soldiers.insert(s.id, e);
    }

    // Pass 2: reconnect links by id. Ids that don't exist are dropped.
    for u in &save.units {
        let e = units[&u.id];
        let members: Vec<Entity> = u
            .child_units
            .iter()
            .filter_map(|id| units.get(id))
            .chain(u.soldiers.iter().filter_map(|id| soldiers.get(id)))
            .copied()
            .collect();
        let mut entity = world.entity_mut(e);
        entity.insert((
            Members(members),
            Leader(u.leader.and_then(|id| soldiers.get(&id).copied())),
        ));
        if let Some(parent) = u.parent.and_then(|id| units.get(&id)) {
            entity.insert(ParentUnit(*parent));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::PI;

    use std::fs;

    use crate::components::{Role, Side, TaskKind};
    use crate::sim::{Sim, SimConfig};

    use super::{SAVE_VERSION, SaveError, read_file, write_file};

    /// A sim with a platoon in the middle of a fire mission and a move.
    fn busy_sim() -> Sim {
        let mut sim = Sim::new(SimConfig::default());
        sim.spawn_platoon([0.0, 0.0, 0.0], 0.0);
        let units = sim.units();
        let id = |name: &str| units.iter().find(|u| u.name == name).unwrap().id;
        sim.order_fire_at(&[id("1 Section")], [0.0, 0.0, -80.0]);
        sim.order_move(&[id("2 Section")], [20.0, 0.0, -30.0], 0.3);
        // An enemy platoon part-way through an AI attack.
        let enemy = sim.spawn_ai_platoon(Side::Red, "Enemy", "E1", [0.0, 0.0, -300.0], PI);
        sim.assign_task(
            enemy,
            TaskKind::Attack {
                objective: [0.0, 0.0, -20.0],
            },
        );
        for _ in 0..90 {
            sim.step();
        }
        sim
    }

    #[test]
    fn save_load_save_is_identical() {
        let mut sim = busy_sim();
        let first = sim.to_save();
        let mut loaded = Sim::from_save(SimConfig::default(), &first);
        assert_eq!(loaded.to_save(), first);
    }

    #[test]
    fn loaded_game_plays_on_exactly_like_the_original() {
        let mut original = busy_sim();
        let mut loaded = Sim::from_save(SimConfig::default(), &original.to_save());
        for _ in 0..300 {
            original.step();
            loaded.step();
        }
        assert_eq!(loaded.to_save(), original.to_save());
        assert_eq!(loaded.soldiers(), original.soldiers());
    }

    #[test]
    fn file_round_trip_and_missing_file() {
        let dir = std::env::temp_dir().join(format!("ltw-save-test-{}", std::process::id()));
        let path = dir.join("save.json");
        assert!(read_file(&path).unwrap().is_none());

        let mut sim = busy_sim();
        let save = sim.to_save();
        write_file(&path, &save).unwrap();
        assert_eq!(read_file(&path).unwrap(), Some(save));
        assert!(!path.with_extension("json.tmp").exists());
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn wrong_version_is_refused() {
        let dir = std::env::temp_dir().join(format!("ltw-save-ver-{}", std::process::id()));
        let path = dir.join("save.json");
        let mut save = Sim::new(SimConfig::default()).to_save();
        save.version = SAVE_VERSION + 1;
        write_file(&path, &save).unwrap();
        assert!(matches!(read_file(&path), Err(SaveError::Version { .. })));
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn an_old_save_gives_the_officer_the_scoped_rifle() {
        let mut save = busy_sim().to_save();
        for s in &mut save.soldiers {
            if let Some(w) = &mut s.weapon {
                w.weapon_id = "m16a2".to_string(); // as saved before the optic existed
                w.magazine = Some(17);
            }
        }
        let mut sim = Sim::from_save(SimConfig::default(), &save);
        for s in sim.soldiers() {
            let rifle = if s.role == Role::PlatoonCommander {
                "m16a2_optic"
            } else {
                "m16a2"
            };
            assert_eq!(s.weapon_id, rifle, "{:?}", s.role);
            assert_eq!(s.rounds_in_weapon, 17, "rounds are kept");
        }
    }

    #[test]
    fn dangling_links_are_dropped_not_fatal() {
        let mut save = busy_sim().to_save();
        let gone = save.soldiers.pop().unwrap().id; // a leader or member vanishes
        let mut sim = Sim::from_save(SimConfig::default(), &save);
        assert!(sim.soldiers().iter().all(|s| s.id != gone));
        assert!(sim.units().iter().all(|u| !u.soldier_ids.contains(&gone)));
    }
}
