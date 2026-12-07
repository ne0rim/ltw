//! Fixed-timestep simulation ticker.
//!
//! The sim advances in whole ticks of a fixed length. Callers feed in real
//! frame time through [`Sim::update`]. Each update runs as many ticks as fit
//! in the accumulated time, so the sim stays deterministic however fast the
//! client renders.

use std::collections::HashMap;
use std::path::Path;

use bevy_ecs::entity::Entity;
use bevy_ecs::query::{Has, Without};
use bevy_ecs::resource::Resource;
use bevy_ecs::schedule::{IntoScheduleConfigs, Schedule};
use bevy_ecs::world::World;

use crate::components::{
    Activity, CommissionedOfficer, Controller, CurrentOrder, FinishingOrders, FireControl,
    FireMode, FireTeam, Formation, Gait, GoalFacing, Health, Inventory, Issuer, Leader, LifeState,
    Members, Mission, MoveGoal, Order, OrderQueue, ParentUnit, Plan, PlanPhase, Playbook,
    PlayerBody, PlayerControlled, PlayerReport, Rank, Role, Side, Soldier, SquadMember, Stance,
    Suppression, Task, TaskKind, TaskStage, Transform, Unit, UnitKind, Velocity, Veterancy,
    WeaponState, swap_magazine,
};
use crate::entities::platoon::PlatoonSpec;
use crate::entities::soldier::Loadout;
use crate::entities::{platoon, player};
use crate::events::{SimEvent, SimEvents};
use crate::formation::{FormationShape, Spacing};
use crate::map::{ActiveMap, MapDef};
use crate::rng::SimRng;
use crate::save::{self, SaveError, SaveGame};
use crate::systems::combat::{Aim, PendingShots, ShotRequest};
use crate::systems::{
    self,
    orders::{OrderRequest, PendingOrders, When},
};

/// Default values for the ticker. Change these to change the starting
/// behaviour everywhere. At runtime, edit [`SimConfig`] instead.
pub mod defaults {
    /// Sim ticks per second of game time.
    pub const TICK_RATE_HZ: f64 = 30.0;
    /// Multiplier on real time. 0.5 is half speed, 2.0 is double speed.
    pub const TIME_SCALE: f64 = 1.0;
    /// Cap on ticks run in one update. This stops a "spiral of death" after
    /// a long hitch, at the cost of the sim falling behind real time.
    pub const MAX_TICKS_PER_UPDATE: u32 = 8;
}

/// Live, tweakable ticker settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SimConfig {
    pub tick_rate_hz: f64,
    pub time_scale: f64,
    pub max_ticks_per_update: u32,
    pub paused: bool,
}

impl Default for SimConfig {
    fn default() -> Self {
        Self {
            tick_rate_hz: defaults::TICK_RATE_HZ,
            time_scale: defaults::TIME_SCALE,
            max_ticks_per_update: defaults::MAX_TICKS_PER_UPDATE,
            paused: false,
        }
    }
}

impl SimConfig {
    /// Length of one tick in seconds. Returns `None` if the tick rate isn't usable.
    pub fn tick_seconds(&self) -> Option<f64> {
        (self.tick_rate_hz.is_finite() && self.tick_rate_hz > 0.0).then(|| 1.0 / self.tick_rate_hz)
    }
}

/// Sim-wide clock resource that systems can read.
#[derive(Resource, Debug, Clone, Copy, Default)]
pub struct SimClock {
    /// Number of ticks completed since the sim started.
    pub tick: u64,
    /// Length of the tick being run, in seconds (game time).
    pub dt: f64,
    /// Total game time elapsed, in seconds.
    pub elapsed: f64,
}

/// Owns the ECS world and the schedule that runs once per tick.
pub struct Sim {
    pub config: SimConfig,
    world: World,
    schedule: Schedule,
    accumulator: f64,
    player: Entity,
    /// Latest state reported by the client, applied at the next tick.
    pending_player: Option<PlayerReport>,
}

impl Default for Sim {
    fn default() -> Self {
        Self::new(SimConfig::default())
    }
}

impl Sim {
    pub fn new(config: SimConfig) -> Self {
        let (world, player) = Self::base_world();
        Self::with_world(config, world, player)
    }

    /// Rebuild a sim from a save file's contents.
    pub fn from_save(config: SimConfig, save: &SaveGame) -> Self {
        let (mut world, player) = Self::base_world();
        save::restore(&mut world, player, save);
        Self::with_world(config, world, player)
    }

    /// Snapshot everything needed to rebuild this sim (see [`save`]).
    pub fn to_save(&mut self) -> SaveGame {
        // A player report not yet applied would be lost; apply it to the snapshot.
        if let Some(r) = self.pending_player {
            self.world
                .entity_mut(self.player)
                .insert((r.transform, r.velocity, r.stance, r.gait));
        }
        save::capture(&mut self.world, self.player)
    }

    /// Save to a file (written safely: temp file, then rename).
    pub fn save_to_file(&mut self, path: &Path) -> Result<(), SaveError> {
        save::write_file(path, &self.to_save())
    }

    /// Load from a file. `Ok(None)` if there is no save yet.
    pub fn load_from_file(config: SimConfig, path: &Path) -> Result<Option<Self>, SaveError> {
        Ok(save::read_file(path)?.map(|s| Self::from_save(config, &s)))
    }

    /// A world with the sim's resources and a bare player entity.
    fn base_world() -> (World, Entity) {
        let mut world = World::new();
        world.insert_resource(SimClock::default());
        world.init_resource::<SimEvents>();
        world.init_resource::<SimRng>();
        world.init_resource::<PendingOrders>();
        world.init_resource::<systems::combat::PendingShots>();
        let player = player::spawn_player(&mut world);
        (world, player)
    }

    fn with_world(config: SimConfig, world: World, player: Entity) -> Self {
        let mut schedule = Schedule::default();
        schedule.add_systems(
            (
                systems::command::run_missions,
                systems::command::command_platoons,
                systems::command::command_sections,
                systems::orders::apply_orders,
                systems::orders::move_soldiers,
                systems::terrain::keep_on_ground,
                systems::engage::engage,
                systems::orders::reload_weapons,
                systems::orders::fire_control,
                systems::combat::resolve_shots,
                systems::combat::recover_from_suppression,
                systems::orders::react_to_fire,
                systems::orders::report_fire_complete,
                systems::orders::report_in_position,
                systems::player::watch_player_movement,
                systems::orders::start_queued_orders,
            )
                .chain(),
        );
        Self {
            config,
            world,
            schedule,
            accumulator: 0.0,
            player,
            pending_player: None,
        }
    }

    /// Advance by `real_delta` seconds of wall time. Returns how many ticks ran.
    pub fn update(&mut self, real_delta: f64) -> u32 {
        let Some(tick_seconds) = self.config.tick_seconds() else {
            return 0;
        };
        if self.config.paused || !real_delta.is_finite() || real_delta <= 0.0 {
            return 0;
        }

        self.accumulator += real_delta * self.config.time_scale.max(0.0);

        let mut ran = 0;
        while self.accumulator >= tick_seconds && ran < self.config.max_ticks_per_update {
            self.accumulator -= tick_seconds;
            self.run_tick(tick_seconds);
            ran += 1;
        }
        // If we hit the cap, drop the backlog instead of carrying it forward.
        if ran == self.config.max_ticks_per_update {
            self.accumulator = self.accumulator.min(tick_seconds);
        }
        ran
    }

    /// Run exactly one tick, even when paused. Useful for stepping while debugging.
    pub fn step(&mut self) {
        if let Some(tick_seconds) = self.config.tick_seconds() {
            self.run_tick(tick_seconds);
        }
    }

    /// How far we are into the next tick (0..1), for interpolating visuals.
    pub fn alpha(&self) -> f64 {
        self.config
            .tick_seconds()
            .map_or(0.0, |t| (self.accumulator / t).clamp(0.0, 1.0))
    }

    /// Client reports the player's current movement state. Only the newest
    /// report counts. It reaches the world at the start of the next tick, so
    /// every system in a tick sees the same state.
    pub fn report_player(&mut self, report: PlayerReport) {
        self.pending_player = Some(report);
    }

    /// The player's state as the sim currently knows it (updates once per tick).
    pub fn player_state(&self) -> PlayerReport {
        let e = self.world.entity(self.player);
        PlayerReport {
            transform: *e.get::<Transform>().expect("player has Transform"),
            velocity: *e.get::<Velocity>().expect("player has Velocity"),
            stance: *e.get::<Stance>().expect("player has Stance"),
            gait: *e.get::<Gait>().expect("player has Gait"),
        }
    }

    /// Take every event the sim has produced since the last call.
    pub fn drain_events(&mut self) -> Vec<SimEvent> {
        std::mem::take(&mut self.world.resource_mut::<SimEvents>().0)
    }

    pub fn player_entity(&self) -> Entity {
        self.player
    }

    // ---------------------------------------------------------------- units & soldiers

    /// Create the player's platoon (platoon HQ of 6 + 3 rifle sections of 10)
    /// around the player, who becomes its platoon commander. Blue side, player
    /// controlled. Returns the platoon's unit id.
    pub fn spawn_platoon(&mut self, origin: [f32; 3], yaw: f32) -> u32 {
        let spec = PlatoonSpec {
            side: Side::Blue,
            controller: Controller::Player,
            name: "1 Platoon",
            callsign: "11",
            commander: Some(self.player),
        };
        self.spawn_platoon_with(spec, origin, yaw)
    }

    /// Create an AI-commanded platoon of the same build for `side`. It does
    /// nothing until given a task (see [`Sim::assign_task`]). Returns its unit id.
    pub fn spawn_ai_platoon(
        &mut self,
        side: Side,
        name: &str,
        callsign: &str,
        origin: [f32; 3],
        yaw: f32,
    ) -> u32 {
        let spec = PlatoonSpec {
            side,
            controller: Controller::Ai,
            name,
            callsign,
            commander: None,
        };
        self.spawn_platoon_with(spec, origin, yaw)
    }

    fn spawn_platoon_with(&mut self, spec: PlatoonSpec, origin: [f32; 3], yaw: f32) -> u32 {
        let platoon = platoon::spawn_platoon(&mut self.world, spec, origin, yaw);
        let unit_id = self
            .world
            .get::<Unit>(platoon)
            .expect("platoon has Unit")
            .id;
        let squads = self
            .world
            .get::<Members>(platoon)
            .expect("platoon has Members")
            .0
            .clone();
        let soldiers = squads
            .iter()
            .map(|sq| self.world.get::<Members>(*sq).map_or(0, |m| m.0.len()))
            .sum::<usize>() as u32;
        self.world
            .resource_mut::<SimEvents>()
            .push(SimEvent::PlatoonSpawned {
                unit_id,
                soldiers,
                side: spec.side,
            });
        unit_id
    }

    /// Start a map: spawn every force it defines (see [`crate::map`]) and
    /// remember it as the active map. Returns an error for an unknown map id.
    pub fn start_map(&mut self, id: &str) -> Result<(), String> {
        let def = crate::data::map(id).ok_or_else(|| format!("no map called {id:?}"))?;
        self.start_map_def(def);
        Ok(())
    }

    /// Start a map from a definition (for maps built in code, e.g. tests).
    pub fn start_map_def(&mut self, mut def: MapDef) {
        if def.index.is_none() {
            def.prepare();
        }
        for force in &def.forces {
            let spec = PlatoonSpec {
                side: force.side,
                controller: force.controller,
                name: &force.name,
                callsign: &force.callsign,
                commander: force.led_by_player.then_some(self.player),
            };
            let unit_id = self.spawn_platoon_with(spec, force.position, force.yaw());
            if let Some(mission) = &force.mission {
                // The mission system starts its first objective next tick.
                if let Err(why) = self.assign_mission(unit_id, mission.clone()) {
                    eprintln!("mission for {} ignored: {why}", force.name);
                }
            } else if let Some(task) = force.task {
                self.assign_task(unit_id, task);
            }
        }
        self.world.insert_resource(ActiveMap(def));
        systems::terrain::put_on_ground(&mut self.world);
    }

    /// The map being played, if one was started (or loaded).
    pub fn map(&self) -> Option<&MapDef> {
        self.world.get_resource::<ActiveMap>().map(|m| &m.0)
    }

    /// Give a unit a task (what the script or a higher commander wants done).
    /// Its controller decides how: the AI breaks it down by itself; for a
    /// player-controlled unit it is the player's objective. Replaces any
    /// current task and plan. Returns false if there is no such unit.
    pub fn assign_task(&mut self, unit_id: u32, task: TaskKind) -> bool {
        let Some(e) = self.unit_entity(unit_id) else {
            return false;
        };
        let callsign = self
            .world
            .get::<Unit>(e)
            .map_or_else(String::new, |u| u.callsign.clone());
        let mut entity = self.world.entity_mut(e);
        entity.insert(Task::new(task));
        entity.remove::<Plan>();
        self.world
            .resource_mut::<SimEvents>()
            .push(SimEvent::TaskAssigned {
                unit_id,
                callsign,
                task: task.name(),
            });
        true
    }

    /// A unit's mission, if it has one.
    pub fn mission(&mut self, unit_id: u32) -> Option<Mission> {
        let e = self.unit_entity(unit_id)?;
        self.world.get::<Mission>(e).cloned()
    }

    /// Give a unit a mission (replacing any it had). Its first objective
    /// starts next tick.
    pub fn assign_mission(&mut self, unit_id: u32, mission: Mission) -> Result<(), String> {
        mission.validate()?;
        let e = self
            .unit_entity(unit_id)
            .ok_or_else(|| format!("no unit {unit_id}"))?;
        self.world.entity_mut(e).insert(mission);
        Ok(())
    }

    // ---------------------------------------------------------------- dev mode: who commands

    /// The platoon the player leads (the parent of the player's section).
    pub fn player_platoon(&self) -> Option<Entity> {
        let squad = self.world.get::<SquadMember>(self.player)?.squad;
        let parent = self.world.get::<ParentUnit>(squad).map_or(squad, |p| p.0);
        Some(parent)
    }

    /// True while the AI commands the player's platoon (and drives the
    /// player's body).
    pub fn ai_in_command(&self) -> bool {
        self.world.get::<PlayerControlled>(self.player).is_none()
    }

    /// Hand the player's platoon to the AI to finish the current objective:
    /// the platoon and every unit in it become AI-controlled, and the
    /// player's own soldier becomes an AI soldier (the client stops moving it
    /// and follows the sim instead). The current objective restarts with a
    /// fresh plan made from where everyone is now. Sections still carrying
    /// out the player's orders (or with orders queued) finish them first,
    /// then take their part in the AI's plan.
    pub fn hand_over_to_ai(&mut self) {
        let Some(platoon) = self.player_platoon() else {
            return;
        };
        if self.ai_in_command() {
            return;
        }
        let units = self.unit_tree(platoon);
        for e in &units {
            let mut u = self.world.entity_mut(*e);
            let busy = u.get::<CurrentOrder>().is_some_and(|o| o.order.is_some())
                || u.get::<OrderQueue>().is_some_and(|q| !q.0.is_empty());
            u.insert(Controller::Ai);
            u.remove::<Plan>();
            if *e != platoon {
                u.insert(Task::default());
                if busy {
                    u.insert(FinishingOrders);
                }
            }
        }
        let mut p = self.world.entity_mut(platoon);
        if let Some(mut mission) = p.get_mut::<Mission>() {
            mission.restart_active();
        } else if let Some(mut task) = p.get_mut::<Task>() {
            // No mission: carry on with the task (if any) from the start.
            if let Some((kind, _)) = task.0 {
                *task = Task::new(kind);
            }
        }
        self.world
            .entity_mut(self.player)
            .remove::<PlayerControlled>();
        self.report_hand_over(platoon, true);
    }

    /// Take command back from the AI: the player's platoon and its units are
    /// the player's again, standing where they are. The mission keeps its
    /// progress; the current objective stays the player's objective.
    pub fn take_command(&mut self) {
        let Some(platoon) = self.player_platoon() else {
            return;
        };
        if !self.ai_in_command() {
            return;
        }
        for e in self.unit_tree(platoon) {
            let mut u = self.world.entity_mut(e);
            u.insert(Controller::Player);
            u.remove::<(Plan, FinishingOrders)>();
            if e != platoon {
                u.insert(Task::default());
            }
        }
        let mut me = self.world.entity_mut(self.player);
        me.insert(PlayerControlled);
        if let Some(mut goal) = me.get_mut::<MoveGoal>() {
            goal.0 = None;
        }
        if let Some(mut fire) = me.get_mut::<FireControl>() {
            fire.target = None;
        }
        me.insert((Activity::Idle, Velocity::default(), Gait::Still));
        self.report_hand_over(platoon, false);
    }

    fn report_hand_over(&mut self, platoon: Entity, to_ai: bool) {
        let unit_id = self.world.get::<Unit>(platoon).map_or(0, |u| u.id);
        self.world
            .resource_mut::<SimEvents>()
            .push(SimEvent::CommandHandedOver { unit_id, to_ai });
    }

    /// Developer edit mode: pick units up and put them down at `target`,
    /// facing `facing` (yaw), keeping their formation's shape (turned to the
    /// new facing). Works on either side, only while the AI is in command
    /// (dev mode); returns false otherwise or if no unit was found.
    ///
    /// The placed units drop their orders, and the AI platoon they belong to
    /// makes a fresh plan from where everyone now stands, as when command is
    /// handed over.
    pub fn dev_place_units(&mut self, unit_ids: &[u32], target: [f32; 3], facing: f32) -> bool {
        if !self.ai_in_command() {
            return false;
        }
        // Every unit to move, with everything below it, without repeats.
        let mut tops = Vec::new();
        let mut units = Vec::new();
        for id in unit_ids {
            let Some(e) = self.unit_entity(*id) else {
                continue;
            };
            tops.push(e);
            for u in self.unit_tree(e) {
                if !units.contains(&u) {
                    units.push(u);
                }
            }
        }
        if units.is_empty() {
            return false;
        }

        // Their living soldiers, and the formation's centre and heading.
        let mut q = self
            .world
            .query::<(Entity, &SquadMember, &LifeState, &Transform)>();
        let soldiers: Vec<(Entity, Transform)> = q
            .iter(&self.world)
            .filter(|(_, m, life, _)| units.contains(&m.squad) && **life != LifeState::Dead)
            .map(|(e, _, _, t)| (e, *t))
            .collect();
        if soldiers.is_empty() {
            return false;
        }
        let n = soldiers.len() as f32;
        let centre = soldiers.iter().fold([0.0f32; 2], |c, (_, t)| {
            [c[0] + t.position[0] / n, c[1] + t.position[2] / n]
        });
        let heading = tops
            .iter()
            .find_map(|u| {
                let leader = self.world.get::<Leader>(*u)?.0?;
                Some(self.world.get::<Transform>(leader)?.yaw)
            })
            .unwrap_or(soldiers[0].1.yaw);
        let turn = facing - heading;
        let (sin, cos) = turn.sin_cos();
        let map = self.world.get_resource::<ActiveMap>().cloned();

        for (e, t) in soldiers {
            // Offset from the centre, turned with the formation (yaw about Y).
            let (x, z) = (t.position[0] - centre[0], t.position[2] - centre[1]);
            let px = target[0] + x * cos + z * sin;
            let pz = target[2] - x * sin + z * cos;
            let py = match &map {
                Some(m) if m.0.heights.is_some() => m.0.height_at(px, pz),
                _ => target[1],
            };
            let mut s = self.world.entity_mut(e);
            s.insert((
                Transform {
                    position: [px, py, pz],
                    yaw: t.yaw + turn,
                },
                Velocity::default(),
                MoveGoal(None),
                GoalFacing(None),
            ));
        }

        // Drop the placed units' orders.
        for u in &units {
            let mut u = self.world.entity_mut(*u);
            u.insert(CurrentOrder::default());
            if let Some(mut queue) = u.get_mut::<OrderQueue>() {
                queue.0.clear();
            }
            u.remove::<FinishingOrders>();
        }
        // Their AI platoons plan again from scratch.
        let mut roots = Vec::new();
        for top in &tops {
            let mut root = *top;
            while let Some(p) = self.world.get::<ParentUnit>(root) {
                root = p.0;
            }
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
        for root in roots {
            if self.world.get::<Controller>(root) != Some(&Controller::Ai) {
                continue;
            }
            for u in self.unit_tree(root) {
                let mut u = self.world.entity_mut(u);
                u.remove::<Plan>();
                if u.id() != root {
                    u.insert(Task::default());
                }
            }
        }

        let ids = unit_ids.to_vec();
        self.world
            .resource_mut::<SimEvents>()
            .push(SimEvent::DevPlaced {
                unit_ids: ids,
                target,
            });
        true
    }

    /// A unit and every unit below it, top first.
    fn unit_tree(&self, top: Entity) -> Vec<Entity> {
        let mut out = vec![top];
        let mut i = 0;
        while i < out.len() {
            if let Some(m) = self.world.get::<Members>(out[i]) {
                for e in &m.0 {
                    if self.world.get::<Unit>(*e).is_some() {
                        out.push(*e);
                    }
                }
            }
            i += 1;
        }
        out
    }

    pub fn unit_entity(&mut self, unit_id: u32) -> Option<Entity> {
        let mut q = self.world.query::<(Entity, &Unit)>();
        q.iter(&self.world)
            .find(|(_, u)| u.id == unit_id)
            .map(|(e, _)| e)
    }

    /// The side the player fights for.
    pub fn player_side(&self) -> Side {
        self.world
            .get::<Side>(self.player)
            .copied()
            .unwrap_or_default()
    }

    /// Snapshot of every soldier, sorted by id.
    pub fn soldiers(&mut self) -> Vec<SoldierInfo> {
        let mut q = self.world.query::<(
            &Soldier,
            &SquadMember,
            &Transform,
            &Stance,
            &Health,
            &LifeState,
            &Inventory,
            Has<CommissionedOfficer>,
            Has<PlayerBody>,
            Option<&Activity>,
            Option<&FireControl>,
            (Option<&Side>, Option<&Veterancy>, Option<&Suppression>),
        )>();
        let rows: Vec<_> = q
            .iter(&self.world)
            .map(
                |(s, m, t, st, h, l, inv, off, pl, act, fc, (side, vet, sup))| {
                    (
                        s.clone(),
                        *m,
                        *t,
                        *st,
                        *h,
                        *l,
                        inv.clone(),
                        off,
                        pl,
                        act.copied(),
                        fc.copied(),
                        (
                            side.copied().unwrap_or_default(),
                            vet.copied().unwrap_or_default(),
                            sup.map_or(0.0, |s| s.0),
                        ),
                    )
                },
            )
            .collect();
        let mut out: Vec<SoldierInfo> = rows
            .into_iter()
            .map(
                |(
                    s,
                    m,
                    t,
                    stance,
                    h,
                    life,
                    inv,
                    is_officer,
                    is_player,
                    act,
                    fc,
                    (side, veterancy, suppression),
                )| {
                    let unit = self.world.get::<Unit>(m.squad);
                    let weapon = inv.primary.and_then(|w| self.world.get::<WeaponState>(w));
                    SoldierInfo {
                        id: s.id,
                        side,
                        veterancy,
                        suppression,
                        name: s.name,
                        rank: s.rank,
                        role: s.role,
                        unit_id: unit.map_or(0, |u| u.id),
                        unit_name: unit.map_or_else(String::new, |u| u.name.clone()),
                        fire_team: m.fire_team,
                        slot: m.slot,
                        is_player,
                        is_officer,
                        position: t.position,
                        yaw: t.yaw,
                        stance,
                        health: h.current,
                        max_health: h.max,
                        life,
                        weapon_id: weapon.map_or_else(String::new, |w| w.weapon_id.clone()),
                        rounds_in_weapon: weapon.and_then(|w| w.magazine).unwrap_or(0),
                        magazines: inv.magazines.clone(),
                        reserve_rounds: inv.reserve_rounds(),
                        frag_grenades: inv.frag_grenades,
                        smoke_grenades: inv.smoke_grenades,
                        field_dressings: inv.field_dressings,
                        activity: act.unwrap_or_default(),
                        fire_target: fc.and_then(|f| f.target),
                        out_of_ammo: fc.is_some_and(|f| f.out_of_ammo),
                    }
                },
            )
            .collect();
        out.sort_by_key(|s| s.id);
        out
    }

    /// Snapshot of every unit (platoons and squads), sorted by id.
    pub fn units(&mut self) -> Vec<UnitInfo> {
        let mut q = self.world.query::<(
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
                Option<&OrderQueue>,
                Option<&FireMode>,
            ),
        )>();
        let rows: Vec<_> = q
            .iter(&self.world)
            .map(
                |(u, m, l, p, o, (side, ctrl, task, plan, formation, queue, mode))| {
                    (
                        u.clone(),
                        m.0.clone(),
                        l.0,
                        p.map(|p| p.0),
                        o.copied().unwrap_or_default(),
                        (
                            side.copied().unwrap_or_default(),
                            ctrl.copied().unwrap_or_default(),
                            task.copied().unwrap_or_default(),
                            plan.cloned(),
                            formation.copied().unwrap_or_default(),
                            queue.map_or_else(Vec::new, |q| q.0.clone()),
                            mode.copied().unwrap_or_default(),
                        ),
                    )
                },
            )
            .collect();
        let world = &self.world;
        let soldier_id = |e: Entity| world.get::<Soldier>(e).map(|s| s.id);
        let unit_id = |e: Entity| world.get::<Unit>(e).map(|u| u.id);
        let mut out: Vec<UnitInfo> = rows
            .into_iter()
            .map(
                |(
                    u,
                    members,
                    leader,
                    parent,
                    current,
                    (side, controller, task, plan, formation, queue, fire_mode),
                )| UnitInfo {
                    id: u.id,
                    side,
                    controller,
                    task: task.kind(),
                    task_stage: task.stage(),
                    playbook: plan.as_ref().map(|p| p.playbook),
                    plan_phase: plan.as_ref().map(|p| p.phase),
                    route: match task.kind() {
                        Some(TaskKind::Advance { route, leg, .. }) => {
                            route.points().iter().skip(leg as usize).copied().collect()
                        }
                        _ => Vec::new(),
                    },
                    fire_bases: plan.as_ref().map_or_else(Vec::new, |p| p.sites.clone()),
                    form_up: plan.as_ref().and_then(|p| p.form_up),
                    formation,
                    queue,
                    fire_mode,
                    orders: u.kind.orders(),
                    kind: u.kind,
                    name: u.name,
                    callsign: u.callsign,
                    parent_id: parent.and_then(unit_id),
                    leader_soldier_id: leader.and_then(soldier_id),
                    soldier_ids: members.iter().filter_map(|e| soldier_id(*e)).collect(),
                    child_unit_ids: members.iter().filter_map(|e| unit_id(*e)).collect(),
                    order: current.order,
                    status: unit_status(world, &members, current),
                    rounds: members.iter().map(|e| soldier_rounds(world, *e)).sum(),
                },
            )
            .collect();
        out.sort_by_key(|u| u.id);
        out
    }

    /// The client knows the terrain; it tells the sim how high the ground is
    /// under an AI soldier. (Ignored for the player, whose position is reported.)
    pub fn set_soldier_height(&mut self, soldier_id: u32, y: f32) -> bool {
        let Some(e) = self.soldier_entity(soldier_id) else {
            return false;
        };
        if e == self.player {
            return false;
        }
        if let Some(mut t) = self.world.get_mut::<Transform>(e) {
            t.position[1] = y;
            return true;
        }
        false
    }

    pub fn soldier_entity(&mut self, soldier_id: u32) -> Option<Entity> {
        let mut q = self.world.query::<(Entity, &Soldier)>();
        q.iter(&self.world)
            .find(|(_, s)| s.id == soldier_id)
            .map(|(e, _)| e)
    }

    /// The client fires the player's weapon; it reports how many rounds are left
    /// in the inserted magazine.
    pub fn report_player_rounds(&mut self, rounds: u32) {
        let Some(w) = self
            .world
            .get::<Inventory>(self.player)
            .and_then(|i| i.primary)
        else {
            return;
        };
        if let Some(mut ws) = self.world.get_mut::<WeaponState>(w) {
            if ws.magazine.is_some() {
                ws.magazine = Some(rounds.min(ws.stats.magazine_capacity));
            }
        }
    }

    /// Swap the player's magazine for the fullest spare. Returns the rounds in
    /// the new magazine, or None if there are no loaded spares.
    pub fn player_reload(&mut self) -> Option<u32> {
        self.reload_soldier(self.player)
    }

    /// The player fired one round from `origin` along `direction` (the
    /// camera's line of sight). The sim traces it like any other round: the
    /// weapon's own dispersion applies (the player does the aiming), and it can
    /// hit anyone, friend or foe. Resolved next tick. Ignored if the player is
    /// dead or unarmed. Returns whether the round was queued.
    pub fn player_fire(&mut self, origin: [f32; 3], direction: [f32; 3]) -> bool {
        if self.world.get::<LifeState>(self.player) == Some(&LifeState::Dead) {
            return false;
        }
        let Some(stats) = self
            .world
            .get::<Inventory>(self.player)
            .and_then(|i| i.primary)
            .and_then(|w| self.world.get::<WeaponState>(w))
            .map(|w| w.stats)
        else {
            return false;
        };
        self.world
            .resource_mut::<PendingShots>()
            .0
            .push(ShotRequest {
                shooter: self.player,
                origin,
                aim: Aim::Direction(direction),
                sigma_mrad: stats.dispersion_mrad,
                max_range: stats.max_range_m,
                spare_close_friends: false,
            });
        true
    }

    /// Developer tool: bring a dead player back to life where they lie.
    pub fn dev_revive_player(&mut self) {
        let mut e = self.world.entity_mut(self.player);
        if let Some(mut life) = e.get_mut::<LifeState>() {
            *life = LifeState::Healthy;
        }
        if let Some(mut h) = e.get_mut::<Health>() {
            h.current = h.max;
        }
    }

    /// Refill the player's pouches from an ammo box. Returns the number of
    /// full spare magazines they now carry.
    pub fn player_resupply(&mut self) -> Option<u32> {
        self.resupply_soldier(self.player)
    }

    /// Refill a soldier's pouches to their basic load: every spare magazine
    /// full (partly used ones are swapped for full ones). The magazine in the
    /// weapon is left alone. Clears "out of ammo" so AI soldiers fire again.
    pub fn resupply_soldier(&mut self, soldier: Entity) -> Option<u32> {
        let role = self.world.get::<Soldier>(soldier)?.role;
        let weapon = self.world.get::<Inventory>(soldier)?.primary?;
        let capacity = self
            .world
            .get::<WeaponState>(weapon)?
            .stats
            .magazine_capacity;
        let count = Loadout::basic(role).spare_magazines;
        self.world.get_mut::<Inventory>(soldier)?.magazines = vec![capacity; count as usize];
        if let Some(mut fc) = self.world.get_mut::<FireControl>(soldier) {
            fc.out_of_ammo = false;
        }
        let soldier_id = self.world.get::<Soldier>(soldier).map_or(0, |s| s.id);
        self.world
            .resource_mut::<SimEvents>()
            .push(SimEvent::Resupplied {
                soldier_id,
                magazines: count,
            });
        Some(count)
    }

    /// Swap a soldier's magazine for their fullest spare. Partly used magazines
    /// go back into the pouch; empty ones are dropped.
    pub fn reload_soldier(&mut self, soldier: Entity) -> Option<u32> {
        let weapon = self.world.get::<Inventory>(soldier)?.primary?;
        let mut inv = self.world.get::<Inventory>(soldier)?.clone();
        let mut ws = self.world.get::<WeaponState>(weapon)?.clone();
        let best = swap_magazine(&mut inv, &mut ws)?;
        let left = inv.magazines.len() as u32;
        *self.world.get_mut::<Inventory>(soldier)? = inv;
        *self.world.get_mut::<WeaponState>(weapon)? = ws;
        let soldier_id = self.world.get::<Soldier>(soldier).map_or(0, |s| s.id);
        self.world
            .resource_mut::<SimEvents>()
            .push(SimEvent::Reloaded {
                soldier_id,
                rounds: best,
                magazines_left: left,
            });
        Some(best)
    }

    /// The player orders units to move to `target`, forming up facing `facing`
    /// (yaw). Several units keep their spacing relative to each other. Applied
    /// next tick; ignored for units the player doesn't control.
    pub fn order_move(&mut self, unit_ids: &[u32], target: [f32; 3], facing: f32) {
        self.queue_order(unit_ids, Order::MoveTo { target, facing }, Issuer::Player);
    }

    /// The player orders units to fire one magazine each at `target`. Applied
    /// next tick; ignored for units the player doesn't control.
    pub fn order_fire_at(&mut self, unit_ids: &[u32], target: [f32; 3]) {
        self.queue_order(unit_ids, Order::FireAt { target }, Issuer::Player);
    }

    /// The player changes units' formation. A moving unit re-forms on the way,
    /// a halted one where it stands. Applied next tick; ignored for units the
    /// player doesn't control.
    pub fn order_formation(&mut self, unit_ids: &[u32], shape: FormationShape, spacing: Spacing) {
        self.queue_order(
            unit_ids,
            Order::SetFormation { shape, spacing },
            Issuer::Player,
        );
    }

    /// Queue an order from any source. It is checked against each unit's
    /// controller (and kind) when applied, and replaces what they're doing.
    pub fn queue_order(&mut self, unit_ids: &[u32], order: Order, issuer: Issuer) {
        self.give_order(unit_ids, order, issuer, When::Now);
    }

    /// The player gives an order: now (replacing the current order and the
    /// queue), or `after` everything the units already have (Shift).
    pub fn player_order(&mut self, unit_ids: &[u32], order: Order, after: bool) {
        let when = if after { When::Queued } else { When::Now };
        self.give_order(unit_ids, order, Issuer::Player, when);
    }

    /// An order from anyone, starting `when`. Applied next tick.
    pub fn give_order(&mut self, unit_ids: &[u32], order: Order, issuer: Issuer, when: When) {
        self.world
            .resource_mut::<PendingOrders>()
            .0
            .push(OrderRequest {
                units: unit_ids.to_vec(),
                order,
                issuer,
                when,
            });
    }

    /// Ground heights for many soldiers at once (the client knows the terrain).
    pub fn set_soldier_heights(&mut self, ids: &[u32], heights: &[f32]) {
        let by_id: HashMap<u32, f32> = ids.iter().copied().zip(heights.iter().copied()).collect();
        let mut q = self
            .world
            .query_filtered::<(&Soldier, &mut Transform), Without<PlayerControlled>>();
        for (s, mut t) in q.iter_mut(&mut self.world) {
            if let Some(y) = by_id.get(&s.id) {
                t.position[1] = *y;
            }
        }
    }

    pub fn clock(&self) -> SimClock {
        *self.world.resource::<SimClock>()
    }

    pub fn world(&self) -> &World {
        &self.world
    }

    pub fn world_mut(&mut self) -> &mut World {
        &mut self.world
    }

    /// Register gameplay systems that run once per tick.
    pub fn schedule_mut(&mut self) -> &mut Schedule {
        &mut self.schedule
    }

    /// Developer tool: run one tick system by system and say how long each
    /// took (milliseconds), in schedule order. Same effect as `step()`.
    pub fn profile_tick(&mut self) -> Vec<(&'static str, f64)> {
        use bevy_ecs::system::RunSystemOnce;
        let Some(tick_seconds) = self.config.tick_seconds() else {
            return Vec::new();
        };
        self.apply_player_report();
        self.world.resource_mut::<SimClock>().dt = tick_seconds;
        let mut out = Vec::new();
        macro_rules! timed {
            ($($name:literal => $system:path),* $(,)?) => {$(
                let t = std::time::Instant::now();
                let _ = self.world.run_system_once($system);
                out.push(($name, t.elapsed().as_secs_f64() * 1000.0));
            )*};
        }
        timed!(
            "run_missions" => systems::command::run_missions,
            "command_platoons" => systems::command::command_platoons,
            "command_sections" => systems::command::command_sections,
            "apply_orders" => systems::orders::apply_orders,
            "move_soldiers" => systems::orders::move_soldiers,
            "keep_on_ground" => systems::terrain::keep_on_ground,
            "engage" => systems::engage::engage,
            "reload_weapons" => systems::orders::reload_weapons,
            "fire_control" => systems::orders::fire_control,
            "resolve_shots" => systems::combat::resolve_shots,
            "recover_from_suppression" => systems::combat::recover_from_suppression,
            "report_fire_complete" => systems::orders::report_fire_complete,
            "report_in_position" => systems::orders::report_in_position,
            "watch_player_movement" => systems::player::watch_player_movement,
            "start_queued_orders" => systems::orders::start_queued_orders,
        );
        let mut clock = self.world.resource_mut::<SimClock>();
        clock.tick += 1;
        clock.elapsed += tick_seconds;
        out
    }

    /// The newest player report reaches the world (ignored while the AI is
    /// driving the player's body).
    fn apply_player_report(&mut self) {
        if let Some(r) = self.pending_player.take() {
            let mut e = self.world.entity_mut(self.player);
            if e.contains::<PlayerControlled>() {
                e.insert((r.transform, r.velocity, r.stance, r.gait));
            }
        }
    }

    fn run_tick(&mut self, tick_seconds: f64) {
        self.apply_player_report();
        {
            let mut clock = self.world.resource_mut::<SimClock>();
            clock.dt = tick_seconds;
        }
        self.schedule.run(&mut self.world);
        let mut clock = self.world.resource_mut::<SimClock>();
        clock.tick += 1;
        clock.elapsed += tick_seconds;
    }
}

/// Flat snapshot of one soldier (for the client, UI and debugging).
#[derive(Debug, Clone, PartialEq)]
pub struct SoldierInfo {
    pub id: u32,
    pub side: Side,
    pub veterancy: Veterancy,
    /// 0 (calm) to 1 (pinned).
    pub suppression: f32,
    pub name: String,
    pub rank: Rank,
    pub role: Role,
    pub unit_id: u32,
    pub unit_name: String,
    pub fire_team: Option<FireTeam>,
    pub slot: u8,
    pub is_player: bool,
    pub is_officer: bool,
    pub position: [f32; 3],
    pub yaw: f32,
    pub stance: Stance,
    pub health: f32,
    pub max_health: f32,
    pub life: LifeState,
    pub weapon_id: String,
    pub rounds_in_weapon: u32,
    pub magazines: Vec<u32>,
    pub reserve_rounds: u32,
    pub frag_grenades: u32,
    pub smoke_grenades: u32,
    pub field_dressings: u32,
    pub activity: Activity,
    pub fire_target: Option<[f32; 3]>,
    pub out_of_ammo: bool,
}

/// Flat snapshot of one unit.
#[derive(Debug, Clone, PartialEq)]
pub struct UnitInfo {
    pub id: u32,
    pub side: Side,
    pub controller: Controller,
    /// What the unit has been tasked to do, and how far it has got.
    pub task: Option<TaskKind>,
    pub task_stage: Option<TaskStage>,
    /// How its commander is carrying the task out (AI units with sub-units).
    pub playbook: Option<Playbook>,
    pub plan_phase: Option<PlanPhase>,
    /// The waypoints still to walk, if the unit is following a route.
    pub route: Vec<[f32; 3]>,
    /// Fire base positions and assault form-up its commander chose from the
    /// ground (attacks).
    pub fire_bases: Vec<[f32; 3]>,
    pub form_up: Option<[f32; 3]>,
    /// The formation the unit moves in.
    pub formation: Formation,
    /// Orders waiting until the current one is done, in order.
    pub queue: Vec<Order>,
    /// When the unit opens fire on its own.
    pub fire_mode: FireMode,
    /// The orders this kind of unit can be given (`Order::name`s).
    pub orders: &'static [&'static str],
    pub kind: UnitKind,
    pub name: String,
    pub callsign: String,
    pub parent_id: Option<u32>,
    pub leader_soldier_id: Option<u32>,
    /// Soldiers directly in this unit (squads).
    pub soldier_ids: Vec<u32>,
    /// Sub-units (platoons).
    pub child_unit_ids: Vec<u32>,
    pub order: Option<Order>,
    /// "holding", "moving", "in position", "firing", "out of ammo".
    pub status: &'static str,
    /// Rounds carried by the unit's soldiers (loaded + spare).
    pub rounds: u32,
}

fn soldier_rounds(world: &World, soldier: Entity) -> u32 {
    let Some(inv) = world.get::<Inventory>(soldier) else {
        return 0;
    };
    let loaded = inv
        .primary
        .and_then(|w| world.get::<WeaponState>(w))
        .and_then(|w| w.magazine)
        .unwrap_or(0);
    loaded + inv.reserve_rounds()
}

fn unit_status(world: &World, members: &[Entity], current: CurrentOrder) -> &'static str {
    // Only AI soldiers carry out orders (the player moves themselves).
    let ai: Vec<Entity> = members
        .iter()
        .copied()
        .filter(|e| world.get::<PlayerControlled>(*e).is_none())
        .collect();
    let moving = || {
        ai.iter()
            .any(|e| world.get::<MoveGoal>(*e).is_some_and(|g| g.0.is_some()))
    };
    if current.in_cover_since.is_some() {
        // Broke off a move under fire.
        return "taking cover";
    }
    match current.order {
        None => "idle",
        Some(Order::TakeCover { .. }) => {
            if moving() {
                "taking cover"
            } else {
                "in cover"
            }
        }
        Some(Order::MoveTo { .. } | Order::Perimeter { .. } | Order::Line { .. }) => {
            if moving() {
                "moving"
            } else {
                "in position"
            }
        }
        // Fire missions end (and the order clears) once everyone is done.
        Some(Order::FireAt { .. }) => "firing",
        // Never kept as the current order (they change a standing setting).
        Some(Order::SetFormation { .. } | Order::SetFireMode { .. }) => "idle",
    }
}

#[cfg(test)]
mod tests {
    use bevy_ecs::query::With;
    use bevy_ecs::resource::Resource;
    use bevy_ecs::system::{Query, ResMut};

    use crate::components::{
        Activity, Gait, Inventory, LifeState, PlayerControlled, PlayerReport, Rank, Role, Stance,
        Transform, UnitKind, Velocity, WeaponState,
    };
    use std::f32::consts::PI;

    use crate::components::{
        Area, Controller, FireMode, Formation, Mission, MissionKind, ObjectiveState, Plan, Soldier,
        Task,
    };
    use crate::components::{Issuer, Order, PlanPhase, Playbook, Side, TaskKind, TaskStage};
    use crate::events::SimEvent;
    use crate::formation::{FormationShape, Spacing};
    use bevy_ecs::entity::Entity;

    use super::{Sim, SimConfig};

    fn sim_at(hz: f64) -> Sim {
        Sim::new(SimConfig {
            tick_rate_hz: hz,
            ..Default::default()
        })
    }

    #[test]
    fn runs_whole_ticks_and_carries_remainder() {
        let mut sim = sim_at(10.0);
        assert_eq!(sim.update(0.25), 2);
        assert_eq!(sim.update(0.04), 0); // 0.09 accumulated: not a full tick yet
        assert_eq!(sim.update(0.02), 1);
        assert_eq!(sim.clock().tick, 3);
        assert!((sim.clock().elapsed - 0.3).abs() < 1e-9);
    }

    #[test]
    fn paused_runs_nothing_but_step_still_works() {
        let mut sim = sim_at(10.0);
        sim.config.paused = true;
        assert_eq!(sim.update(1.0), 0);
        sim.step();
        assert_eq!(sim.clock().tick, 1);
    }

    #[test]
    fn caps_ticks_after_a_hitch() {
        let mut sim = sim_at(60.0);
        sim.config.max_ticks_per_update = 4;
        assert_eq!(sim.update(10.0), 4);
        assert!(sim.update(0.0) == 0 && sim.alpha() <= 1.0);
    }

    #[test]
    fn time_scale_speeds_up_sim() {
        let mut sim = sim_at(10.0);
        sim.config.time_scale = 2.0;
        assert_eq!(sim.update(0.1), 2);
    }

    #[test]
    fn player_report_applies_on_next_tick() {
        let mut sim = sim_at(10.0);
        let r = PlayerReport {
            transform: Transform {
                position: [1.0, 2.0, 3.0],
                yaw: 0.5,
            },
            velocity: Velocity([3.0, 0.0, 4.0]),
            stance: Stance::Crouching,
            gait: Gait::Walk,
        };
        sim.report_player(r);
        assert_eq!(sim.player_state(), PlayerReport::default()); // not yet
        sim.update(0.1);
        assert_eq!(sim.player_state(), r);
        assert_eq!(sim.player_state().velocity.horizontal_speed(), 5.0);
    }

    #[test]
    fn systems_can_read_player() {
        #[derive(Resource, Default)]
        struct SeenX(f32);
        let mut sim = sim_at(10.0);
        sim.world_mut().init_resource::<SeenX>();
        sim.schedule_mut().add_systems(
            |q: Query<&Transform, With<PlayerControlled>>, mut seen: ResMut<SeenX>| {
                seen.0 = q.single().unwrap().position[0];
            },
        );
        sim.report_player(PlayerReport {
            transform: Transform {
                position: [42.0, 0.0, 0.0],
                yaw: 0.0,
            },
            ..Default::default()
        });
        sim.update(0.1);
        assert_eq!(sim.world().resource::<SeenX>().0, 42.0);
    }

    #[test]
    fn movement_change_sends_event_back() {
        let mut sim = sim_at(10.0);
        sim.update(0.1);
        assert!(
            sim.drain_events().is_empty(),
            "no event for the initial state"
        );

        sim.report_player(PlayerReport {
            stance: Stance::Prone,
            gait: Gait::Walk,
            ..Default::default()
        });
        sim.update(0.1);
        let events = sim.drain_events();
        assert!(matches!(
            events.as_slice(),
            [SimEvent::PlayerMovementChanged {
                stance: Stance::Prone,
                gait: Gait::Walk,
                ..
            }]
        ));

        // Same state again: nothing new.
        sim.report_player(PlayerReport {
            stance: Stance::Prone,
            gait: Gait::Walk,
            ..Default::default()
        });
        sim.update(0.1);
        assert!(sim.drain_events().is_empty());
    }

    #[test]
    fn platoon_has_hq_of_six_and_three_sections_of_ten() {
        let mut sim = sim_at(10.0);
        sim.spawn_platoon([0.0, 0.0, 0.0], 0.0);
        let units = sim.units();
        let platoon = units.iter().find(|u| u.kind == UnitKind::Platoon).unwrap();
        assert_eq!(platoon.child_unit_ids.len(), 4);
        let squads: Vec<_> = units
            .iter()
            .filter(|u| u.parent_id == Some(platoon.id))
            .collect();
        assert_eq!(
            squads
                .iter()
                .filter(|u| u.kind == UnitKind::PlatoonHeadquarters)
                .count(),
            1
        );
        assert_eq!(
            squads
                .iter()
                .filter(|u| u.kind == UnitKind::RifleSection)
                .count(),
            3
        );
        for sq in &squads {
            let expected = if sq.kind == UnitKind::PlatoonHeadquarters {
                6
            } else {
                10
            };
            assert_eq!(sq.soldier_ids.len(), expected, "{}", sq.name);
            assert_eq!(sq.leader_soldier_id, Some(sq.soldier_ids[0]));
        }
        assert_eq!(sim.soldiers().len(), 36);
    }

    #[test]
    fn player_is_platoon_commander_and_only_officer() {
        let mut sim = sim_at(10.0);
        sim.spawn_platoon([0.0, 0.0, 0.0], 0.0);
        let soldiers = sim.soldiers();
        let players: Vec<_> = soldiers.iter().filter(|s| s.is_player).collect();
        assert_eq!(players.len(), 1);
        assert_eq!(players[0].role, Role::PlatoonCommander);
        assert_eq!(players[0].rank, Rank::Lieutenant);
        assert!(players[0].is_officer);
        assert_eq!(soldiers.iter().filter(|s| s.is_officer).count(), 1);
        let platoon = sim
            .units()
            .into_iter()
            .find(|u| u.kind == UnitKind::Platoon)
            .unwrap();
        assert_eq!(platoon.leader_soldier_id, Some(players[0].id));
    }

    #[test]
    fn everyone_has_an_m16a2_and_basic_load() {
        let mut sim = sim_at(10.0);
        sim.spawn_platoon([0.0, 0.0, 0.0], 0.0);
        for s in sim.soldiers() {
            // Only the officer's rifle carries the 2.5x optic.
            let rifle = if s.role == Role::PlatoonCommander {
                "m16a2_optic"
            } else {
                "m16a2"
            };
            assert_eq!(s.weapon_id, rifle, "{:?}", s.role);
            assert_eq!(s.rounds_in_weapon, 30);
            assert_eq!(s.magazines, vec![30; 6]);
            assert_eq!(s.reserve_rounds, 180);
            assert_eq!(s.life, LifeState::Healthy);
            assert_eq!(s.health, 100.0);
        }
    }

    #[test]
    fn formation_faces_yaw_and_spreads_out() {
        let mut sim = sim_at(10.0);
        sim.spawn_platoon([100.0, 5.0, 50.0], 0.0);
        let soldiers = sim.soldiers();
        // yaw 0 looks down -Z, so the rifle squads (ahead) have smaller z.
        let ahead = soldiers
            .iter()
            .filter(|s| s.unit_name.contains("Section"))
            .all(|s| s.position[2] < 50.0);
        assert!(ahead);
        let mut seen = std::collections::HashSet::new();
        for s in soldiers.iter().filter(|s| !s.is_player) {
            assert!(
                seen.insert(((s.position[0] * 10.0) as i32, (s.position[2] * 10.0) as i32)),
                "two soldiers share a spot"
            );
        }
    }

    #[test]
    fn resupply_refills_every_spare_magazine() {
        let mut sim = Sim::default();
        sim.spawn_platoon([0.0; 3], 0.0);
        for _ in 0..7 {
            sim.report_player_rounds(0);
            sim.player_reload();
        }
        let before = sim.soldiers().into_iter().find(|s| s.is_player).unwrap();
        assert!(before.magazines.is_empty(), "spent every spare first");

        assert_eq!(sim.player_resupply(), Some(6));
        let after = sim.soldiers().into_iter().find(|s| s.is_player).unwrap();
        assert_eq!(after.magazines, vec![30; 6]);
        assert_eq!(after.rounds_in_weapon, before.rounds_in_weapon);
        assert!(
            sim.drain_events()
                .iter()
                .any(|e| matches!(e, SimEvent::Resupplied { magazines: 6, .. }))
        );
    }

    #[test]
    fn reload_takes_fullest_spare_and_keeps_partial() {
        let mut sim = sim_at(10.0);
        sim.spawn_platoon([0.0, 0.0, 0.0], 0.0);
        sim.report_player_rounds(12);
        assert_eq!(sim.player_reload(), Some(30));
        let me = sim.soldiers().into_iter().find(|s| s.is_player).unwrap();
        assert_eq!(me.rounds_in_weapon, 30);
        assert_eq!(me.magazines.len(), 6); // 5 full + the partial 12
        assert!(me.magazines.contains(&12));
        // Empty magazines are dropped, and you run out eventually.
        for _ in 0..10 {
            sim.report_player_rounds(0);
            sim.player_reload();
        }
        assert_eq!(sim.player_reload(), None);
    }

    #[test]
    fn height_updates_ai_but_not_player() {
        let mut sim = sim_at(10.0);
        sim.spawn_platoon([0.0, 0.0, 0.0], 0.0);
        let soldiers = sim.soldiers();
        let ai = soldiers.iter().find(|s| !s.is_player).unwrap().id;
        let me = soldiers.iter().find(|s| s.is_player).unwrap().id;
        assert!(sim.set_soldier_height(ai, 12.5));
        assert!(!sim.set_soldier_height(me, 99.0));
        assert_eq!(
            sim.soldiers().iter().find(|s| s.id == ai).unwrap().position[1],
            12.5
        );
    }

    #[test]
    fn units_use_canadian_names_and_ranks() {
        let mut sim = sim_at(10.0);
        sim.spawn_platoon([0.0, 0.0, 0.0], 0.0);
        let names: Vec<String> = sim
            .units()
            .into_iter()
            .map(|u| format!("{} {}", u.name, u.callsign))
            .collect();
        assert_eq!(
            names,
            [
                "1 Platoon 11",
                "Platoon HQ 11",
                "1 Section 11A",
                "2 Section 11B",
                "3 Section 11C"
            ]
        );
        let soldiers = sim.soldiers();
        let sect_comds = soldiers
            .iter()
            .filter(|s| s.role == Role::SectionCommander && s.rank == Rank::Sergeant);
        assert_eq!(sect_comds.count(), 3);
        assert!(
            soldiers
                .iter()
                .any(|s| s.role == Role::PlatoonWarrant && s.rank == Rank::WarrantOfficer)
        );
    }

    fn unit_id(sim: &mut Sim, name: &str) -> u32 {
        sim.units().into_iter().find(|u| u.name == name).unwrap().id
    }

    fn run_seconds(sim: &mut Sim, s: f64) -> Vec<SimEvent> {
        let mut events = Vec::new();
        let ticks = (s * sim.config.tick_rate_hz).round() as u32;
        for _ in 0..ticks {
            sim.step();
            events.extend(sim.drain_events());
        }
        events
    }

    #[test]
    fn move_order_walks_section_into_formation_and_reports() {
        let mut sim = sim_at(30.0);
        sim.spawn_platoon([0.0, 0.0, 0.0], 0.0);
        let s1 = unit_id(&mut sim, "1 Section");
        sim.order_move(&[s1], [10.0, 0.0, -100.0], 0.0);
        let events = run_seconds(&mut sim, 1.0);
        assert!(events.iter().any(|e| matches!(e, SimEvent::OrderAcknowledged { unit_id, order: "move", .. } if *unit_id == s1)));
        assert_eq!(
            sim.units().iter().find(|u| u.id == s1).unwrap().status,
            "moving"
        );
        let events = run_seconds(&mut sim, 60.0);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, SimEvent::UnitInPosition { unit_id, .. } if *unit_id == s1))
        );
        // Arrived: the move order is done and the section is idle.
        let u = sim.units().into_iter().find(|u| u.id == s1).unwrap();
        assert_eq!((u.order, u.status), (None, "idle"));
        // The section's centre is on the target, its commander at the point
        // of the arrowhead (ahead, so further north: -Z).
        let section: Vec<_> = sim
            .soldiers()
            .into_iter()
            .filter(|s| s.unit_id == s1)
            .collect();
        let n = section.len() as f32;
        let (cx, cz) = section.iter().fold((0.0, 0.0), |a, s| {
            (a.0 + s.position[0] / n, a.1 + s.position[2] / n)
        });
        assert!(
            (cx - 10.0).abs() < 0.01 && (cz - -100.0).abs() < 0.01,
            "{cx} {cz}"
        );
        let sc = section.iter().find(|s| s.slot == 0).unwrap();
        assert!(
            (sc.position[0] - 10.0).abs() < 0.01 && sc.position[2] < -100.0,
            "{:?}",
            sc.position
        );
        assert_eq!(sc.activity, Activity::Idle);
    }

    #[test]
    fn group_move_keeps_sections_apart() {
        let mut sim = sim_at(30.0);
        sim.spawn_platoon([0.0, 0.0, 0.0], 0.0);
        let ids: Vec<u32> = ["1 Section", "2 Section", "3 Section"]
            .iter()
            .map(|n| unit_id(&mut sim, n))
            .collect();
        sim.order_move(&ids, [0.0, 0.0, -150.0], 0.0);
        run_seconds(&mut sim, 80.0);
        let comds: Vec<[f32; 3]> = sim
            .soldiers()
            .into_iter()
            .filter(|s| s.role == Role::SectionCommander)
            .map(|s| s.position)
            .collect();
        // Started 35 m apart left/centre/right; still roughly 35 m apart.
        assert!(
            (comds[0][0] - -35.0).abs() < 2.0
                && comds[1][0].abs() < 2.0
                && (comds[2][0] - 35.0).abs() < 2.0,
            "{comds:?}"
        );
    }

    #[test]
    fn hq_order_never_moves_the_player() {
        let mut sim = sim_at(30.0);
        sim.spawn_platoon([0.0, 0.0, 0.0], 0.0);
        let hq = unit_id(&mut sim, "Platoon HQ");
        sim.order_move(&[hq], [50.0, 0.0, 50.0], 0.0);
        run_seconds(&mut sim, 30.0);
        let me = sim.soldiers().into_iter().find(|s| s.is_player).unwrap();
        assert_eq!(me.position, [0.0, 0.0, 0.0]);
    }

    /// Rounds fired per soldier id, from `ShotFired` events.
    fn shots_by_soldier(events: &[SimEvent]) -> std::collections::HashMap<u32, u32> {
        let mut out = std::collections::HashMap::new();
        for e in events {
            if let SimEvent::ShotFired {
                soldier_id, rounds, ..
            } = e
            {
                *out.entry(*soldier_id).or_insert(0) += rounds;
            }
        }
        out
    }

    /// Set what an AI soldier has loaded and in their pouches.
    fn set_ammo(sim: &mut Sim, soldier_id: u32, loaded: u32, spares: Vec<u32>) {
        let e = sim.soldier_entity(soldier_id).unwrap();
        let w = sim.world().get::<Inventory>(e).unwrap().primary.unwrap();
        sim.world_mut().get_mut::<Inventory>(e).unwrap().magazines = spares;
        sim.world_mut().get_mut::<WeaponState>(w).unwrap().magazine = Some(loaded);
    }

    #[test]
    fn fire_mission_is_one_magazine_per_soldier_then_idle() {
        let mut sim = sim_at(30.0);
        sim.spawn_platoon([0.0, 0.0, 0.0], 0.0);
        let s2 = unit_id(&mut sim, "2 Section");
        let members: Vec<u32> = sim
            .soldiers()
            .into_iter()
            .filter(|s| s.unit_id == s2)
            .map(|s| s.id)
            .collect();
        let before = sim.units().iter().find(|u| u.id == s2).unwrap().rounds;
        sim.order_fire_at(&[s2], [0.0, 0.0, -200.0]);

        let events = run_seconds(&mut sim, 2.0);
        assert_eq!(
            sim.units().iter().find(|u| u.id == s2).unwrap().status,
            "firing"
        );
        let mut all = events;
        all.extend(run_seconds(&mut sim, 120.0));

        // Everyone fired exactly one magazine (30 rounds), no more.
        let shots = shots_by_soldier(&all);
        for id in &members {
            assert_eq!(shots.get(id), Some(&30), "soldier {id}");
        }
        let after = sim.units().iter().find(|u| u.id == s2).unwrap().rounds;
        assert_eq!(before - after, 30 * members.len() as u32);

        // Then the unit reported and went idle.
        assert!(
            all.iter().any(
                |e| matches!(e, SimEvent::FireMissionComplete { unit_id, .. } if *unit_id == s2)
            )
        );
        let u = sim.units().into_iter().find(|u| u.id == s2).unwrap();
        assert_eq!((u.order, u.status), (None, "idle"));
        for s in sim.soldiers().into_iter().filter(|s| s.unit_id == s2) {
            assert_eq!(
                (s.activity, s.fire_target),
                (Activity::Idle, None),
                "{}",
                s.name
            );
            // Everyone faced the target (yaw 0 = looking down -Z).
            assert!(s.yaw.abs() < 0.4, "{} faces {}", s.name, s.yaw);
        }
    }

    #[test]
    fn partly_used_magazine_is_swapped_to_finish_the_mission() {
        let mut sim = sim_at(30.0);
        sim.spawn_platoon([0.0, 0.0, 0.0], 0.0);
        let s1 = unit_id(&mut sim, "1 Section");
        let rifleman = sim
            .soldiers()
            .into_iter()
            .find(|s| s.unit_id == s1 && s.role == Role::Rifleman)
            .unwrap()
            .id;
        set_ammo(&mut sim, rifleman, 10, vec![30, 30]);
        sim.order_fire_at(&[s1], [0.0, 0.0, -150.0]);
        let events = run_seconds(&mut sim, 120.0);
        assert_eq!(shots_by_soldier(&events).get(&rifleman), Some(&30));
        assert!(events.iter().any(
            |e| matches!(e, SimEvent::Reloaded { soldier_id, .. } if *soldier_id == rifleman)
        ));
    }

    /// Rounds in an AI soldier's rifle.
    fn loaded(sim: &mut Sim, soldier_id: u32) -> Option<u32> {
        let e = sim.soldier_entity(soldier_id).unwrap();
        let w = sim.world().get::<Inventory>(e).unwrap().primary.unwrap();
        sim.world().get::<WeaponState>(w).unwrap().magazine
    }

    #[test]
    fn empty_rifles_are_reloaded_even_when_idle() {
        let mut sim = sim_at(30.0);
        sim.spawn_platoon([0.0, 0.0, 0.0], 0.0);
        let s1 = unit_id(&mut sim, "1 Section");
        let id = sim
            .soldiers()
            .into_iter()
            .find(|s| s.unit_id == s1 && !s.is_player)
            .unwrap()
            .id;
        // Fired dry, no order: reloads within the magazine-change time.
        set_ammo(&mut sim, id, 0, vec![30, 12]);
        let events = run_seconds(&mut sim, 1.0);
        let me = sim.soldiers().into_iter().find(|s| s.id == id).unwrap();
        assert_eq!(me.activity, Activity::Reloading);
        assert!(
            events
                .iter()
                .all(|e| !matches!(e, SimEvent::Reloaded { .. }))
        );
        let events = run_seconds(&mut sim, 3.0);
        assert!(events.iter().any(
            |e| matches!(e, SimEvent::Reloaded { soldier_id, rounds: 30, .. } if *soldier_id == id)
        ));
        assert_eq!(loaded(&mut sim, id), Some(30));
        let me = sim.soldiers().into_iter().find(|s| s.id == id).unwrap();
        assert_eq!(me.activity, Activity::Idle);

        // A part-full rifle is left alone; one with no spares stays empty.
        set_ammo(&mut sim, id, 4, vec![30]);
        run_seconds(&mut sim, 5.0);
        assert_eq!(loaded(&mut sim, id), Some(4));
        set_ammo(&mut sim, id, 0, vec![]);
        run_seconds(&mut sim, 5.0);
        assert_eq!(loaded(&mut sim, id), Some(0));
    }

    #[test]
    fn soldiers_reload_after_a_fire_mission_empties_the_rifle() {
        let mut sim = sim_at(30.0);
        sim.spawn_platoon([0.0, 0.0, 0.0], 0.0);
        let s2 = unit_id(&mut sim, "2 Section");
        let ids: Vec<u32> = sim
            .soldiers()
            .into_iter()
            .filter(|s| s.unit_id == s2)
            .map(|s| s.id)
            .collect();
        sim.order_fire_at(&[s2], [0.0, 0.0, -100.0]);
        let events = run_seconds(&mut sim, 90.0);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, SimEvent::FireMissionComplete { .. }))
        );
        // One magazine each was fired, and everyone has loaded a fresh one.
        for id in ids {
            assert_eq!(loaded(&mut sim, id), Some(30), "soldier {id}");
        }
    }

    #[test]
    fn soldiers_run_dry_and_say_so() {
        let mut sim = sim_at(30.0);
        sim.spawn_platoon([0.0, 0.0, 0.0], 0.0);
        let s3 = unit_id(&mut sim, "3 Section");
        let ids: Vec<u32> = sim
            .soldiers()
            .into_iter()
            .filter(|s| s.unit_id == s3)
            .map(|s| s.id)
            .collect();
        for id in &ids {
            set_ammo(&mut sim, *id, 5, vec![]);
        }
        sim.order_fire_at(&[s3], [0.0, 0.0, -100.0]);
        let events = run_seconds(&mut sim, 60.0);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, SimEvent::OutOfAmmo { .. }))
        );
        // Running dry also ends the mission.
        assert!(
            events
                .iter()
                .any(|e| matches!(e, SimEvent::FireMissionComplete { .. }))
        );
        let u = sim.units().into_iter().find(|u| u.id == s3).unwrap();
        assert_eq!((u.rounds, u.status), (0, "idle"));
    }

    #[test]
    fn new_order_replaces_fire_with_move() {
        let mut sim = sim_at(30.0);
        sim.spawn_platoon([0.0, 0.0, 0.0], 0.0);
        let s1 = unit_id(&mut sim, "1 Section");
        sim.order_fire_at(&[s1], [0.0, 0.0, -100.0]);
        run_seconds(&mut sim, 5.0);
        sim.order_move(&[s1], [0.0, 0.0, 40.0], std::f32::consts::PI);
        let events = run_seconds(&mut sim, 40.0);
        let late_shots = events
            .iter()
            .skip(5)
            .filter(|e| matches!(e, SimEvent::ShotFired { .. }))
            .count();
        assert_eq!(late_shots, 0);
        assert_eq!(
            sim.units().iter().find(|u| u.id == s1).unwrap().status,
            "idle"
        );
    }

    /// A Red AI platoon 300 m north of the origin, tasked to attack it.
    fn enemy_attacking(seed: u64) -> (Sim, u32) {
        let mut sim = sim_at(30.0);
        sim.world_mut()
            .insert_resource(crate::rng::SimRng::new(seed));
        let enemy = sim.spawn_ai_platoon(Side::Red, "Enemy", "E1", [0.0, 0.0, -300.0], PI);
        assert!(sim.assign_task(
            enemy,
            TaskKind::Attack {
                objective: [0.0, 0.0, 0.0],
            },
        ));
        (sim, enemy)
    }

    #[test]
    fn ai_platoon_plans_attacks_and_consolidates() {
        let (mut sim, enemy) = enemy_attacking(1985);
        let events = run_seconds(&mut sim, 400.0);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, SimEvent::PlanMade { unit_id, .. } if *unit_id == enemy)),
            "no plan"
        );
        assert!(
            events.iter().any(
                |e| matches!(e, SimEvent::TaskComplete { unit_id, task: "attack", .. } if *unit_id == enemy)
            ),
            "attack never finished"
        );
        let units = sim.units();
        let platoon = units.iter().find(|u| u.id == enemy).unwrap();
        assert_eq!(platoon.task_stage, Some(TaskStage::Done));
        assert_eq!(platoon.plan_phase, Some(PlanPhase::Consolidate));
        // Every section holds a defensive position near the objective.
        for u in units.iter().filter(|u| u.parent_id == Some(enemy)) {
            assert!(
                matches!(u.task, Some(TaskKind::Defend { .. })),
                "{} {:?}",
                u.name,
                u.task
            );
            assert_eq!(u.task_stage, Some(TaskStage::InPosition), "{}", u.name);
        }
        for s in sim.soldiers() {
            let d = (s.position[0].powi(2) + s.position[2].powi(2)).sqrt();
            assert!(d < 70.0, "{} is {d:.0} m from the objective", s.name);
            assert_eq!(s.side, Side::Red);
        }
    }

    #[test]
    fn fire_base_suppresses_before_the_assault_goes_in() {
        // Find a seed where the commander picks a fire base.
        let (mut sim, enemy) = (1..50)
            .map(enemy_attacking)
            .find_map(|(mut sim, e)| {
                sim.step();
                sim.step();
                let fb = sim.units().into_iter().find(|u| u.id == e)?.playbook;
                (fb == Some(Playbook::FireBaseAssault)).then_some((sim, e))
            })
            .expect("some seed picks a fire base");
        let events = run_seconds(&mut sim, 400.0);
        let shots = events
            .iter()
            .filter(|e| matches!(e, SimEvent::ShotFired { .. }))
            .count();
        assert!(shots > 20, "fire base fired only {shots} times");
        assert!(
            events
                .iter()
                .any(|e| matches!(e, SimEvent::TaskComplete { unit_id, .. } if *unit_id == enemy))
        );
    }

    #[test]
    fn different_seeds_choose_different_playbooks() {
        let mut seen = std::collections::HashSet::new();
        for seed in 1..30 {
            let (mut sim, enemy) = enemy_attacking(seed);
            sim.step();
            sim.step();
            let u = sim.units().into_iter().find(|u| u.id == enemy).unwrap();
            seen.insert(u.playbook.unwrap());
        }
        assert!(seen.contains(&Playbook::FireBaseAssault) && seen.contains(&Playbook::TwoUp));
    }

    #[test]
    fn sides_cannot_command_each_other() {
        let (mut sim, enemy) = enemy_attacking(7);
        sim.spawn_platoon([0.0, 0.0, 0.0], 0.0);
        let enemy_section = sim
            .units()
            .into_iter()
            .find(|u| u.parent_id == Some(enemy))
            .unwrap()
            .id;
        // The player tries to order an enemy section: ignored.
        sim.order_move(&[enemy_section], [100.0, 0.0, 100.0], 0.0);
        // The AI tries to order the player's section: ignored.
        let mine = sim
            .units()
            .into_iter()
            .find(|u| u.side == Side::Blue && u.name == "1 Section")
            .unwrap()
            .id;
        sim.queue_order(
            &[mine],
            Order::MoveTo {
                target: [-100.0, 0.0, 0.0],
                facing: 0.0,
            },
            Issuer::Ai,
        );
        let events = run_seconds(&mut sim, 1.0);
        let acked: Vec<u32> = events
            .iter()
            .filter_map(|e| match e {
                SimEvent::OrderAcknowledged { unit_id, .. } => Some(*unit_id),
                _ => None,
            })
            .collect();
        assert!(!acked.contains(&mine), "AI commanded the player's section");
        let u = sim
            .units()
            .into_iter()
            .find(|u| u.id == enemy_section)
            .unwrap();
        assert_ne!(
            u.order,
            Some(Order::MoveTo {
                target: [100.0, 0.0, 100.0],
                facing: 0.0
            }),
            "player commanded an enemy section"
        );
        assert_eq!(sim.player_side(), Side::Blue);
    }

    /// Width (across `facing` = north) and depth of a unit's soldiers.
    fn extent(sim: &mut Sim, unit: u32) -> (f32, f32) {
        let pts: Vec<[f32; 3]> = sim
            .soldiers()
            .into_iter()
            .filter(|s| s.unit_id == unit)
            .map(|s| s.position)
            .collect();
        let span = |i: usize| {
            let lo = pts.iter().map(|p| p[i]).fold(f32::MAX, f32::min);
            let hi = pts.iter().map(|p| p[i]).fold(f32::MIN, f32::max);
            hi - lo
        };
        (span(0), span(2))
    }

    #[test]
    fn halted_section_reforms_where_it_stands() {
        let mut sim = sim_at(30.0);
        sim.spawn_platoon([0.0, 0.0, 0.0], 0.0);
        let s1 = unit_id(&mut sim, "1 Section");
        sim.order_formation(&[s1], FormationShape::ExtendedLine, Spacing::Close);
        let events = run_seconds(&mut sim, 1.0);
        assert!(events.iter().any(|e| matches!(e, SimEvent::OrderAcknowledged { unit_id, order: "formation", .. } if *unit_id == s1)));
        run_seconds(&mut sim, 30.0);
        let u = sim.units().into_iter().find(|u| u.id == s1).unwrap();
        assert_eq!(
            u.formation,
            Formation {
                shape: FormationShape::ExtendedLine,
                spacing: Spacing::Close
            }
        );
        assert_eq!((u.order, u.status), (None, "idle"));
        // Ten soldiers 3 m apart in one rank, facing north.
        let (width, depth) = extent(&mut sim, s1);
        assert!(
            (width - 27.0).abs() < 0.1 && depth < 0.1,
            "{width} x {depth}"
        );
    }

    #[test]
    fn moving_section_reforms_on_the_way_and_keeps_its_target() {
        let mut sim = sim_at(30.0);
        sim.spawn_platoon([0.0, 0.0, 0.0], 0.0);
        let s1 = unit_id(&mut sim, "1 Section");
        let target = [0.0, 0.0, -80.0];
        sim.order_move(&[s1], target, 0.0);
        run_seconds(&mut sim, 2.0);
        sim.order_formation(&[s1], FormationShape::SingleFile, Spacing::Open);
        run_seconds(&mut sim, 1.0);
        let u = sim.units().into_iter().find(|u| u.id == s1).unwrap();
        assert_eq!(
            u.order,
            Some(Order::MoveTo {
                target,
                facing: 0.0
            })
        );
        run_seconds(&mut sim, 60.0);
        // One man wide, nine 7 m gaps deep.
        let (width, depth) = extent(&mut sim, s1);
        assert!(
            width < 0.1 && (depth - 63.0).abs() < 0.1,
            "{width} x {depth}"
        );
    }

    #[test]
    fn firing_section_keeps_firing_after_a_formation_change() {
        let mut sim = sim_at(30.0);
        sim.spawn_platoon([0.0, 0.0, 0.0], 0.0);
        let s1 = unit_id(&mut sim, "1 Section");
        sim.order_fire_at(&[s1], [0.0, 0.0, -200.0]);
        run_seconds(&mut sim, 0.5);
        sim.order_formation(&[s1], FormationShape::Diamond, Spacing::Close);
        run_seconds(&mut sim, 0.5);
        let u = sim.units().into_iter().find(|u| u.id == s1).unwrap();
        assert!(
            matches!(u.order, Some(Order::FireAt { .. })),
            "{:?}",
            u.order
        );
        assert_eq!(u.formation.shape, FormationShape::Diamond);
    }

    #[test]
    fn player_cannot_change_enemy_formation() {
        let (mut sim, enemy) = enemy_attacking(7);
        let section = sim
            .units()
            .into_iter()
            .find(|u| u.parent_id == Some(enemy))
            .unwrap()
            .id;
        run_seconds(&mut sim, 1.0);
        let before = sim.units().into_iter().find(|u| u.id == section).unwrap();
        sim.order_formation(&[section], FormationShape::SingleFile, Spacing::Close);
        run_seconds(&mut sim, 1.0);
        let after = sim.units().into_iter().find(|u| u.id == section).unwrap();
        assert_eq!(before.formation, after.formation);
        assert_ne!(after.formation.shape, FormationShape::SingleFile);
    }

    #[test]
    fn ai_attacks_in_extended_line() {
        let (mut sim, enemy) = enemy_attacking(7);
        // Sections form up first; check each one while it moves to attack.
        let mut seen = 0;
        for _ in 0..300 {
            run_seconds(&mut sim, 1.0);
            for u in sim.units().into_iter().filter(|u| {
                u.parent_id == Some(enemy)
                    && matches!(u.task, Some(TaskKind::Attack { .. }))
                    && u.task_stage == Some(TaskStage::Moving)
            }) {
                assert_eq!(
                    u.formation.shape,
                    FormationShape::ExtendedLine,
                    "{}",
                    u.name
                );
                seen += 1;
            }
        }
        assert!(seen > 0, "no section ever attacked");
    }

    #[test]
    fn formation_survives_save_and_load() {
        let mut sim = sim_at(30.0);
        sim.spawn_platoon([0.0, 0.0, 0.0], 0.0);
        let s2 = unit_id(&mut sim, "2 Section");
        sim.order_formation(&[s2], FormationShape::Spearhead, Spacing::Close);
        run_seconds(&mut sim, 1.0);
        let save = sim.to_save();
        let json = serde_json::to_string(&save).unwrap();
        let back: crate::save::SaveGame = serde_json::from_str(&json).unwrap();
        let mut loaded = Sim::from_save(sim.config, &back);
        let u = loaded.units().into_iter().find(|u| u.id == s2).unwrap();
        assert_eq!(
            u.formation,
            Formation {
                shape: FormationShape::Spearhead,
                spacing: Spacing::Close
            }
        );
    }

    fn objective_states(sim: &mut Sim, unit: u32) -> Vec<ObjectiveState> {
        sim.mission(unit)
            .unwrap()
            .objectives
            .iter()
            .map(|o| o.state)
            .collect()
    }

    fn my_platoon(sim: &mut Sim) -> u32 {
        sim.units()
            .into_iter()
            .find(|u| u.side == Side::Blue && u.kind == UnitKind::Platoon)
            .unwrap()
            .id
    }

    fn attack_area(z: f32) -> Mission {
        Mission::new(
            "Assault and capture the copse",
            MissionKind::AttackArea {
                area: Area {
                    name: "the copse".into(),
                    centre: [0.0, 0.0, z],
                    radius: 40.0,
                },
            },
        )
    }

    fn names_of(events: &[SimEvent], started: bool) -> Vec<String> {
        events
            .iter()
            .filter_map(|e| match e {
                SimEvent::ObjectiveStarted { objective, .. } if started => Some(objective.clone()),
                SimEvent::ObjectiveComplete { objective, .. } if !started => {
                    Some(objective.clone())
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn an_attack_is_planned_at_once_then_clears_and_captures() {
        let mut sim = sim_at(30.0);
        let p = sim.spawn_ai_platoon(Side::Blue, "Ally", "21", [0.0, 0.0, 0.0], 0.0);
        sim.assign_mission(p, attack_area(-400.0)).unwrap();
        // No form-up point first: within a couple of seconds the attack is
        // planned and every section has its part.
        let mut events = run_seconds(&mut sim, 2.0);
        let m = sim.mission(p).unwrap();
        let kinds: Vec<&str> = m.objectives.iter().map(|o| o.kind.name()).collect();
        assert_eq!(kinds, ["clear", "capture"]);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, SimEvent::PlanMade { unit_id, .. } if *unit_id == p))
        );
        let sections: Vec<_> = sim
            .units()
            .into_iter()
            .filter(|u| u.parent_id == Some(p) && u.kind == UnitKind::RifleSection)
            .collect();
        assert!(sections.iter().all(|u| u.task.is_some()), "{sections:?}");

        events.extend(run_seconds(&mut sim, 298.0));
        // Nobody holds the copse, so it is clear at once; the commander walks
        // in to capture it.
        assert_eq!(
            names_of(&events, false),
            ["Clear the copse of enemy", "Capture the copse"]
        );
        assert!(events.iter().any(|e| matches!(e, SimEvent::MissionComplete { mission, .. } if mission == "Assault and capture the copse")));
        let u = sim.units().into_iter().find(|u| u.id == p).unwrap();
        assert!(matches!(u.task, Some(TaskKind::Defend { .. })));
    }

    #[test]
    fn clearing_waits_until_the_enemy_in_the_area_are_down() {
        let mut sim = sim_at(30.0);
        let p = sim.spawn_ai_platoon(Side::Blue, "Ally", "21", [0.0, 0.0, 0.0], 0.0);
        sim.assign_mission(p, attack_area(-400.0)).unwrap();
        sim.spawn_ai_platoon(Side::Red, "Enemy", "E1", [0.0, 0.0, -400.0], PI);
        let mut events = Vec::new();
        for _ in 0..200 {
            events.extend(run_seconds(&mut sim, 1.0));
            if names_of(&events, true)
                .iter()
                .any(|n| n.starts_with("Clear"))
            {
                break;
            }
        }
        events.extend(run_seconds(&mut sim, 10.0));
        assert_eq!(
            sim.mission(p).unwrap().current().unwrap().id,
            "clear",
            "cleared with the enemy still there"
        );
        // Every enemy goes down: the area is clear.
        let reds: Vec<Entity> = sim
            .world_mut()
            .query::<(Entity, &Side, &Soldier)>()
            .iter(sim.world())
            .filter(|(_, side, _)| **side == Side::Red)
            .map(|(e, _, _)| e)
            .collect();
        for e in reds {
            sim.world_mut().entity_mut(e).insert(LifeState::Dead);
        }
        let events = run_seconds(&mut sim, 1.0);
        assert!(names_of(&events, false).contains(&"Clear the copse of enemy".to_string()));
    }

    #[test]
    fn a_defence_occupies_then_holds() {
        let mut sim = sim_at(30.0);
        let p = sim.spawn_ai_platoon(Side::Blue, "Ally", "21", [0.0, 0.0, 0.0], 0.0);
        let mission = Mission::new(
            "Hold the crossroads",
            MissionKind::DefendArea {
                area: Area {
                    name: "the crossroads".into(),
                    centre: [0.0, 0.0, -100.0],
                    radius: 50.0,
                },
                facing: 0.0,
            },
        );
        sim.assign_mission(p, mission).unwrap();
        let events = run_seconds(&mut sim, 150.0);
        assert_eq!(names_of(&events, false), ["Occupy the crossroads"]);
        let m = sim.mission(p).unwrap();
        assert_eq!(m.current().unwrap().id, "hold");
        assert!(!m.is_complete());
        // Holding kept the same defence (no second plan).
        let plans = events
            .iter()
            .filter(|e| matches!(e, SimEvent::PlanMade { unit_id, .. } if *unit_id == p))
            .count();
        assert_eq!(plans, 1);
    }

    #[test]
    fn hill_map_gives_each_side_an_area_mission() {
        let mut sim = sim_at(30.0);
        sim.start_map("hill").unwrap();
        let p = my_platoon(&mut sim);
        run_seconds(&mut sim, 1.0);
        let m = sim.mission(p).unwrap();
        assert_eq!(m.briefing, "Assault and capture the hilltop");
        // Straight into the attack: no form-up point to walk to first.
        assert_eq!(m.current().unwrap().id, "clear");
        let u = sim.units().into_iter().find(|u| u.id == p).unwrap();
        assert!(matches!(u.task, Some(TaskKind::Attack { .. })));
        assert_eq!(u.controller, Controller::Player);
        let red = sim
            .units()
            .into_iter()
            .find(|u| u.side == Side::Red && u.kind == UnitKind::Platoon)
            .unwrap();
        let rm = sim.mission(red.id).unwrap();
        assert!(matches!(rm.kind, MissionKind::DefendArea { .. }));
        assert_eq!(rm.current().unwrap().id, "occupy");
    }

    #[test]
    fn a_full_platoon_sometimes_attacks_with_two_fire_bases_and_a_flank() {
        let mut seen = false;
        for seed in 0..40 {
            let mut sim = sim_at(30.0);
            sim.world_mut()
                .insert_resource(crate::rng::SimRng::new(seed));
            let p = sim.spawn_ai_platoon(Side::Red, "Enemy", "E1", [0.0, 0.0, -300.0], PI);
            sim.assign_task(
                p,
                TaskKind::Attack {
                    objective: [0.0; 3],
                },
            );
            run_seconds(&mut sim, 1.0);
            let u = sim.units().into_iter().find(|u| u.id == p).unwrap();
            if u.playbook != Some(Playbook::FlankingAttack) {
                continue;
            }
            seen = true;
            // Two sections support by fire; one moves out to the flank.
            let tasks: Vec<TaskKind> = sim
                .units()
                .into_iter()
                .filter(|s| s.parent_id == Some(p) && s.kind == UnitKind::RifleSection)
                .filter_map(|s| s.task)
                .collect();
            let support = tasks
                .iter()
                .filter(|t| matches!(t, TaskKind::SupportByFire { .. }))
                .count();
            assert_eq!(support, 2, "{tasks:?}");
            let flank = tasks
                .iter()
                .find_map(|t| match t {
                    TaskKind::MoveTo { position, .. } => Some(*position),
                    _ => None,
                })
                .unwrap();
            assert!(flank[0].abs() > 100.0, "not out on a flank: {flank:?}");
            break;
        }
        assert!(seen, "no seed chose a flanking attack");
    }

    #[test]
    fn sections_finish_the_players_orders_before_the_ai_takes_them() {
        use crate::components::FinishingOrders;
        let mut sim = sim_at(30.0);
        sim.start_map("hill").unwrap();
        let p = my_platoon(&mut sim);
        run_seconds(&mut sim, 1.0);
        let sections: Vec<super::UnitInfo> = sim
            .units()
            .into_iter()
            .filter(|u| u.parent_id == Some(p) && u.kind == UnitKind::RifleSection)
            .collect();
        let (a, b) = (sections[0].id, sections[1].id);
        let (ea, eb) = (sim.unit_entity(a).unwrap(), sim.unit_entity(b).unwrap());
        let finishing = |sim: &Sim, e| sim.world().get::<FinishingOrders>(e).is_some();
        let here = sim
            .soldiers()
            .into_iter()
            .find(|s| s.unit_id == a)
            .unwrap()
            .position;
        let first = [here[0] + 60.0, here[1], here[2] - 20.0];
        let second = [here[0] + 60.0, here[1], here[2] - 80.0];
        sim.player_order(
            &[a],
            Order::MoveTo {
                target: first,
                facing: 0.0,
            },
            false,
        );
        sim.player_order(
            &[a],
            Order::MoveTo {
                target: second,
                facing: 0.0,
            },
            true,
        );
        sim.step();

        sim.hand_over_to_ai();
        let mut events = run_seconds(&mut sim, 3.0);
        // Section A keeps going where the player sent it; B (no orders) has
        // already been given its part of the AI's plan.
        let ua = sim.units().into_iter().find(|u| u.id == a).unwrap();
        assert_eq!(
            ua.order,
            Some(Order::MoveTo {
                target: first,
                facing: 0.0
            })
        );
        assert_eq!(ua.queue.len(), 1);
        assert!(finishing(&sim, ea));
        let ub = sim.units().into_iter().find(|u| u.id == b).unwrap();
        assert!(ub.task.is_some() && ub.order.is_some(), "{ub:?}");
        assert!(!finishing(&sim, eb));

        // A walks both legs, then takes its part in the plan.
        events.extend(run_seconds(&mut sim, 90.0));
        let in_position = events
            .iter()
            .filter(|e| matches!(e, SimEvent::UnitInPosition { unit_id, .. } if *unit_id == a))
            .count();
        assert!(in_position >= 2, "A arrived {in_position} times");
        assert!(!finishing(&sim, ea));
        let ua = sim.units().into_iter().find(|u| u.id == a).unwrap();
        assert!(ua.task.is_some());
        assert!(
            !matches!(ua.order, Some(Order::MoveTo { target, .. }) if target == first || target == second),
            "still on the player's orders: {:?}",
            ua.order
        );
    }

    #[test]
    fn ai_takes_over_the_players_platoon_and_hands_it_back() {
        let mut sim = sim_at(30.0);
        sim.start_map("hill").unwrap();
        let p = my_platoon(&mut sim);
        run_seconds(&mut sim, 1.0);
        let start = sim.player_state().transform.position;
        let section_centres = |sim: &mut Sim| -> Vec<[f32; 3]> {
            let soldiers = sim.soldiers();
            sim.units()
                .into_iter()
                .filter(|u| u.parent_id == Some(p) && u.kind == UnitKind::RifleSection)
                .map(|u| {
                    let mine: Vec<[f32; 3]> = soldiers
                        .iter()
                        .filter(|s| s.unit_id == u.id)
                        .map(|s| s.position)
                        .collect();
                    let n = mine.len().max(1) as f32;
                    mine.iter().fold([0.0; 3], |a, q| {
                        [a[0] + q[0] / n, a[1] + q[1] / n, a[2] + q[2] / n]
                    })
                })
                .collect()
        };
        let sections_before = section_centres(&mut sim);

        sim.hand_over_to_ai();
        assert!(sim.ai_in_command());
        let mine: Vec<_> = sim
            .units()
            .into_iter()
            .filter(|u| u.side == Side::Blue)
            .collect();
        assert!(mine.iter().all(|u| u.controller == Controller::Ai));

        // The AI plans the attack and moves the platoon off, the player's
        // body included. Client reports are ignored.
        let mut events = Vec::new();
        for _ in 0..(150 * 30) {
            sim.report_player(PlayerReport {
                transform: Transform {
                    position: start,
                    yaw: 0.0,
                },
                ..Default::default()
            });
            sim.step();
            events.extend(sim.drain_events());
        }
        assert!(
            events
                .iter()
                .any(|e| matches!(e, SimEvent::PlanMade { unit_id, .. } if *unit_id == p))
        );
        use ObjectiveState::{Active, Pending};
        assert_eq!(objective_states(&mut sim, p), vec![Active, Pending]);
        // Every section is on its way, and the player's body went with the HQ
        // (from wherever the client last put it: here, the map's centre).
        for (a, b) in sections_before.iter().zip(section_centres(&mut sim)) {
            let d = ((b[0] - a[0]).powi(2) + (b[2] - a[2]).powi(2)).sqrt();
            assert!(d > 100.0, "a section only moved {d:.0} m");
        }
        let moved = sim.player_state().transform.position;
        let d = ((moved[0] - start[0]).powi(2) + (moved[2] - start[2]).powi(2)).sqrt();
        assert!(d > 30.0, "the commander only moved {d:.0} m");

        sim.take_command();
        assert!(!sim.ai_in_command());
        let mine: Vec<_> = sim
            .units()
            .into_iter()
            .filter(|u| u.side == Side::Blue)
            .collect();
        assert!(mine.iter().all(|u| u.controller == Controller::Player));
        // The mission keeps its progress, and the player's reports count again.
        assert_eq!(objective_states(&mut sim, p), vec![Active, Pending]);
        sim.report_player(PlayerReport {
            transform: Transform {
                position: [1.0, 2.0, 3.0],
                yaw: 0.0,
            },
            ..Default::default()
        });
        sim.step();
        assert_eq!(sim.player_state().transform.position, [1.0, 2.0, 3.0]);
        let me = sim.soldiers().into_iter().find(|s| s.is_player).unwrap();
        assert_eq!(me.activity, Activity::Idle);
    }

    #[test]
    fn mission_progress_is_saved() {
        let mut sim = sim_at(30.0);
        sim.start_map("hill").unwrap();
        let p = my_platoon(&mut sim);
        run_seconds(&mut sim, 1.0);
        let json = serde_json::to_string(&sim.to_save()).unwrap();
        let back: crate::save::SaveGame = serde_json::from_str(&json).unwrap();
        let mut loaded = Sim::from_save(sim.config, &back);
        assert_eq!(loaded.mission(p), sim.mission(p));
        assert_eq!(
            loaded
                .soldiers()
                .into_iter()
                .filter(|s| s.is_player)
                .count(),
            1
        );
    }

    #[test]
    fn on_real_ground_the_ai_pins_the_enemy_before_assaulting_from_another_side() {
        let mut found = false;
        for seed in 0..12 {
            let mut sim = sim_at(30.0);
            sim.start_map("hill").unwrap();
            sim.world_mut()
                .insert_resource(crate::rng::SimRng::new(seed));
            let summit = sim
                .map()
                .unwrap()
                .forces
                .iter()
                .find(|f| f.side == Side::Red)
                .unwrap()
                .position;
            // A second blue platoon 300 m down the slope, told to attack.
            let start = [summit[0] - 212.0, 0.0, summit[2] + 212.0];
            let p = sim.spawn_ai_platoon(Side::Blue, "Ally", "21", start, PI / 4.0);
            sim.assign_task(p, TaskKind::Attack { objective: summit });
            sim.step();
            let e = sim.unit_entity(p).unwrap();
            let plan = sim.world().get::<Plan>(e).unwrap().clone();
            if plan.playbook != Playbook::FlankingAttack {
                continue;
            }
            found = true;
            // Fire bases and an assault, all planned from the ground. (Hemmed
            // into the map's corner, it may manage only one fire base.)
            assert!(!plan.sites.is_empty() && plan.sites.len() == plan.support.len());
            assert_eq!(plan.support.len() + plan.assault.len(), 3);
            let form_up = plan.form_up.unwrap();
            let from_fire = |site: [f32; 3]| {
                let a = (site[0] - summit[0]).atan2(-(site[2] - summit[2]));
                let b = (form_up[0] - summit[0]).atan2(-(form_up[2] - summit[2]));
                let d = (a - b).rem_euclid(2.0 * PI);
                d.min(2.0 * PI - d).to_degrees()
            };
            for site in &plan.sites {
                assert!(
                    from_fire(*site) >= 59.0,
                    "assault too close to the fire: {} deg, sites {:?} form-up {form_up:?}",
                    from_fire(*site),
                    plan.sites
                );
            }
            // Everyone moves by covered routes.
            let sections: Vec<_> = sim
                .units()
                .into_iter()
                .filter(|u| u.parent_id == Some(p) && u.kind == UnitKind::RifleSection)
                .collect();
            assert!(
                sections
                    .iter()
                    .all(|u| matches!(u.task, Some(TaskKind::Advance { .. })))
            );

            // The fire bases shoot before the assault goes in.
            let support_men: Vec<u32> = sim
                .soldiers()
                .into_iter()
                .filter(|s| plan.support.contains(&s.unit_id))
                .map(|s| s.id)
                .collect();
            let mut shots_before = 0;
            let mut assaulted = false;
            for _ in 0..600 {
                for ev in run_seconds(&mut sim, 1.0) {
                    if let SimEvent::ShotFired { soldier_id, .. } = ev
                        && support_men.contains(&soldier_id)
                    {
                        shots_before += 1;
                    }
                }
                let u = sim.units().into_iter().find(|u| u.id == p).unwrap();
                if u.plan_phase == Some(PlanPhase::Assault) {
                    assaulted = true;
                    break;
                }
            }
            assert!(assaulted, "the assault never went in");
            assert!(shots_before > 0, "assaulted without covering fire");
            break;
        }
        assert!(found, "no seed chose a flanking attack");
    }

    #[test]
    fn shift_orders_wait_their_turn() {
        let mut sim = sim_at(30.0);
        sim.spawn_platoon([0.0, 0.0, 0.0], 0.0);
        let s1 = unit_id(&mut sim, "1 Section");
        let first = [0.0, 0.0, -40.0];
        let second = [40.0, 0.0, -40.0];
        sim.player_order(
            &[s1],
            Order::MoveTo {
                target: first,
                facing: 0.0,
            },
            true, // nothing to wait for: starts now
        );
        run_seconds(&mut sim, 0.5);
        sim.player_order(
            &[s1],
            Order::MoveTo {
                target: second,
                facing: 0.0,
            },
            true,
        );
        sim.player_order(
            &[s1],
            Order::FireAt {
                target: [40.0, 0.0, -300.0],
            },
            true,
        );
        let events = run_seconds(&mut sim, 0.5);
        assert!(events.iter().any(|e| matches!(
            e,
            SimEvent::OrderQueued {
                place: 2,
                order: "fire",
                ..
            }
        )));
        let u = sim.units().into_iter().find(|u| u.id == s1).unwrap();
        assert_eq!(u.order.unwrap().target(), first);
        assert_eq!(u.queue.len(), 2);

        // First move, then the second, then the fire mission.
        let mut seen: Vec<(&str, [f32; 3])> = Vec::new();
        for _ in 0..120 {
            run_seconds(&mut sim, 1.0);
            let u = sim.units().into_iter().find(|u| u.id == s1).unwrap();
            if let Some(o) = u.order
                && seen.last() != Some(&(o.name(), o.target()))
            {
                seen.push((o.name(), o.target()));
            }
            if seen.len() == 3 {
                break;
            }
        }
        assert_eq!(
            seen,
            [
                ("move", first),
                ("move", second),
                ("fire", [40.0, 0.0, -300.0])
            ]
        );
        let u = sim.units().into_iter().find(|u| u.id == s1).unwrap();
        assert!(u.queue.is_empty());
    }

    #[test]
    fn an_order_without_shift_replaces_the_queue() {
        let mut sim = sim_at(30.0);
        sim.spawn_platoon([0.0, 0.0, 0.0], 0.0);
        let s1 = unit_id(&mut sim, "1 Section");
        let walk = |z: f32| Order::MoveTo {
            target: [0.0, 0.0, z],
            facing: 0.0,
        };
        sim.player_order(&[s1], walk(-100.0), false);
        run_seconds(&mut sim, 0.5);
        sim.player_order(&[s1], walk(-200.0), true);
        sim.player_order(&[s1], walk(-300.0), true);
        run_seconds(&mut sim, 0.5);
        assert_eq!(
            sim.units()
                .into_iter()
                .find(|u| u.id == s1)
                .unwrap()
                .queue
                .len(),
            2
        );
        sim.player_order(&[s1], walk(-50.0), false);
        run_seconds(&mut sim, 0.5);
        let u = sim.units().into_iter().find(|u| u.id == s1).unwrap();
        assert!(u.queue.is_empty());
        assert_eq!(u.order, Some(walk(-50.0)));
    }

    #[test]
    fn units_only_take_the_orders_their_kind_allows() {
        let mut sim = sim_at(30.0);
        sim.spawn_platoon([0.0, 0.0, 0.0], 0.0);
        let hq = unit_id(&mut sim, "Platoon HQ");
        let s1 = unit_id(&mut sim, "1 Section");
        let units = sim.units();
        let info = |id: u32| units.iter().find(|u| u.id == id).unwrap().clone();
        assert!(!info(hq).orders.contains(&"fire"));
        assert!(info(s1).orders.contains(&"fire"));
        // The HQ is told to fire: refused (no acknowledgement, no mission).
        sim.player_order(
            &[hq, s1],
            Order::FireAt {
                target: [0.0, 0.0, -200.0],
            },
            false,
        );
        let events = run_seconds(&mut sim, 0.5);
        let acked: Vec<u32> = events
            .iter()
            .filter_map(|e| match e {
                SimEvent::OrderAcknowledged { unit_id, .. } => Some(*unit_id),
                _ => None,
            })
            .collect();
        assert_eq!(acked, vec![s1]);
        assert_eq!(
            sim.units().into_iter().find(|u| u.id == hq).unwrap().order,
            None
        );
    }

    #[test]
    fn queued_orders_are_saved() {
        let mut sim = sim_at(30.0);
        sim.spawn_platoon([0.0, 0.0, 0.0], 0.0);
        let s2 = unit_id(&mut sim, "2 Section");
        sim.player_order(
            &[s2],
            Order::MoveTo {
                target: [0.0, 0.0, -200.0],
                facing: 0.0,
            },
            false,
        );
        run_seconds(&mut sim, 0.5);
        sim.player_order(
            &[s2],
            Order::FireAt {
                target: [0.0, 0.0, -400.0],
            },
            true,
        );
        run_seconds(&mut sim, 0.5);
        let json = serde_json::to_string(&sim.to_save()).unwrap();
        let back: crate::save::SaveGame = serde_json::from_str(&json).unwrap();
        let mut loaded = Sim::from_save(sim.config, &back);
        let u = loaded.units().into_iter().find(|u| u.id == s2).unwrap();
        assert_eq!(
            u.queue,
            vec![Order::FireAt {
                target: [0.0, 0.0, -400.0]
            }]
        );
    }

    /// A blue platoon and a red one `gap` metres north of it, both idle and
    /// under script control (so only the test sets their fire modes).
    fn two_platoons(gap: f32) -> (Sim, u32, u32) {
        let mut sim = sim_at(30.0);
        let blue = sim.spawn_ai_platoon(Side::Blue, "Ally", "21", [0.0, 0.0, 0.0], 0.0);
        let red = sim.spawn_ai_platoon(Side::Red, "Enemy", "E1", [0.0, 0.0, -gap], PI);
        sim.world_mut()
            .query::<&mut Controller>()
            .iter_mut(sim.world_mut())
            .for_each(|mut c| *c = Controller::Script);
        (sim, blue, red)
    }

    fn sections_of(sim: &mut Sim, platoon: u32) -> Vec<u32> {
        sim.units()
            .into_iter()
            .filter(|u| u.parent_id == Some(platoon))
            .map(|u| u.id)
            .collect()
    }

    fn shots_by_side(sim: &mut Sim, events: &[SimEvent], side: Side) -> usize {
        let ids: Vec<u32> = sim
            .soldiers()
            .into_iter()
            .filter(|s| s.side == side)
            .map(|s| s.id)
            .collect();
        events
            .iter()
            .filter(
                |e| matches!(e, SimEvent::ShotFired { soldier_id, .. } if ids.contains(soldier_id)),
            )
            .count()
    }

    fn set_mode(sim: &mut Sim, units: &[u32], mode: FireMode) {
        sim.queue_order(units, Order::SetFireMode { mode }, Issuer::Script);
    }

    #[test]
    fn alert_units_open_fire_on_enemy_they_can_see() {
        let (mut sim, blue, red) = two_platoons(300.0);
        let (b, r) = (sections_of(&mut sim, blue), sections_of(&mut sim, red));
        set_mode(&mut sim, &b, FireMode::Alert);
        set_mode(&mut sim, &r, FireMode::HoldFire);
        let events = run_seconds(&mut sim, 6.0);
        assert!(
            shots_by_side(&mut sim, &events, Side::Blue) > 0,
            "alert didn't fire"
        );
        assert_eq!(
            shots_by_side(&mut sim, &events, Side::Red),
            0,
            "hold fire fired"
        );
    }

    #[test]
    fn out_of_range_or_holding_fire_nobody_shoots() {
        let (mut sim, blue, red) = two_platoons(700.0);
        let (b, r) = (sections_of(&mut sim, blue), sections_of(&mut sim, red));
        set_mode(&mut sim, &b, FireMode::Alert);
        set_mode(&mut sim, &r, FireMode::Alert);
        let events = run_seconds(&mut sim, 6.0);
        assert_eq!(
            shots_by_side(&mut sim, &events, Side::Blue),
            0,
            "fired beyond range"
        );

        let (mut sim, blue, red) = two_platoons(200.0);
        let (b, r) = (sections_of(&mut sim, blue), sections_of(&mut sim, red));
        set_mode(&mut sim, &b, FireMode::HoldFire);
        set_mode(&mut sim, &r, FireMode::HoldFire);
        let events = run_seconds(&mut sim, 6.0);
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, SimEvent::ShotFired { .. }))
        );
    }

    #[test]
    fn return_fire_waits_to_be_fired_on_then_shoots_back_from_cover() {
        let (mut sim, blue, red) = two_platoons(250.0);
        let (b, r) = (sections_of(&mut sim, blue), sections_of(&mut sim, red));
        set_mode(&mut sim, &b, FireMode::ReturnFire);
        set_mode(&mut sim, &r, FireMode::HoldFire);
        let events = run_seconds(&mut sim, 6.0);
        assert_eq!(
            shots_by_side(&mut sim, &events, Side::Blue),
            0,
            "fired first"
        );

        // Red opens up on blue: blue gets down and fires back.
        set_mode(&mut sim, &r, FireMode::Alert);
        let events = run_seconds(&mut sim, 12.0);
        assert!(shots_by_side(&mut sim, &events, Side::Red) > 0);
        assert!(
            shots_by_side(&mut sim, &events, Side::Blue) > 0,
            "didn't return fire"
        );
        let low = sim
            .soldiers()
            .into_iter()
            .filter(|s| s.side == Side::Blue && b.contains(&s.unit_id))
            .filter(|s| s.stance != Stance::Standing)
            .count();
        assert!(low > 0, "nobody got down");
    }

    #[test]
    fn fire_mode_holds_through_a_move_and_is_saved() {
        let (mut sim, blue, _) = two_platoons(1000.0);
        let b = sections_of(&mut sim, blue);
        sim.world_mut()
            .query::<&mut Controller>()
            .iter_mut(sim.world_mut())
            .for_each(|mut c| *c = Controller::Player);
        sim.player_order(
            &b[..1],
            Order::SetFireMode {
                mode: FireMode::Alert,
            },
            false,
        );
        run_seconds(&mut sim, 0.5);
        sim.player_order(
            &b[..1],
            Order::MoveTo {
                target: [0.0, 0.0, -50.0],
                facing: 0.0,
            },
            false,
        );
        run_seconds(&mut sim, 1.0);
        let u = sim.units().into_iter().find(|u| u.id == b[0]).unwrap();
        assert_eq!(u.fire_mode, FireMode::Alert);
        assert!(matches!(u.order, Some(Order::MoveTo { .. })));
        let json = serde_json::to_string(&sim.to_save()).unwrap();
        let back: crate::save::SaveGame = serde_json::from_str(&json).unwrap();
        let mut loaded = Sim::from_save(sim.config, &back);
        let u = loaded.units().into_iter().find(|u| u.id == b[0]).unwrap();
        assert_eq!(u.fire_mode, FireMode::Alert);
    }

    #[test]
    fn a_wiped_out_fire_base_stops_giving_itself_orders() {
        let mut sim = sim_at(30.0);
        let p = sim.spawn_ai_platoon(Side::Blue, "Ally", "21", [0.0, 0.0, 0.0], 0.0);
        let s1 = sections_of(&mut sim, p)
            .into_iter()
            .find(|id| {
                sim.units()
                    .iter()
                    .any(|u| u.id == *id && u.kind == UnitKind::RifleSection)
            })
            .unwrap();
        sim.assign_task(
            s1,
            TaskKind::SupportByFire {
                position: [0.0, 0.0, 0.0],
                target: [0.0, 0.0, -200.0],
            },
        );
        run_seconds(&mut sim, 5.0);
        // Everyone in the section is killed, ammo still in their pouches.
        let dead: Vec<Entity> = sim
            .soldiers()
            .into_iter()
            .filter(|s| s.unit_id == s1)
            .filter_map(|s| sim.soldier_entity(s.id))
            .collect();
        for e in dead {
            sim.world_mut().entity_mut(e).insert(LifeState::Dead);
        }
        run_seconds(&mut sim, 1.0);
        let events = run_seconds(&mut sim, 10.0);
        let orders = events
            .iter()
            .filter(|e| matches!(e, SimEvent::OrderAcknowledged { unit_id, .. } if *unit_id == s1))
            .count();
        assert_eq!(orders, 0, "a dead section kept ordering itself about");
        let u = sim.units().into_iter().find(|u| u.id == s1).unwrap();
        assert_eq!(u.task_stage, Some(TaskStage::Done));
        // And it refuses orders from anyone.
        sim.queue_order(&[s1], Order::FireAt { target: [0.0; 3] }, Issuer::Ai);
        let events = run_seconds(&mut sim, 0.5);
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, SimEvent::OrderAcknowledged { .. }))
        );
    }

    /// A blue AI platoon attacking an area 400 m north that red holds, at the
    /// moment its clearing objective starts. Nobody can kill anybody (red holds
    /// fire under script control; blue's rifles are emptied), so the area
    /// stays held and the platoon stays whole.
    fn attack_held_area() -> (Sim, u32) {
        let mut sim = sim_at(30.0);
        let p = sim.spawn_ai_platoon(Side::Blue, "Ally", "21", [0.0, 0.0, 0.0], 0.0);
        sim.assign_mission(p, attack_area(-400.0)).unwrap();
        let red = sim.spawn_ai_platoon(Side::Red, "Enemy", "E1", [0.0, 0.0, -400.0], PI);
        let mut red_units = sections_of(&mut sim, red);
        red_units.push(red);
        for id in red_units {
            let e = sim.unit_entity(id).unwrap();
            sim.world_mut()
                .entity_mut(e)
                .insert((Controller::Script, FireMode::HoldFire));
        }
        for _ in 0..200 {
            let events = run_seconds(&mut sim, 1.0);
            if names_of(&events, true)
                .iter()
                .any(|n| n.starts_with("Clear"))
            {
                break;
            }
        }
        let blue: Vec<u32> = sim
            .soldiers()
            .into_iter()
            .filter(|s| s.side == Side::Blue && !s.is_player)
            .map(|s| s.id)
            .collect();
        for id in blue {
            set_ammo(&mut sim, id, 0, vec![]);
        }
        (sim, p)
    }

    fn plans_made(events: &[SimEvent], unit: u32) -> usize {
        events
            .iter()
            .filter(|e| matches!(e, SimEvent::PlanMade { unit_id, .. } if *unit_id == unit))
            .count()
    }

    fn finish_task(sim: &mut Sim, unit: u32) {
        let e = sim.unit_entity(unit).unwrap();
        sim.world_mut()
            .get_mut::<Task>(e)
            .unwrap()
            .set_stage(TaskStage::Done);
    }

    #[test]
    fn a_failed_attack_regroups_before_going_again() {
        let (mut sim, p) = attack_held_area();
        // The assault ends with the enemy still there.
        finish_task(&mut sim, p);
        let events = run_seconds(&mut sim, 20.0);
        assert_eq!(plans_made(&events, p), 0, "re-planned at once");
        let events = run_seconds(&mut sim, 15.0);
        assert_eq!(
            plans_made(&events, p),
            1,
            "didn't go again after regrouping"
        );
    }

    #[test]
    fn a_platoon_without_riflemen_holds_instead_of_attacking_again() {
        let (mut sim, p) = attack_held_area();
        // Every rifleman goes down; only the HQ is left.
        let sections: Vec<u32> = sim
            .units()
            .into_iter()
            .filter(|u| u.parent_id == Some(p) && u.kind == UnitKind::RifleSection)
            .map(|u| u.id)
            .collect();
        let dead: Vec<Entity> = sim
            .soldiers()
            .into_iter()
            .filter(|s| sections.contains(&s.unit_id))
            .filter_map(|s| sim.soldier_entity(s.id))
            .collect();
        for e in dead {
            sim.world_mut().entity_mut(e).insert(LifeState::Dead);
        }
        finish_task(&mut sim, p);
        let events = run_seconds(&mut sim, 60.0);
        assert!(plans_made(&events, p) <= 1, "kept planning attacks");
        let u = sim.units().into_iter().find(|u| u.id == p).unwrap();
        assert!(
            matches!(u.task, Some(TaskKind::Hold { .. })),
            "{:?}",
            u.task
        );
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, SimEvent::TaskComplete { unit_id, .. } if *unit_id == p))
        );
    }

    #[test]
    fn invalid_rate_is_ignored() {
        let mut sim = sim_at(0.0);
        assert_eq!(sim.update(1.0), 0);
    }

    #[test]
    fn systems_run_each_tick() {
        #[derive(Resource, Default)]
        struct Count(u32);
        let mut sim = sim_at(10.0);
        sim.world_mut().init_resource::<Count>();
        sim.schedule_mut()
            .add_systems(|mut c: ResMut<Count>| c.0 += 1);
        sim.update(0.5);
        assert_eq!(sim.world().resource::<Count>().0, 5);
    }

    // ------------------------------------------------------- dev edit mode

    /// The living soldiers of a unit (and its sub-units).
    fn soldiers_of(sim: &mut Sim, unit: u32) -> Vec<super::SoldierInfo> {
        let units = sim.units();
        let mut ids = vec![unit];
        let mut i = 0;
        while i < ids.len() {
            let u = units.iter().find(|u| u.id == ids[i]).unwrap();
            ids.extend(u.child_unit_ids.iter().copied());
            i += 1;
        }
        sim.soldiers()
            .into_iter()
            .filter(|s| ids.contains(&s.unit_id) && s.life != LifeState::Dead)
            .collect()
    }

    fn dist2(a: [f32; 3], b: [f32; 3]) -> f32 {
        ((a[0] - b[0]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
    }

    #[test]
    fn units_can_only_be_placed_in_dev_mode() {
        let mut sim = sim_at(30.0);
        sim.start_map("hill").unwrap();
        let p = my_platoon(&mut sim);
        let before = soldiers_of(&mut sim, p);
        assert!(!sim.dev_place_units(&[p], [100.0, 0.0, 100.0], 0.0));
        let after = soldiers_of(&mut sim, p);
        assert_eq!(before[1].position, after[1].position);
    }

    #[test]
    fn a_placed_section_keeps_its_shape_turned_to_the_new_facing() {
        let mut sim = sim_at(30.0);
        sim.start_map("hill").unwrap();
        let p = my_platoon(&mut sim);
        sim.hand_over_to_ai();
        let section = sim
            .units()
            .into_iter()
            .find(|u| u.parent_id == Some(p) && u.kind == UnitKind::RifleSection)
            .unwrap();
        let before = soldiers_of(&mut sim, section.id);
        let leader = section.leader_soldier_id.unwrap();
        let old_yaw = before.iter().find(|s| s.id == leader).unwrap().yaw;
        let target = [60.0, 0.0, -40.0];
        let facing = old_yaw + 1.2;
        assert!(sim.dev_place_units(&[section.id], target, facing));

        let after = soldiers_of(&mut sim, section.id);
        let n = after.len() as f32;
        let cx = after.iter().map(|s| s.position[0]).sum::<f32>() / n;
        let cz = after.iter().map(|s| s.position[2]).sum::<f32>() / n;
        assert!((cx - target[0]).abs() < 0.01 && (cz - target[2]).abs() < 0.01);
        // Same spacing between every pair of soldiers.
        for (i, a) in before.iter().enumerate() {
            for b in &before[i + 1..] {
                let (a2, b2) = (
                    after.iter().find(|s| s.id == a.id).unwrap(),
                    after.iter().find(|s| s.id == b.id).unwrap(),
                );
                let d0 = dist2(a.position, b.position);
                let d1 = dist2(a2.position, b2.position);
                assert!((d0 - d1).abs() < 0.01, "{d0} vs {d1}");
            }
        }
        let new_yaw = after.iter().find(|s| s.id == leader).unwrap().yaw;
        assert!((new_yaw - facing).abs() < 1e-4);
        // Put on the ground.
        let map = sim.world().resource::<crate::map::ActiveMap>().clone();
        for s in &after {
            let ground = map.0.height_at(s.position[0], s.position[2]);
            assert!((s.position[1] - ground).abs() < 0.01);
        }
    }

    #[test]
    fn a_placed_enemy_platoon_plans_again_from_where_it_stands() {
        let mut sim = sim_at(30.0);
        sim.start_map("hill").unwrap();
        sim.hand_over_to_ai();
        run_seconds(&mut sim, 2.0);
        let enemy = sim
            .units()
            .into_iter()
            .find(|u| u.side == Side::Red && u.kind == UnitKind::Platoon)
            .unwrap();
        let target = [0.0, 0.0, 150.0];
        assert!(sim.dev_place_units(&[enemy.id], target, 0.0));
        let placed = sim.units().into_iter().find(|u| u.id == enemy.id).unwrap();
        assert!(placed.playbook.is_none(), "the old plan is dropped");
        let events = run_seconds(&mut sim, 1.0);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, SimEvent::PlanMade { unit_id, .. } if *unit_id == enemy.id))
        );
        // Still near where they were put, not back where they came from.
        for s in soldiers_of(&mut sim, enemy.id) {
            assert!(dist2(s.position, target) < 60.0, "{:?}", s.position);
        }
    }
}
