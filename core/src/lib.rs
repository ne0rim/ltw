//! Lead the Way simulation core. Pure Rust, no Godot dependency.
//!
//! - `ballistics`  : accuracy formula, bullet paths, hit tests (pure maths)
//! - `components/` : data attached to entities (one file per area)
//! - `entities/`   : what each kind of entity is made of, and spawning
//! - `systems/`    : per-tick logic
//! - `data`        : game content loaded from `core/data/*.json`
//! - `sim`         : the fixed-tick simulation and its public API
//! - `events`      : messages back to the client
//! - `event_log`   : buffered log of sim events, repeats collapsed
//! - `formation`   : formation shapes and where each member stands (pure maths)
//! - `map`         : map definitions (terrain, objects, forces, start positions)
//!   and the active map
//! - `rng`         : seeded random numbers
//! - `save`        : save files (world <-> plain data)
//! - `tactics`     : reading the ground: cover, enemy sight, covered routes,
//!   fire base and assault sites

pub mod ballistics;
pub mod components;
pub mod data;
pub mod entities;
pub mod event_log;
pub mod events;
pub mod formation;
pub mod map;
pub mod rng;
pub mod save;
pub mod sim;
pub mod systems;
pub mod tactics;

pub use components::{Gait, PlayerControlled, PlayerReport, Stance, Transform, Velocity};
pub use events::SimEvent;
pub use sim::{Sim, SimClock, SimConfig, SoldierInfo, UnitInfo};
