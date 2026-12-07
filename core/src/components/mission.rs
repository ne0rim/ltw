//! A unit's mission, and the objectives it breaks into.
//!
//! Three layers, each worked out from the one above:
//!
//! ```text
//!   Mission    "Assault and capture the hilltop"   (what the player is told)
//!     kind       AttackArea { the hilltop: centre, radius }
//!   Objectives  approach → clear → capture          (the AI works these out)
//!   Task/Plan   each objective becomes the unit's task; its commander picks
//!               a playbook and gives each sub-unit a task (fire base here,
//!               flank there), which becomes orders (move, fire)
//! ```
//!
//! Objectives form a graph: each may wait for others (`after`). They are
//! made from the mission kind the first time the mission runs (see
//! `systems::command::mission`), which also picks the approach. An objective
//! is done when its condition holds (enemy in the area dead, commander in
//! the area), so they work the same whoever commands the unit.

use std::collections::HashSet;

use bevy_ecs::component::Component;
use serde::{Deserialize, Serialize};

use super::command::{Route, TaskKind};

/// A named zone on the map: a circle round `centre`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Area {
    /// How the area is named in objectives, e.g. "the hilltop".
    pub name: String,
    pub centre: [f32; 3],
    pub radius: f32,
}

impl Area {
    /// Is a point inside the area (horizontally)?
    pub fn contains(&self, p: [f32; 3]) -> bool {
        let (dx, dz) = (p[0] - self.centre[0], p[2] - self.centre[2]);
        dx * dx + dz * dz <= self.radius * self.radius
    }
}

/// What the mission is for. The AI turns it into objectives.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum MissionKind {
    /// Kill every enemy in the area, then control it with the unit's
    /// commander. The commander plans the attack from where the unit starts
    /// (fire bases, flanking, covered routes) and sets every section moving
    /// at once.
    AttackArea { area: Area },
    /// Get into the area and hold it against attack from `facing` (yaw
    /// toward the threat).
    DefendArea { area: Area, facing: f32 },
}

impl MissionKind {
    pub fn name(&self) -> &'static str {
        match self {
            Self::AttackArea { .. } => "attack area",
            Self::DefendArea { .. } => "defend area",
        }
    }
    pub fn area(&self) -> &Area {
        match self {
            Self::AttackArea { area } | Self::DefendArea { area, .. } => area,
        }
    }
}

/// One step of a mission. The area is the mission's.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum ObjectiveKind {
    /// Move to a form-up point by a route, and face the area. Missions no
    /// longer make this (the attack is planned from the start line); it is
    /// kept so older saves still load and finish it.
    Approach {
        position: [f32; 3],
        facing: f32,
        route: Route,
    },
    /// Attack into the area. Done when no enemy in it is still fighting.
    Clear,
    /// Take control of the area. Done when the commander is in it and no
    /// enemy is.
    Capture,
    /// Move into defensive positions in the area. Done when in position (or,
    /// for the player, when the commander is in the area).
    Occupy,
    /// Hold the area. Never done: the unit stays until given a new mission.
    Hold,
}

impl ObjectiveKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Approach { .. } => "approach",
            Self::Clear => "clear",
            Self::Capture => "capture",
            Self::Occupy => "occupy",
            Self::Hold => "hold",
        }
    }
}

/// How far an objective has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ObjectiveState {
    /// Not started (it may still be waiting for others).
    #[default]
    Pending,
    /// What the unit is working on.
    Active,
    Done,
}

impl ObjectiveState {
    pub fn name(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Active => "active",
            Self::Done => "done",
        }
    }
}

/// One objective in a mission.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Objective {
    /// Short id other objectives refer to in `after`, e.g. "clear".
    pub id: String,
    /// What the player sees, e.g. "Clear the hilltop of enemy".
    pub name: String,
    pub kind: ObjectiveKind,
    /// Ids of the objectives that must be done before this one can start.
    #[serde(default)]
    pub after: Vec<String>,
    #[serde(default)]
    pub state: ObjectiveState,
}

/// A unit's mission.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mission {
    /// What the player is told, e.g. "Assault and capture the hilltop".
    pub briefing: String,
    pub kind: MissionKind,
    /// Worked out from `kind` when the mission starts (empty until then).
    #[serde(default)]
    pub objectives: Vec<Objective>,
    /// Set once the "mission complete" report has been made.
    #[serde(default)]
    pub reported_complete: bool,
    /// An attack ended without the objective being met: try again from this
    /// tick (a pause to regroup, not instantly).
    #[serde(default)]
    pub retry_tick: Option<u64>,
    /// The way an attack faced (yaw, from where the unit started toward the
    /// area): captured ground is held facing on this way.
    #[serde(default)]
    pub attack_facing: Option<f32>,
}

impl Mission {
    /// A mission whose objectives are worked out when it starts.
    pub fn new(briefing: &str, kind: MissionKind) -> Self {
        Self {
            briefing: briefing.into(),
            kind,
            objectives: Vec::new(),
            reported_complete: false,
            retry_tick: None,
            attack_facing: None,
        }
    }

    pub fn area(&self) -> &Area {
        self.kind.area()
    }

    /// Build the objectives for this mission. `facing` is the way an attack
    /// goes in (yaw from the unit toward the area), if known.
    pub fn make_objectives(&mut self, facing: Option<f32>) {
        self.attack_facing = facing;
        let area = self.area().name.clone();
        let step = |id: &str, name: String, kind: ObjectiveKind, after: &[&str]| Objective {
            id: id.into(),
            name,
            kind,
            after: after.iter().map(|s| s.to_string()).collect(),
            state: ObjectiveState::Pending,
        };
        self.objectives = match self.kind {
            MissionKind::AttackArea { .. } => vec![
                step(
                    "clear",
                    format!("Clear {area} of enemy"),
                    ObjectiveKind::Clear,
                    &[],
                ),
                step(
                    "capture",
                    format!("Capture {area}"),
                    ObjectiveKind::Capture,
                    &["clear"],
                ),
            ],
            MissionKind::DefendArea { .. } => vec![
                step(
                    "occupy",
                    format!("Occupy {area}"),
                    ObjectiveKind::Occupy,
                    &[],
                ),
                step(
                    "hold",
                    format!("Hold {area}"),
                    ObjectiveKind::Hold,
                    &["occupy"],
                ),
            ],
        };
    }

    /// The task that carries out an objective of this mission.
    pub fn task_for(&self, kind: ObjectiveKind) -> TaskKind {
        let area = self.area();
        match (kind, &self.kind) {
            (ObjectiveKind::Approach { facing, route, .. }, _) => TaskKind::Advance {
                route,
                leg: 0,
                facing,
            },
            (ObjectiveKind::Clear, _) => TaskKind::Attack {
                objective: area.centre,
            },
            // Hold what was taken facing on, the way the attack went.
            (ObjectiveKind::Capture, _) => TaskKind::Defend {
                position: area.centre,
                facing: self.attack_facing(),
            },
            (
                ObjectiveKind::Occupy | ObjectiveKind::Hold,
                MissionKind::DefendArea { facing, .. },
            ) => TaskKind::Defend {
                position: area.centre,
                facing: *facing,
            },
            (ObjectiveKind::Occupy | ObjectiveKind::Hold, MissionKind::AttackArea { .. }) => {
                TaskKind::Defend {
                    position: area.centre,
                    facing: self.attack_facing(),
                }
            }
        }
    }

    /// Which way the attack faced, 0 if unknown. (Older saves recorded it
    /// in their form-up objective.)
    fn attack_facing(&self) -> f32 {
        self.attack_facing
            .or_else(|| {
                self.objectives.iter().find_map(|o| match o.kind {
                    ObjectiveKind::Approach { facing, .. } => Some(facing),
                    _ => None,
                })
            })
            .unwrap_or(0.0)
    }

    /// The objective being worked on, if any.
    pub fn active(&self) -> Option<usize> {
        self.objectives
            .iter()
            .position(|o| o.state == ObjectiveState::Active)
    }

    /// The first pending objective whose `after` objectives are all done.
    /// (When several are ready, list order decides for now.)
    pub fn next_ready(&self) -> Option<usize> {
        self.objectives.iter().position(|o| {
            o.state == ObjectiveState::Pending
                && o.after.iter().all(|id| {
                    self.objectives
                        .iter()
                        .any(|p| &p.id == id && p.state == ObjectiveState::Done)
                })
        })
    }

    /// The active objective, or else the one that will start next.
    pub fn current(&self) -> Option<&Objective> {
        self.active()
            .or_else(|| self.next_ready())
            .map(|i| &self.objectives[i])
    }

    /// Every objective done (a mission whose objectives aren't made yet
    /// isn't complete).
    pub fn is_complete(&self) -> bool {
        !self.objectives.is_empty()
            && self
                .objectives
                .iter()
                .all(|o| o.state == ObjectiveState::Done)
    }

    /// Put the active objective back to pending, so it starts afresh (with a
    /// new plan) next tick.
    pub fn restart_active(&mut self) {
        if let Some(i) = self.active() {
            self.objectives[i].state = ObjectiveState::Pending;
        }
    }

    /// Check the mission: a sensible area, and an objective graph where ids
    /// are unique, every `after` names an objective, and nothing waits on
    /// itself (directly or round a loop).
    pub fn validate(&self) -> Result<(), String> {
        if self.area().radius.is_nan() || self.area().radius <= 0.0 {
            return Err(format!("area {:?} needs a radius", self.area().name));
        }
        let mut ids = HashSet::new();
        for o in &self.objectives {
            if !ids.insert(o.id.as_str()) {
                return Err(format!("objective id {:?} is used twice", o.id));
            }
        }
        for o in &self.objectives {
            if let Some(missing) = o.after.iter().find(|id| !ids.contains(id.as_str())) {
                return Err(format!(
                    "{:?} waits for unknown objective {missing:?}",
                    o.id
                ));
            }
        }
        // Kahn's algorithm: repeatedly take objectives whose prerequisites
        // are all taken. Anything left over is on a loop.
        let mut taken: HashSet<&str> = HashSet::new();
        loop {
            let ready: Vec<&str> = self
                .objectives
                .iter()
                .filter(|o| !taken.contains(o.id.as_str()))
                .filter(|o| o.after.iter().all(|id| taken.contains(id.as_str())))
                .map(|o| o.id.as_str())
                .collect();
            if ready.is_empty() {
                break;
            }
            taken.extend(ready);
        }
        if taken.len() == self.objectives.len() {
            Ok(())
        } else {
            let stuck: Vec<&str> = self
                .objectives
                .iter()
                .map(|o| o.id.as_str())
                .filter(|id| !taken.contains(id))
                .collect();
            Err(format!(
                "objectives wait on each other in a loop: {stuck:?}"
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Area, Mission, MissionKind, ObjectiveKind, ObjectiveState};
    use crate::components::{Route, TaskKind};

    fn hilltop() -> Area {
        Area {
            name: "the hilltop".into(),
            centre: [100.0, 0.0, -100.0],
            radius: 40.0,
        }
    }

    fn attack() -> Mission {
        Mission::new(
            "Assault and capture the hilltop",
            MissionKind::AttackArea { area: hilltop() },
        )
    }

    fn ids(m: &Mission) -> Vec<&str> {
        m.objectives.iter().map(|o| o.id.as_str()).collect()
    }

    #[test]
    fn an_attack_is_clear_then_capture() {
        let mut m = attack();
        assert!(!m.is_complete(), "no objectives yet");
        m.make_objectives(Some(1.0));
        assert!(m.validate().is_ok());
        // No form-up point: the attack starts straight away.
        assert_eq!(ids(&m), ["clear", "capture"]);
        assert_eq!(m.objectives[0].name, "Clear the hilltop of enemy");
        assert_eq!(
            m.task_for(ObjectiveKind::Clear),
            TaskKind::Attack {
                objective: [100.0, 0.0, -100.0]
            }
        );
        // Captured ground is held facing the way the attack went.
        assert_eq!(
            m.task_for(ObjectiveKind::Capture),
            TaskKind::Defend {
                position: [100.0, 0.0, -100.0],
                facing: 1.0
            }
        );
        // In order: capture waits for clear.
        assert_eq!(m.next_ready(), Some(0));
        m.objectives[0].state = ObjectiveState::Active;
        assert_eq!(m.next_ready(), None);
        assert_eq!(m.current().unwrap().id, "clear");
        m.restart_active();
        assert_eq!(m.objectives[0].state, ObjectiveState::Pending);
        m.objectives[0].state = ObjectiveState::Done;
        assert_eq!(m.next_ready(), Some(1));
        for o in &mut m.objectives {
            o.state = ObjectiveState::Done;
        }
        assert!(m.is_complete());
    }

    #[test]
    fn an_old_save_with_a_form_up_point_still_holds_facing_its_way() {
        let mut m = attack();
        m.make_objectives(None);
        m.objectives.insert(
            0,
            super::Objective {
                id: "approach".into(),
                name: "Move to the form-up point".into(),
                kind: ObjectiveKind::Approach {
                    position: [0.0; 3],
                    facing: 2.5,
                    route: Route::new(&[[0.0; 3]]),
                },
                after: Vec::new(),
                state: ObjectiveState::Done,
            },
        );
        assert_eq!(
            m.task_for(ObjectiveKind::Capture),
            TaskKind::Defend {
                position: [100.0, 0.0, -100.0],
                facing: 2.5
            }
        );
    }

    #[test]
    fn a_defence_is_occupy_then_hold_facing_the_threat() {
        let mut m = Mission::new(
            "Hold the crossroads",
            MissionKind::DefendArea {
                area: hilltop(),
                facing: 2.0,
            },
        );
        m.make_objectives(None);
        assert_eq!(ids(&m), ["occupy", "hold"]);
        assert_eq!(
            m.task_for(ObjectiveKind::Hold),
            TaskKind::Defend {
                position: [100.0, 0.0, -100.0],
                facing: 2.0
            }
        );
    }

    #[test]
    fn bad_missions_are_rejected() {
        let mut m = attack();
        m.make_objectives(None);
        m.objectives[0].after = vec!["capture".into()];
        assert!(m.validate().is_err(), "loop");
        let mut m = attack();
        m.make_objectives(None);
        m.objectives[1].after = vec!["nope".into()];
        assert!(m.validate().is_err(), "unknown id");
        let mut m = attack();
        m.make_objectives(None);
        m.objectives[1].id = "clear".into();
        assert!(m.validate().is_err(), "duplicate id");
        let mut m = attack();
        if let MissionKind::AttackArea { area } = &mut m.kind {
            area.radius = 0.0;
        }
        assert!(m.validate().is_err(), "no radius");
    }
}
