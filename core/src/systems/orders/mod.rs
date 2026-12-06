//! Unit orders. The client queues them (`Sim::order_move`, `Sim::order_fire_at`);
//! they are applied at the start of the next tick so every system sees the
//! same state. Units acknowledge orders and report back through `SimEvent`s.
//!
//! - `apply`   : take pending orders, refuse those the unit's kind can't
//!   take, queue those given "after" (Shift), hand the rest to their order
//!   type and acknowledge; start a unit's next queued order when it's done
//! - `move_to` : `Order::MoveTo` / `Order::Perimeter` - formation or arc goals,
//!   walking, "in position"; the order ends when everyone has arrived
//! - `fire_at` : `Order::FireAt` - fire missions and shooting;
//!   each soldier fires one magazine's worth, then the order ends
//! - `take_cover`: `Order::TakeCover` - everyone behind the nearest cover
//!   from a threat; and units on the move break off into cover when fired
//!   on, then carry on once it's quiet
//! - `reload`  : AI soldiers change magazines whenever their rifle is empty
//! - `queries` : named queries shared by the order systems
//!
//! To add an order type: add a variant to `Order`, a file here with an
//! `assign` function (and any per-tick systems), and a match arm in `apply`.
//!
//! The player-controlled soldier is never moved or fired by these systems.

mod apply;
mod fire_at;
mod move_to;
mod queries;
mod reload;
mod take_cover;

pub use apply::{OrderRequest, PendingOrders, When, apply_orders, start_queued_orders};
pub use fire_at::{fire_control, report_fire_complete};
pub use move_to::{move_soldiers, report_in_position};
pub use reload::reload_weapons;
pub use take_cover::react_to_fire;

/// Tuning values for orders. They'll move into data files later.
pub mod tuning {
    /// Walking pace for ordered moves (m/s).
    pub const MOVE_SPEED: f32 = 2.5;
    /// Close enough to a move goal to count as arrived (m).
    pub const ARRIVE_DISTANCE: f32 = 0.35;
    /// Time to change magazines (s).
    pub const RELOAD_SECONDS: f32 = 3.0;
    /// Seconds between aimed single shots for riflemen (min, max).
    pub const RIFLE_INTERVAL: (f32, f32) = (1.1, 2.4);
    /// Seconds between bursts for machine gunners (min, max).
    pub const GUNNER_INTERVAL: (f32, f32) = (0.9, 1.7);
    pub const GUNNER_BURST: u32 = 3;
    /// Longest random delay before a unit's first shots (s), so its soldiers
    /// don't all fire in unison.
    pub const FIRST_SHOT_STAGGER: f32 = 1.2;
}
