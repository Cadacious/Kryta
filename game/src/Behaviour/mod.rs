//! `game/Behaviour/` - the reference's `src/server/game/AI/` (40 files).
//!
//! Renamed: the reference calls this directory `AI/`.
//!
//! What is here is where a behaviour plugs in, and none of its decisions: [`UnitAi`], the reference's
//! `UnitAI` and `CreatureAI` (`AI/CoreAI/UnitAI.h`, `AI/CreatureAI.h`), and how a running copy calls it.
//! No body has a behaviour yet; who gets which one, and from where, is not designed
//! (`docs/port/34-world-simulation.md`).

#[path = "UnitAI.rs"]
pub mod unit_ai;

pub use unit_ai::{Happening, UnitAi};
