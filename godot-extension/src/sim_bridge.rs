//! `SimBridge` node: owns the Rust sim and drives its ticker from Godot's frame loop.
//!
//! Every ticker setting is an exported property. You can change it in the
//! Inspector, including while the game runs (Remote scene tree).
//!
//! It also keeps the sim event log (`ltw_core::event_log`): every event goes
//! to `event_log_path`, buffered and with repeats collapsed, flushed about
//! once a sim second and when the game closes. One file, started fresh each
//! run.

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use godot::builtin::{
    GString, PackedFloat32Array, PackedInt32Array, PackedStringArray, PackedVector3Array, VarArray,
    VarDictionary, Variant, Vector3, vdict,
};
use godot::classes::{INode, Node, ProjectSettings, Time};
use godot::global::{godot_error, godot_print};
use godot::meta::ToGodot;
use godot::obj::{Base, Singleton, WithUserSignals};
use godot::register::{GodotClass, godot_api};

use crate::map_dicts;
use ltw_core::components::{FireMode, Order};
use ltw_core::event_log::EventLog;
use ltw_core::formation::{FormationShape, Spacing};
use ltw_core::sim::{Sim, SimConfig, defaults};
use ltw_core::{Gait, PlayerReport, SimEvent, Stance, Transform, Velocity};

#[derive(GodotClass)]
#[class(init, base = Node)]
pub struct SimBridge {
    /// Sim ticks per second.
    #[export(range = (1.0, 240.0, 1.0, or_greater))]
    #[init(val = defaults::TICK_RATE_HZ)]
    tick_rate_hz: f64,

    /// Multiplier on real time (0.5 = half speed, 2 = double).
    #[export(range = (0.0, 8.0, 0.05, or_greater))]
    #[init(val = defaults::TIME_SCALE)]
    time_scale: f64,

    /// Most ticks allowed in one frame, so a long hitch can't snowball.
    #[export(range = (1.0, 64.0, 1.0))]
    #[init(val = defaults::MAX_TICKS_PER_UPDATE as i64)]
    max_ticks_per_frame: i64,

    /// Freeze the sim. `step()` still advances one tick.
    #[export]
    paused: bool,

    /// Write every sim event to `event_log_path`: buffered and with repeats
    /// collapsed, so it's cheap enough to leave on.
    #[export]
    #[init(val = true)]
    log_events: bool,

    /// The event log file (`user://` paths work). One file, started fresh
    /// each run.
    #[export]
    #[init(val = GString::from("user://logs/sim_events.log"))]
    event_log_path: GString,

    log: Option<EventLog<BufWriter<File>>>,
    /// Tick the log was last flushed on.
    log_flushed_at: u64,

    sim: Sim,
    base: Base<Node>,
}

#[godot_api]
impl INode for SimBridge {
    fn ready(&mut self) {
        self.open_log();
    }

    fn process(&mut self, delta: f64) {
        self.sync_config();
        let ran = self.sim.update(delta);
        if ran > 0 {
            let tick = self.sim.clock().tick as i64;
            self.signals().ticked().emit(tick, ran as i64);
            self.flush_events();
        }
    }
}

#[godot_api]
impl SimBridge {
    /// Emitted after each frame in which at least one tick ran.
    #[signal]
    fn ticked(tick: i64, ticks_this_frame: i64);

    /// A message from the sim (order acks, AI reports, ...). `kind` names the
    /// event; `data` holds its fields.
    #[signal]
    fn sim_event(kind: GString, data: VarDictionary);

    /// Ticks completed since start.
    #[func]
    fn get_tick(&self) -> i64 {
        self.sim.clock().tick as i64
    }

    /// Game seconds elapsed in the sim.
    #[func]
    fn get_sim_time(&self) -> f64 {
        self.sim.clock().elapsed
    }

    /// 0..1 progress toward the next tick, for smoothing visuals.
    #[func]
    fn get_alpha(&self) -> f64 {
        self.sim.alpha()
    }

    /// Godot owns player movement. Call this every physics frame to tell the
    /// sim the player's state. It's applied at the start of the next tick.
    /// `stance` and `gait` are the `Player.Stance` / `Player.Gait` enum values.
    #[func]
    fn report_player(
        &mut self,
        position: Vector3,
        yaw: f32,
        velocity: Vector3,
        stance: i64,
        gait: i64,
    ) {
        let (Some(stance), Some(gait)) = (Stance::from_index(stance), Gait::from_index(gait))
        else {
            godot_error!("report_player: bad stance {stance} or gait {gait}");
            return;
        };
        self.sim.report_player(PlayerReport {
            transform: Transform {
                position: [position.x, position.y, position.z],
                yaw,
            },
            velocity: Velocity([velocity.x, velocity.y, velocity.z]),
            stance,
            gait,
        });
    }

    /// The player's state as the sim knows it (updates once per tick):
    /// position, yaw, velocity, speed, stance, gait.
    #[func]
    fn get_player_state(&self) -> VarDictionary {
        let s = self.sim.player_state();
        let [px, py, pz] = s.transform.position;
        let [vx, vy, vz] = s.velocity.0;
        vdict! {
            "position" => &Vector3::new(px, py, pz).to_variant(),
            "yaw" => &s.transform.yaw.to_variant(),
            "velocity" => &Vector3::new(vx, vy, vz).to_variant(),
            "speed" => &s.velocity.horizontal_speed().to_variant(),
            "stance" => &(s.stance as i64).to_variant(),
            "stance_name" => &s.stance.name().to_variant(),
            "gait" => &(s.gait as i64).to_variant(),
            "gait_name" => &s.gait.name().to_variant(),
        }
    }

    // ------------------------------------------------------------ save files

    /// Replace the sim with the save at `path` (an absolute OS path; use
    /// `ProjectSettings.globalize_path("user://...")`). Returns true if a save
    /// was loaded; false if there is none or it couldn't be read (the error is
    /// logged and the current sim is kept).
    #[func]
    fn load_game(&mut self, path: GString) -> bool {
        self.sync_config();
        let path = path.to_string();
        match Sim::load_from_file(self.sim.config, Path::new(&path)) {
            Ok(Some(sim)) => {
                self.sim = sim;
                self.log_note(&format!("loaded save {path}"));
                godot_print!("[save] loaded {path}");
                true
            }
            Ok(None) => false,
            Err(e) => {
                godot_error!("[save] could not load {path}: {e}");
                false
            }
        }
    }

    /// Throw the current sim away and start an empty one (no map yet).
    #[func]
    fn reset(&mut self) {
        self.sync_config();
        self.sim = Sim::new(self.sim.config);
        self.log_note("new game");
    }

    /// Write the sim to `path` (an absolute OS path). Returns true on success.
    #[func]
    fn save_game(&mut self, path: GString) -> bool {
        let path = path.to_string();
        match self.sim.save_to_file(Path::new(&path)) {
            Ok(()) => {
                godot_print!("[save] saved {path}");
                true
            }
            Err(e) => {
                godot_error!("[save] could not save {path}: {e}");
                false
            }
        }
    }

    // ------------------------------------------------------------ platoon

    /// Start a map from the core's map files (e.g. "hill"): spawns every
    /// force on it, both sides. Returns false for an unknown map.
    #[func]
    fn start_map(&mut self, id: GString) -> bool {
        match self.sim.start_map(&id.to_string()) {
            Ok(()) => {
                self.log_note(&format!("started map {id}"));
                true
            }
            Err(e) => {
                godot_error!("start_map: {e}");
                false
            }
        }
    }

    /// The map being played: id, name, size_m, and where the player's platoon
    /// starts (player_start, player_yaw). Empty if no map is active.
    #[func]
    fn get_map(&self) -> VarDictionary {
        self.sim.map().map(map_dicts::info).unwrap_or_default()
    }

    /// The map's elevation grid (see `map_dicts::terrain`). Empty if the map
    /// has no terrain.
    #[func]
    fn get_terrain(&self) -> VarDictionary {
        self.sim
            .map()
            .and_then(|m| m.heights.as_deref())
            .map(map_dicts::terrain)
            .unwrap_or_default()
    }

    /// The terrain mesh for one square chunk: `cells` × `cells` height cells
    /// starting at sample (`ix0`, `iz0`), using every `step`-th sample (1 =
    /// full detail). `lo`/`hi` are the map's height range (for shading, from
    /// `get_terrain`). Returns vertices, normals, colors and indices, with a
    /// skirt `skirt_m` deep round the edges to hide seams between chunks drawn
    /// at different detail.
    #[func]
    #[allow(clippy::too_many_arguments)]
    fn get_terrain_chunk(
        &self,
        ix0: i64,
        iz0: i64,
        cells: i64,
        step: i64,
        lo: f32,
        hi: f32,
        skirt_m: f32,
    ) -> VarDictionary {
        let spec = map_dicts::chunk_spec(ix0, iz0, cells, step, skirt_m);
        self.sim
            .map()
            .and_then(|m| m.heights.as_deref())
            .map(|h| map_dicts::terrain_chunk(h, spec, (lo, hi)))
            .unwrap_or_default()
    }

    /// What the ground is made of (see `map_dicts::ground_cover`). Empty if
    /// the map has no ground cover.
    #[func]
    fn get_ground_cover(&self) -> VarDictionary {
        self.sim
            .map()
            .map(map_dicts::ground_cover)
            .unwrap_or_default()
    }

    /// Everything placed on the map (barricades, ammo boxes), as Dictionaries:
    /// id, kind, position (centre of its base), yaw, and size (length across
    /// its front, height, thickness front to back). For overviews such as the
    /// tactical map; to show objects in the world use `get_map_objects_near`.
    #[func]
    fn get_map_objects(&self) -> VarArray {
        self.sim.map().map(map_dicts::objects).unwrap_or_default()
    }

    /// The objects within `radius` metres of `centre` (found through the
    /// core's spatial index, so the cost depends on what's nearby, not on the
    /// size of the map). Same fields as `get_map_objects`, in id order.
    #[func]
    fn get_map_objects_near(&self, centre: Vector3, radius: f32) -> VarArray {
        self.sim
            .map()
            .map(|m| map_dicts::objects_near(m, centre, radius))
            .unwrap_or_default()
    }

    /// "blue" or "red": the side the player fights for.
    #[func]
    fn get_player_side(&self) -> GString {
        GString::from(self.sim.player_side().name())
    }

    /// Every soldier as a Dictionary (id, name, rank, role, unit, position,
    /// health, life, weapon, rounds, magazines, ...), sorted by id.
    #[func]
    fn get_soldiers(&mut self) -> VarArray {
        let mut out = VarArray::new();
        for s in self.sim.soldiers() {
            let [px, py, pz] = s.position;
            let mags: PackedInt32Array = s.magazines.iter().map(|m| *m as i32).collect();
            let d = vdict! {
                "id" => &(s.id as i64).to_variant(),
                "side" => &s.side.name().to_variant(),
                "name" => &s.name.to_variant(),
                "rank" => &s.rank.abbrev().to_variant(),
                "role" => &s.role.name().to_variant(),
                "role_abbrev" => &s.role.abbrev().to_variant(),
                "unit_id" => &(s.unit_id as i64).to_variant(),
                "unit_name" => &s.unit_name.to_variant(),
                "fire_team" => &s.fire_team.map_or("", |t| t.name()).to_variant(),
                "slot" => &(s.slot as i64).to_variant(),
                "is_player" => &s.is_player.to_variant(),
                "is_officer" => &s.is_officer.to_variant(),
                "position" => &Vector3::new(px, py, pz).to_variant(),
                "yaw" => &s.yaw.to_variant(),
                "stance" => &s.stance.name().to_variant(),
                "health" => &s.health.to_variant(),
                "max_health" => &s.max_health.to_variant(),
                "life" => &s.life.name().to_variant(),
                "veterancy" => &s.veterancy.name().to_variant(),
                "suppression" => &s.suppression.to_variant(),
                "weapon_id" => &s.weapon_id.to_variant(),
                "rounds_in_weapon" => &(s.rounds_in_weapon as i64).to_variant(),
                "magazines" => &mags.to_variant(),
                "reserve_rounds" => &(s.reserve_rounds as i64).to_variant(),
                "frag_grenades" => &(s.frag_grenades as i64).to_variant(),
                "smoke_grenades" => &(s.smoke_grenades as i64).to_variant(),
                "field_dressings" => &(s.field_dressings as i64).to_variant(),
                "activity" => &s.activity.name().to_variant(),
                "has_fire_target" => &s.fire_target.is_some().to_variant(),
                "fire_target" => &v3(s.fire_target.unwrap_or_default()).to_variant(),
                "out_of_ammo" => &s.out_of_ammo.to_variant(),
            };
            out.push(&d.to_variant());
        }
        out
    }

    /// Every unit (platoon, squads) as a Dictionary, sorted by id.
    #[func]
    fn get_units(&mut self) -> VarArray {
        let mut out = VarArray::new();
        for u in self.sim.units() {
            let soldiers: PackedInt32Array = u.soldier_ids.iter().map(|i| *i as i32).collect();
            let children: PackedInt32Array = u.child_unit_ids.iter().map(|i| *i as i32).collect();
            let kind = u.kind.key();
            let d = vdict! {
                "id" => &(u.id as i64).to_variant(),
                "kind" => &kind.to_variant(),
                "name" => &u.name.to_variant(),
                "callsign" => &u.callsign.to_variant(),
                "parent_id" => &u.parent_id.map_or(-1, |p| p as i64).to_variant(),
                "leader_soldier_id" => &u.leader_soldier_id.map_or(-1, |p| p as i64).to_variant(),
                "soldier_ids" => &soldiers.to_variant(),
                "child_unit_ids" => &children.to_variant(),
                "order" => &u.order.map_or("none", |o| o.name()).to_variant(),
                "order_target" => &v3(u.order.map_or([0.0; 3], |o| o.target())).to_variant(),
                "status" => &u.status.to_variant(),
                "rounds" => &(u.rounds as i64).to_variant(),
                "side" => &u.side.name().to_variant(),
                "controller" => &u.controller.name().to_variant(),
                "task" => &u.task.map_or("none", |t| t.name()).to_variant(),
                "task_point" => &v3(u.task.map_or([0.0; 3], |t| t.point())).to_variant(),
                "task_stage" => &u.task_stage.map_or("", |t| t.name()).to_variant(),
                "playbook" => &u.playbook.map_or("", |p| p.name()).to_variant(),
                "plan_phase" => &u.plan_phase.map_or("", |p| p.name()).to_variant(),
                "fire_mode" => &u.fire_mode.name().to_variant(),
                "orders" => &u.orders.iter().map(|o| GString::from(*o)).collect::<PackedStringArray>().to_variant(),
                "queue" => &queue_dicts(&u.queue).to_variant(),
                "route" => &u.route.iter().map(|p| v3(*p)).collect::<PackedVector3Array>().to_variant(),
                "fire_bases" => &u.fire_bases.iter().map(|p| v3(*p)).collect::<PackedVector3Array>().to_variant(),
                "form_up" => &u.form_up.map_or(Variant::nil(), |p| v3(p).to_variant()),
                "formation" => &u.formation.shape.name().to_variant(),
                "spacing" => &u.formation.spacing.name().to_variant(),
            };
            out.push(&d.to_variant());
        }
        out
    }

    /// Developer edit mode: put units (by unit id, either side) down at
    /// `target` facing `facing` (yaw), keeping their formation's shape. Only
    /// while the AI is in command (dev mode); their AI platoons plan again.
    /// Returns false if nothing was placed.
    #[func]
    fn dev_place_units(
        &mut self,
        unit_ids: PackedInt32Array,
        target: Vector3,
        facing: f32,
    ) -> bool {
        self.sim
            .dev_place_units(&ids_of(&unit_ids), [target.x, target.y, target.z], facing)
    }

    /// Order units (by unit id) to move to `target` and face `facing` (yaw).
    /// `after`: queue it after their current orders (Shift) instead of now.
    /// Applied on the next tick; each unit answers with `order_acknowledged`
    /// (or `order_queued`).
    #[func]
    fn order_move(
        &mut self,
        unit_ids: PackedInt32Array,
        target: Vector3,
        facing: f32,
        after: bool,
    ) {
        let target = [target.x, target.y, target.z];
        self.sim
            .player_order(&ids_of(&unit_ids), Order::MoveTo { target, facing }, after);
    }

    /// Order units (by unit id) to fire a magazine each at `target` (now, or
    /// `after` their current orders).
    #[func]
    fn order_fire_at(&mut self, unit_ids: PackedInt32Array, target: Vector3, after: bool) {
        let target = [target.x, target.y, target.z];
        self.sim
            .player_order(&ids_of(&unit_ids), Order::FireAt { target }, after);
    }

    /// Order units (by unit id) to take cover from an enemy at `threat` (a
    /// point on the ground): each soldier gets behind the nearest tree, rock
    /// or sandbags on the far side from it. Now, or `after` their current
    /// orders.
    #[func]
    fn order_take_cover(&mut self, unit_ids: PackedInt32Array, threat: Vector3, after: bool) {
        let threat = [threat.x, threat.y, threat.z];
        self.sim
            .player_order(&ids_of(&unit_ids), Order::TakeCover { threat }, after);
    }

    /// Change units' formation (shape and spacing by name, e.g. "arrowhead",
    /// "open"), now or `after` their current orders. Unknown names are
    /// reported and ignored.
    #[func]
    fn order_formation(
        &mut self,
        unit_ids: PackedInt32Array,
        shape: GString,
        spacing: GString,
        after: bool,
    ) {
        let (Some(shape), Some(spacing)) = (
            FormationShape::from_name(&shape.to_string()),
            Spacing::from_name(&spacing.to_string()),
        ) else {
            godot_error!("unknown formation {shape} / {spacing}");
            return;
        };
        self.sim.player_order(
            &ids_of(&unit_ids),
            Order::SetFormation { shape, spacing },
            after,
        );
    }

    /// Set units' fire mode by name ("hold_fire", "return_fire", "alert"),
    /// now or `after` their current orders. It holds through later moves.
    #[func]
    fn order_fire_mode(&mut self, unit_ids: PackedInt32Array, mode: GString, after: bool) {
        let Some(mode) = FireMode::from_name(&mode.to_string()) else {
            godot_error!("unknown fire mode {mode}");
            return;
        };
        self.sim
            .player_order(&ids_of(&unit_ids), Order::SetFireMode { mode }, after);
    }

    /// Every formation shape's name, in menu order.
    #[func]
    fn formation_names(&self) -> PackedStringArray {
        FormationShape::ALL
            .iter()
            .map(|f| GString::from(f.name()))
            .collect()
    }

    /// Ground heights for many AI soldiers at once.
    #[func]
    fn set_soldier_heights(&mut self, soldier_ids: PackedInt32Array, heights: PackedFloat32Array) {
        let ids: Vec<u32> = soldier_ids.as_slice().iter().map(|i| *i as u32).collect();
        self.sim.set_soldier_heights(&ids, heights.as_slice());
    }

    /// Tell the sim the ground height under an AI soldier.
    #[func]
    fn set_soldier_height(&mut self, soldier_id: i64, y: f32) -> bool {
        self.sim.set_soldier_height(soldier_id as u32, y)
    }

    /// The player fired one round from `origin` along `direction` (use the
    /// camera: its position and -basis.z, so rounds go where the crosshair
    /// points). The sim traces it and applies any hit next tick.
    #[func]
    fn report_player_shot(&mut self, origin: Vector3, direction: Vector3) -> bool {
        self.sim.player_fire(
            [origin.x, origin.y, origin.z],
            [direction.x, direction.y, direction.z],
        )
    }

    /// Dev mode: hand the player's platoon (and the player's own soldier) to
    /// the AI to finish the current objective.
    #[func]
    fn hand_over_to_ai(&mut self) {
        self.sim.hand_over_to_ai();
    }

    /// Leave dev mode: the player commands their platoon again.
    #[func]
    fn take_command(&mut self) {
        self.sim.take_command();
    }

    /// True while the AI commands the player's platoon.
    #[func]
    fn is_ai_in_command(&self) -> bool {
        self.sim.ai_in_command()
    }

    /// A unit's mission: { briefing, kind, area_name, area_centre,
    /// area_radius, complete, objectives: [{ id, name, kind, task, point,
    /// state, after }] }. Empty if it has none.
    #[func]
    fn get_mission(&mut self, unit_id: i64) -> VarDictionary {
        let Some(m) = self.sim.mission(unit_id as u32) else {
            return VarDictionary::new();
        };
        let mut objectives = VarArray::new();
        for o in &m.objectives {
            let after: PackedStringArray =
                o.after.iter().map(|a| GString::from(a.as_str())).collect();
            let task = m.task_for(o.kind);
            let d = vdict! {
                "id" => &o.id.to_variant(),
                "name" => &o.name.to_variant(),
                "kind" => &o.kind.name().to_variant(),
                "task" => &task.name().to_variant(),
                "point" => &v3(task.point()).to_variant(),
                "state" => &o.state.name().to_variant(),
                "after" => &after.to_variant(),
            };
            objectives.push(&d.to_variant());
        }
        let area = m.area();
        vdict! {
            "briefing" => &m.briefing.to_variant(),
            "kind" => &m.kind.name().to_variant(),
            "area_name" => &area.name.to_variant(),
            "area_centre" => &v3(area.centre).to_variant(),
            "area_radius" => &area.radius.to_variant(),
            "complete" => &m.is_complete().to_variant(),
            "objectives" => &objectives.to_variant(),
        }
    }

    /// Developer tool: run one tick system by system; returns how long each
    /// took (ms), by system name.
    #[func]
    fn dev_profile_tick(&mut self) -> VarDictionary {
        let mut out = VarDictionary::new();
        for (name, ms) in self.sim.profile_tick() {
            out.set(name, ms);
        }
        self.flush_events();
        out
    }

    /// Developer tool: bring a dead player back to life.
    #[func]
    fn dev_revive_player(&mut self) {
        self.sim.dev_revive_player();
    }

    /// The player fired: rounds left in the inserted magazine.
    #[func]
    fn report_player_rounds(&mut self, rounds: i64) {
        self.sim.report_player_rounds(rounds.max(0) as u32);
    }

    /// Swap the player's magazine. Returns rounds in the new magazine, or -1
    /// if there are no loaded spare magazines left.
    #[func]
    fn player_reload(&mut self) -> i64 {
        self.sim.player_reload().map_or(-1, |r| r as i64)
    }

    /// Refill the player's spare magazines from an ammo box. Returns how many
    /// full spare magazines they now carry, or -1 if they can't be resupplied.
    #[func]
    fn player_resupply(&mut self) -> i64 {
        self.sim.player_resupply().map_or(-1, |m| m as i64)
    }

    /// Advance exactly one tick (works while paused).
    #[func]
    fn step(&mut self) {
        self.sync_config();
        self.sim.step();
        let tick = self.sim.clock().tick as i64;
        self.signals().ticked().emit(tick, 1);
        self.flush_events();
    }

    /// Start the event log (if `log_events`), replacing last run's.
    fn open_log(&mut self) {
        self.log = None;
        if !self.log_events {
            return;
        }
        let path = ProjectSettings::singleton()
            .globalize_path(&self.event_log_path)
            .to_string();
        let header = format!(
            "Lead the Way sim event log · {} · {} ticks/s",
            Time::singleton().get_datetime_string_from_system(),
            self.tick_rate_hz
        );
        match EventLog::create(Path::new(&path), 1.0 / self.tick_rate_hz, &header) {
            Ok(log) => {
                self.log = Some(log);
                self.log_flushed_at = self.sim.clock().tick;
                godot_print!("[log] sim events -> {path}");
            }
            Err(e) => {
                godot_error!("event log {path}: {e}");
            }
        }
    }

    /// A free-text line in the event log (game started, save loaded...).
    fn log_note(&mut self, text: &str) {
        let tick = self.sim.clock().tick;
        if let Some(log) = &mut self.log {
            log.note(tick, text);
        }
    }

    /// Push the log to its file about once a sim second.
    fn flush_log_if_due(&mut self) {
        let tick = self.sim.clock().tick;
        let every = self.tick_rate_hz.max(1.0) as u64;
        if tick.saturating_sub(self.log_flushed_at) < every && tick >= self.log_flushed_at {
            return;
        }
        self.log_flushed_at = tick;
        if let Some(log) = &mut self.log
            && let Err(e) = log.flush(tick)
        {
            godot_error!("event log: {e}");
            self.log = None;
        }
    }

    /// Log and emit a `sim_event` signal for everything the sim produced.
    fn flush_events(&mut self) {
        let tick = self.sim.clock().tick;
        let events = self.sim.drain_events();
        if let Some(log) = &mut self.log {
            for event in &events {
                log.record(tick, event);
            }
        }
        self.flush_log_if_due();
        for event in events {
            let (kind, data) = match event {
                SimEvent::PlayerMovementChanged {
                    tick,
                    stance,
                    gait,
                    speed,
                } => (
                    "player_movement_changed",
                    vdict! {
                        "tick" => &(tick as i64).to_variant(),
                        "stance" => &stance.name().to_variant(),
                        "gait" => &gait.name().to_variant(),
                        "speed" => &speed.to_variant(),
                    },
                ),
                SimEvent::PlatoonSpawned {
                    unit_id,
                    soldiers,
                    side,
                } => (
                    "platoon_spawned",
                    vdict! {
                        "unit_id" => &(unit_id as i64).to_variant(),
                        "soldiers" => &(soldiers as i64).to_variant(),
                        "side" => &side.name().to_variant(),
                    },
                ),
                SimEvent::TaskAssigned {
                    unit_id,
                    callsign,
                    task,
                } => (
                    "task_assigned",
                    vdict! {
                        "unit_id" => &(unit_id as i64).to_variant(),
                        "callsign" => &callsign.to_variant(),
                        "task" => &task.to_variant(),
                    },
                ),
                SimEvent::TaskComplete {
                    unit_id,
                    callsign,
                    task,
                } => (
                    "task_complete",
                    vdict! {
                        "unit_id" => &(unit_id as i64).to_variant(),
                        "callsign" => &callsign.to_variant(),
                        "task" => &task.to_variant(),
                    },
                ),
                SimEvent::PlanMade {
                    unit_id,
                    callsign,
                    playbook,
                } => (
                    "plan_made",
                    vdict! {
                        "unit_id" => &(unit_id as i64).to_variant(),
                        "callsign" => &callsign.to_variant(),
                        "playbook" => &playbook.to_variant(),
                    },
                ),
                SimEvent::Reloaded {
                    soldier_id,
                    rounds,
                    magazines_left,
                } => (
                    "reloaded",
                    vdict! {
                        "soldier_id" => &(soldier_id as i64).to_variant(),
                        "rounds" => &(rounds as i64).to_variant(),
                        "magazines_left" => &(magazines_left as i64).to_variant(),
                    },
                ),
                SimEvent::Resupplied {
                    soldier_id,
                    magazines,
                } => (
                    "resupplied",
                    vdict! {
                        "soldier_id" => &(soldier_id as i64).to_variant(),
                        "magazines" => &(magazines as i64).to_variant(),
                    },
                ),
                SimEvent::OrderAcknowledged {
                    unit_id,
                    callsign,
                    order,
                } => (
                    "order_acknowledged",
                    vdict! {
                        "unit_id" => &(unit_id as i64).to_variant(),
                        "callsign" => &callsign.to_variant(),
                        "order" => &order.to_variant(),
                    },
                ),
                SimEvent::UnitInPosition { unit_id, callsign } => (
                    "unit_in_position",
                    vdict! {
                        "unit_id" => &(unit_id as i64).to_variant(),
                        "callsign" => &callsign.to_variant(),
                    },
                ),
                SimEvent::ObjectiveStarted {
                    unit_id,
                    callsign,
                    objective,
                } => (
                    "objective_started",
                    vdict! {
                        "unit_id" => &(unit_id as i64).to_variant(),
                        "callsign" => &callsign.to_variant(),
                        "objective" => &objective.to_variant(),
                    },
                ),
                SimEvent::ObjectiveComplete {
                    unit_id,
                    callsign,
                    objective,
                } => (
                    "objective_complete",
                    vdict! {
                        "unit_id" => &(unit_id as i64).to_variant(),
                        "callsign" => &callsign.to_variant(),
                        "objective" => &objective.to_variant(),
                    },
                ),
                SimEvent::MissionComplete {
                    unit_id,
                    callsign,
                    mission,
                } => (
                    "mission_complete",
                    vdict! {
                        "unit_id" => &(unit_id as i64).to_variant(),
                        "callsign" => &callsign.to_variant(),
                        "mission" => &mission.to_variant(),
                    },
                ),
                SimEvent::CommandHandedOver { unit_id, to_ai } => (
                    "command_handed_over",
                    vdict! {
                        "unit_id" => &(unit_id as i64).to_variant(),
                        "to_ai" => &to_ai.to_variant(),
                    },
                ),
                SimEvent::DevPlaced { unit_ids, target } => (
                    "dev_placed",
                    vdict! {
                        "unit_ids" => &unit_ids.iter().map(|i| *i as i32).collect::<PackedInt32Array>().to_variant(),
                        "target" => &v3(target).to_variant(),
                    },
                ),
                SimEvent::OrderQueued {
                    unit_id,
                    callsign,
                    order,
                    place,
                } => (
                    "order_queued",
                    vdict! {
                        "unit_id" => &(unit_id as i64).to_variant(),
                        "callsign" => &callsign.to_variant(),
                        "order" => &order.to_variant(),
                        "place" => &(place as i64).to_variant(),
                    },
                ),
                SimEvent::FireMissionComplete { unit_id, callsign } => (
                    "fire_mission_complete",
                    vdict! {
                        "unit_id" => &(unit_id as i64).to_variant(),
                        "callsign" => &callsign.to_variant(),
                    },
                ),
                SimEvent::ShotFired {
                    soldier_id,
                    target,
                    rounds,
                } => (
                    "shot_fired",
                    vdict! {
                        "soldier_id" => &(soldier_id as i64).to_variant(),
                        "target" => &v3(target).to_variant(),
                        "rounds" => &(rounds as i64).to_variant(),
                    },
                ),
                SimEvent::SoldierKilled {
                    soldier_id,
                    side,
                    by_soldier_id,
                } => (
                    "soldier_killed",
                    vdict! {
                        "soldier_id" => &(soldier_id as i64).to_variant(),
                        "side" => &side.name().to_variant(),
                        "by_soldier_id" => &(by_soldier_id as i64).to_variant(),
                    },
                ),
                SimEvent::OutOfAmmo { soldier_id } => (
                    "out_of_ammo",
                    vdict! { "soldier_id" => &(soldier_id as i64).to_variant() },
                ),
                SimEvent::TakingCover {
                    unit_id,
                    callsign,
                    in_cover,
                    soldiers,
                } => (
                    "taking_cover",
                    vdict! {
                        "unit_id" => &(unit_id as i64).to_variant(),
                        "callsign" => &callsign.to_variant(),
                        "in_cover" => &(in_cover as i64).to_variant(),
                        "soldiers" => &(soldiers as i64).to_variant(),
                    },
                ),
                SimEvent::MovingOn { unit_id, callsign } => (
                    "moving_on",
                    vdict! {
                        "unit_id" => &(unit_id as i64).to_variant(),
                        "callsign" => &callsign.to_variant(),
                    },
                ),
            };
            self.signals().sim_event().emit(&GString::from(kind), &data);
        }
    }

    fn sync_config(&mut self) {
        self.sim.config = SimConfig {
            tick_rate_hz: self.tick_rate_hz,
            time_scale: self.time_scale,
            max_ticks_per_update: self.max_ticks_per_frame.clamp(1, 1024) as u32,
            paused: self.paused,
        };
    }
}

fn v3(p: [f32; 3]) -> Vector3 {
    Vector3::new(p[0], p[1], p[2])
}

/// Unit ids from Godot.
fn ids_of(unit_ids: &PackedInt32Array) -> Vec<u32> {
    unit_ids.as_slice().iter().map(|i| *i as u32).collect()
}

/// A unit's queued orders: [{ order, target }].
fn queue_dicts(queue: &[Order]) -> VarArray {
    let mut out = VarArray::new();
    for o in queue {
        let d = vdict! {
            "order" => &o.name().to_variant(),
            "target" => &v3(o.target()).to_variant(),
        };
        out.push(&d.to_variant());
    }
    out
}
