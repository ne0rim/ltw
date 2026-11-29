//! The AI's tactical weights, in one place. They'll move into data files later.
//!
//! Costs and values are in **metres of walking**: a weight of 300 means
//! "worth walking 300 m further for". That keeps every trade-off comparable:
//! a longer route against more cover, a better angle against a longer walk.

// ---------------------------------------------------------------- the ground

/// Size of a ground-analysis cell (m). Routes run cell to cell.
pub const CELL_M: f32 = 16.0;
/// Sight lines are checked against the ground this often (m).
pub const SIGHT_STEP_M: f32 = 3.0;
/// Nobody spots a soldier beyond this (m).
pub const SIGHT_MAX_M: f32 = 750.0;
/// Eye height of an enemy watching (crouched behind cover) (m).
pub const WATCHER_EYE_M: f32 = 1.2;
/// Height of a soldier moving carefully (stooped) (m).
pub const MOVER_HEIGHT_M: f32 = 1.0;
/// Objects this close to either end of a sight line don't block it: people
/// look over or round their own cover (m).
pub const OWN_COVER_M: f32 = 3.0;
/// Most watchers used for exposure (spread round the enemy position).
pub const MAX_WATCHERS: usize = 5;
/// Objects within this distance count as cover for a spot (m).
pub const COVER_RADIUS_M: f32 = 8.0;
/// Cover value of a boulder or barricade nearby (stops rounds).
pub const HARD_COVER: f32 = 1.0;
/// Cover value of a tree nearby (a trunk, and something to hide behind).
pub const SOFT_COVER: f32 = 0.5;

// ---------------------------------------------------------------- routes

/// Each metre walked in sight of every watcher costs this many metres more.
/// (Seen by half the watchers: half as much.)
pub const EXPOSED_PER_M: f32 = 4.0;
/// Under tree canopy, being seen counts this much less.
pub const CONCEALMENT: f32 = 0.6;
/// Full cover nearby makes being seen count this much less.
pub const COVER_PROTECTS: f32 = 0.5;
/// Each metre climbed costs this many metres of walking.
pub const CLIMB_PER_M: f32 = 3.0;

// ---------------------------------------------------------------- the approach

/// A form-up point the enemy can see costs this much extra (scaled by how
/// many watchers see it).
pub const FUP_SEEN: f32 = 400.0;

// ---------------------------------------------------------------- fire bases

/// Value of a fire base that can see every enemy on the objective (a fire
/// base that sees none of them, nor the objective, isn't used at all).
pub const FIRE_BASE_SEES_ENEMY: f32 = 300.0;
/// Value of full cover at a fire base.
pub const FIRE_BASE_COVER: f32 = 150.0;
/// Two fire bases must be at least this far round from each other (deg)...
pub const FIRE_BASE_MIN_SPREAD_DEG: f32 = 25.0;
/// ...and get this value for being 60 degrees or more apart (crossfire).
pub const FIRE_BASE_SPREAD: f32 = 120.0;

// ---------------------------------------------------------------- the assault

/// The assault must come in at least this far round from every fire base,
/// so the objective is attacked from two directions (deg).
pub const MIN_ATTACK_ANGLE_DEG: f32 = 60.0;
/// The best angle between the fire and the assault (deg)...
pub const BEST_ATTACK_ANGLE_DEG: f32 = 90.0;
/// ...worth this much.
pub const ATTACK_ANGLE: f32 = 250.0;
/// Value of an assault form-up the enemy can't see at all.
pub const FORM_UP_HIDDEN: f32 = 300.0;
/// Value of full cover at the assault form-up.
pub const FORM_UP_COVER: f32 = 100.0;

/// Up to this many metres are added to every site's score at random, so the
/// same battle doesn't play out the same way every time.
pub const JITTER: f32 = 40.0;

// ---------------------------------------------------------------- pinning

/// Enemy within this distance of the objective are the ones to pin (m).
pub const PIN_RADIUS_M: f32 = 120.0;
/// The enemy count as pinned when their average suppression reaches this
/// (0 calm, 1 pinned flat).
pub const PINNED: f32 = 0.3;
/// If they can't be pinned, the assault goes in anyway after this long with
/// the fire bases firing (s).
pub const PIN_MAX_WAIT_S: f32 = 45.0;

// ---------------------------------------------------------------- playbooks

/// How often each attack playbook is chosen when the ground is known (out of
/// the total). Both use fire to pin and come from two directions.
pub const FLANKING_ATTACK: u32 = 5;
pub const FIRE_BASE_ASSAULT: u32 = 4;
/// Bounding (no separate fire base) still happens now and then.
pub const BOUNDING_ADVANCE: u32 = 1;
