//! AI command: how an AI-controlled unit turns its task into action.
//!
//! - `platoon` : a commander with sub-units picks a playbook for its task
//!   (harbour when idle, linear or all-round defence, fire base + assault,
//!   two up, bounding advance, patrol, withdraw) and gives each sub-unit a
//!   task, then moves the plan through its phases
//! - `section` : a unit without sub-units carries out its task by giving
//!   itself orders (move, fire)
//! - `mission` : a unit with a `Mission` works out its objectives (choosing a
//!   covered approach for an attack) and takes them on one at a time, as
//!   tasks; objectives complete by condition (for any controller)
//! - `geometry`: points around an objective (fire base, form-up, frontage)
//!
//! These systems only *decide*. They write orders into `PendingOrders` with
//! `Issuer::Ai`, and those go through the same checks as the player's orders.
//! They run before `apply_orders`, so their orders take effect the same tick.
//!
//! Units are processed in unit-id order so random choices happen in the same
//! order every run (and after loading a save).

mod geometry;
mod mission;
mod platoon;
mod section;
#[cfg(test)]
mod tests;

pub use mission::run_missions;
pub use platoon::command_platoons;
pub use section::command_sections;

/// Tuning for AI commanders. They'll move into data files later.
pub mod tuning {
    /// How far back from the objective a fire base sets up (m).
    pub const FIRE_BASE_RANGE: f32 = 150.0;
    /// Once the assault goes in, the fire base shifts its fire this far
    /// beyond the objective (m).
    pub const SHIFT_FIRE_BEYOND: f32 = 80.0;
    /// Form-up point for an assault: distance back from the objective (m)...
    pub const FORM_UP_BACK: f32 = 110.0;
    /// ...and out to the flank (m).
    pub const FORM_UP_FLANK: f32 = 90.0;
    /// Spacing between two sections moving side by side (m).
    pub const SECTION_SPACING: f32 = 30.0;
    /// Reserve and HQ stay this far behind the leading sections (m).
    pub const RESERVE_BACK: f32 = 70.0;
    /// Width of a platoon's defensive frontage, centre to flank (m).
    pub const DEFENCE_FRONTAGE: f32 = 40.0;
    /// Beyond this distance a fire base or bounding is worth the time; closer,
    /// a direct assault is favoured. Only weightings: any playbook can happen.
    pub const LONG_ATTACK: f32 = 120.0;
    /// Beyond this, bounding is as likely as a fire base.
    pub const VERY_LONG_ATTACK: f32 = 250.0;
    /// How far each bound carries the moving section past the furthest line (m).
    pub const BOUND: f32 = 50.0;
    /// When bounding gets this close to the objective, the lead assaults (m).
    pub const FINAL_ASSAULT_RANGE: f32 = 60.0;
    /// Radius of an idle platoon's all-round perimeter (m).
    pub const HARBOUR_RADIUS: f32 = 25.0;
    /// Radius of an all-round defence (m).
    pub const ALL_ROUND_RADIUS: f32 = 40.0;
    /// Radius of the HQ's small circle in the middle of a perimeter (m).
    pub const HQ_HOLD_RADIUS: f32 = 6.0;
    /// Radius a lone section holds all-round in (m).
    pub const SECTION_HOLD_RADIUS: f32 = 8.0;
    /// A defending platoon mans barricades this close to its position (m)...
    pub const PREPARED_RADIUS: f32 = 90.0;
    /// ...that face within this many degrees of the threat.
    pub const PREPARED_FACING_DEG: f32 = 60.0;
    /// How far behind a barricade's rear face its defenders kneel (m).
    pub const BEHIND_BARRICADE: f32 = 0.5;
    /// Distance between sections in a patrol wedge (m).
    pub const PATROL_SPACING: f32 = 30.0;

    // Flanking attack: two fire bases and a flanking section.
    /// The two fire bases sit this far apart, across the axis (m).
    pub const FIRE_BASE_SPREAD: f32 = 70.0;
    /// The flanking section forms up this far out to the side of the
    /// objective (m)...
    pub const FLANK_FORM_UP_SIDE: f32 = 140.0;
    /// ...and this far back from it (m).
    pub const FLANK_FORM_UP_BACK: f32 = 40.0;

    // Missions.
    /// An attack's form-up point is this far outside the area (m).
    pub const APPROACH_STANDOFF: f32 = 200.0;
    /// Form-up points are tried this far either side of the direct line (deg)...
    pub const APPROACH_ARC_DEG: f32 = 90.0;
    /// ...every this many degrees.
    pub const APPROACH_STEP_DEG: f32 = 15.0;
    /// Extra cost (as metres of walking) of a form-up point the area can see.
    pub const EXPOSED_PENALTY: f32 = 400.0;
    /// Sections following a route in column keep this far apart (m).
    pub const COLUMN_GAP: f32 = 25.0;
    /// Form-up points stay this far inside the map edge (m).
    pub const MAP_EDGE_MARGIN: f32 = 20.0;
    /// An attack that ends with the objective not met goes again after this
    /// long (s).
    pub const RETRY_AFTER_S: f64 = 30.0;
    /// The commander counts as at the form-up point within this distance (m).
    pub const APPROACH_REACHED: f32 = 25.0;
}
