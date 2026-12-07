//! Orders given to units, and the order a unit is carrying out.

use bevy_ecs::component::Component;

use crate::formation::{FormationShape, Spacing};

use super::combat::FireMode;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Order {
    /// Walk to `target` and form up facing `facing` (yaw, radians).
    MoveTo { target: [f32; 3], facing: f32 },
    /// Stay put and fire at `target` until given another order.
    FireAt { target: [f32; 3] },
    /// Spread along an arc around `centre`, `radius` metres out, every soldier
    /// facing outward. The arc starts at yaw `start` and runs `sweep` radians
    /// clockwise (TAU = all the way round). Used for all-round security.
    Perimeter {
        centre: [f32; 3],
        radius: f32,
        start: f32,
        sweep: f32,
    },
    /// Change the unit's formation. A moving unit re-forms on the way; a
    /// halted one re-forms where it stands; a firing one keeps firing and uses
    /// it for its next move. Doesn't replace the unit's current order.
    SetFormation {
        shape: FormationShape,
        spacing: Spacing,
    },
    /// Change the unit's fire mode (hold fire, return fire, alert). Like a
    /// formation, it doesn't replace what the unit is doing.
    SetFireMode { mode: FireMode },
    /// Spread evenly along the line from `from` to `to`, all facing `facing`
    /// (yaw); crouched if `crouch` (behind a barricade).
    Line {
        from: [f32; 3],
        to: [f32; 3],
        facing: f32,
        crouch: bool,
    },
    /// Every soldier gets into the nearest cover from `threat` (where the
    /// enemy is): behind a trunk, a rock or sandbags, facing the threat.
    /// Anyone with no cover near drops where they are. Ends when they're all
    /// in cover.
    TakeCover { threat: [f32; 3] },
}

impl Order {
    pub fn name(&self) -> &'static str {
        match self {
            Self::MoveTo { .. } => "move",
            Self::FireAt { .. } => "fire",
            Self::Perimeter { .. } => "perimeter",
            Self::Line { .. } => "line",
            Self::TakeCover { .. } => "take_cover",
            Self::SetFormation { .. } => "formation",
            Self::SetFireMode { .. } => "fire_mode",
        }
    }
    pub fn target(&self) -> [f32; 3] {
        match *self {
            Self::MoveTo { target, .. } | Self::FireAt { target } => target,
            Self::Perimeter { centre, .. } => centre,
            Self::Line { from, to, .. } => midpoint(from, to),
            Self::TakeCover { threat } => threat,
            Self::SetFormation { .. } | Self::SetFireMode { .. } => [0.0; 3],
        }
    }
    /// Orders that walk soldiers somewhere and end when they have all arrived.
    pub fn is_move(&self) -> bool {
        matches!(
            self,
            Self::MoveTo { .. }
                | Self::Perimeter { .. }
                | Self::Line { .. }
                | Self::TakeCover { .. }
        )
    }
    /// Moves that a unit breaks off to take cover when it comes under fire
    /// (and carries on with once the firing dies down).
    pub fn halts_under_fire(&self) -> bool {
        matches!(
            self,
            Self::MoveTo { .. } | Self::Perimeter { .. } | Self::Line { .. }
        )
    }
}

/// Halfway between two points.
pub fn midpoint(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        (a[0] + b[0]) * 0.5,
        (a[1] + b[1]) * 0.5,
        (a[2] + b[2]) * 0.5,
    ]
}

/// Orders waiting their turn: when the current order is done, the first of
/// these starts. Given with "queue" (Shift in the client); an order given
/// without it replaces the current order and clears the queue.
#[derive(Component, Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct OrderQueue(pub Vec<Order>);

/// On a unit the AI has just been handed (dev mode): it carries on with the
/// orders the player gave it, current and queued, and only takes the AI's
/// task once they are all done (`systems::command::section`).
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FinishingOrders;

/// Most orders a unit will hold in its queue.
pub const MAX_QUEUED: usize = 8;

/// The order a unit is carrying out (on platoon/section entities).
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
pub struct CurrentOrder {
    pub order: Option<Order>,
    /// Set once the unit has reported "in position" for its current move.
    pub arrived_reported: bool,
    /// The tick the order was given (or the move last carried on after
    /// taking cover).
    pub given_tick: u64,
    /// The tick the unit broke off its move to take cover from fire (None =
    /// not in cover). The order is kept and carried on with later (see
    /// `systems::orders::take_cover`).
    pub in_cover_since: Option<u64>,
}

impl CurrentOrder {
    /// A fresh order, given on `tick`.
    pub fn new(order: Order, tick: u64) -> Self {
        Self {
            order: Some(order),
            given_tick: tick,
            ..Self::default()
        }
    }
}
