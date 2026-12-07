//! ECS components: the data attached to entities. One file per area.
//!
//! Every component is re-exported here, so code can import from
//! `crate::components` without knowing which file it lives in.

pub mod combat;
pub mod command;
pub mod health;
pub mod identity;
pub mod inventory;
pub mod mission;
pub mod movement;
pub mod orders;
pub mod organisation;
pub mod player;
pub mod transform;
pub mod weapon;

pub use combat::{Activity, FireControl, FireMode, Suppression, Veterancy};
pub use command::{
    Controller, Issuer, MAX_ROUTE, Plan, PlanPhase, Playbook, Route, Side, Task, TaskKind,
    TaskStage,
};
pub use health::{Health, LifeState};
pub use identity::{CommissionedOfficer, Rank, Role, Soldier};
pub use inventory::{Inventory, swap_magazine};
pub use mission::{Area, Mission, MissionKind, Objective, ObjectiveKind, ObjectiveState};
pub use movement::{Gait, GoalFacing, MoveGoal, Stance};
pub use orders::{CurrentOrder, FinishingOrders, MAX_QUEUED, Order, OrderQueue};
pub use organisation::{
    FireTeam, Formation, FormationSlot, Leader, Members, ParentUnit, SquadMember, Unit, UnitKind,
};
pub use player::{PlayerBody, PlayerControlled, PlayerReport};
pub use transform::{Transform, Velocity, place, yaw_towards};
pub use weapon::{Holder, WeaponSpec, WeaponState, WeaponStats, weapon_spec};
