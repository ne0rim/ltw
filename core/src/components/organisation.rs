//! Unit organisation: platoons, sections, fire teams, and each soldier's place.
//!
//!   Platoon (Unit) ─ Members ─▶ Sections (Unit + ParentUnit)
//!   Section        ─ Members ─▶ Soldiers (SquadMember + FormationSlot)

use bevy_ecs::component::Component;
use bevy_ecs::entity::Entity;

use crate::formation::{FormationShape, Spacing};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum UnitKind {
    Platoon,
    PlatoonHeadquarters,
    RifleSection,
}

impl UnitKind {
    pub fn key(self) -> &'static str {
        match self {
            Self::Platoon => "platoon",
            Self::PlatoonHeadquarters => "platoon_hq",
            Self::RifleSection => "rifle_section",
        }
    }

    /// The orders this kind of unit can be given (`Order::name`s). Orders
    /// of any other kind are refused, whoever gives them. A platoon takes
    /// none itself: its sections and HQ are ordered.
    pub fn orders(self) -> &'static [&'static str] {
        match self {
            Self::Platoon => &[],
            // The HQ commands: it moves and forms up, but isn't a fire unit.
            Self::PlatoonHeadquarters => &[
                "move",
                "formation",
                "fire_mode",
                "perimeter",
                "line",
                "take_cover",
            ],
            Self::RifleSection => &[
                "move",
                "fire",
                "formation",
                "fire_mode",
                "perimeter",
                "line",
                "take_cover",
            ],
        }
    }

    pub fn accepts(self, order: &str) -> bool {
        self.orders().contains(&order)
    }
}

/// A platoon or squad.
#[derive(Component, Debug, Clone, PartialEq)]
pub struct Unit {
    pub id: u32,
    pub kind: UnitKind,
    pub name: String,
    pub callsign: String,
}

/// Units or soldiers that belong to this unit, in order.
#[derive(Component, Debug, Clone, PartialEq, Default)]
pub struct Members(pub Vec<Entity>);

#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct Leader(pub Option<Entity>);

#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct ParentUnit(pub Entity);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum FireTeam {
    Alpha,
    Bravo,
}

impl FireTeam {
    pub fn name(self) -> &'static str {
        match self {
            Self::Alpha => "Alpha",
            Self::Bravo => "Bravo",
        }
    }
}

/// A soldier's place in their section (or the platoon HQ).
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct SquadMember {
    pub squad: Entity,
    pub fire_team: Option<FireTeam>,
    /// Position in the section's formation (0 = commander).
    pub slot: u8,
}

/// The formation a unit moves in: its shape and spacing. Members' places are
/// worked out from it each time the unit moves (see `crate::formation`).
#[derive(
    Component, Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize,
)]
pub struct Formation {
    pub shape: FormationShape,
    pub spacing: Spacing,
}

/// A soldier's place in their unit's formation: metres (right, forward) from
/// the unit anchor, in the unit's facing. Recomputed from the unit's
/// `Formation` and its living members whenever the unit moves.
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
pub struct FormationSlot {
    pub right: f32,
    pub forward: f32,
}
