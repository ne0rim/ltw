//! Reading the ground to fight on it: cover, what the enemy can see, covered
//! routes, and where to put fire bases and the assault.
//!
//! - `weights` : every trade-off, in metres of walking it's worth
//! - `ground`  : cover, canopy and enemy sight for each patch of ground
//! - `route`   : the most covered way from A to B (and to many Bs at once)
//! - `approach`: where to form up before an attack, and the way there
//! - `cover`   : one soldier's cover from one threat (behind a trunk, a rock,
//!   sandbags), checked against the line of fire
//! - `sites`   : fire base spots (that can see the enemy) and an assault
//!   form-up from another direction
//!
//! These are plain functions over the map; the command systems call them
//! when a commander makes a plan (`systems::command`), and the order systems
//! call `cover` when soldiers take cover (`systems::orders::take_cover`).

pub mod approach;
pub mod cover;
pub mod ground;
pub mod route;
pub mod sites;
pub mod weights;

#[cfg(test)]
mod tests;

pub use approach::{Approach, choose_approach, spread_out};
pub use cover::{CoverSpot, find_cover, is_covered};
pub use ground::Ground;
pub use route::{CostField, covered_route};
pub use sites::{AttackSites, attack_sites};
