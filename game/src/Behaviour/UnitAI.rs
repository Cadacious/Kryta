//! What drives a body no player does: the reference's `UnitAI` and `CreatureAI`.
//!
//! A behaviour is given to a body of a running copy ([`RunningCopy::set_behaviour`]). After everything
//! else in a step it hears what happened to its body since the last one, in order, and then gets its
//! turn ([`UnitAi::update`], `UnitAI::UpdateAI`). Both times it holds the whole copy, so it can look
//! around and act:
//!
//! - **look:** `body`, `agent_ids`, `living_near`, `distance`, `are_foes`, `is_alive`, `now`;
//! - **act:** `attack`, `stop_attack`, `use_skill`, `stop_using`, `walk_to`, `stop_walking`.
//!
//! Those are the same functions a player's client reaches, with the same refusals, so a foe and a player
//! fight by one set of rules. What it makes happen it hears in the next step.

use std::time::Duration;

use crate::combat::Laws;
use crate::districts::RunningCopy;

/// Something that happened to a body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Happening {
    /// Another body began to attack it (`CreatureAI::AttackedBy`).
    Attacked {
        /// Who.
        by: u32,
    },
    /// It lost health to a hit or a skill (`UnitAI::DamageTaken`).
    Hurt {
        /// Who did it, when it was not its own doing.
        by: Option<u32>,
        /// How much.
        points: u32,
    },
    /// A skill was used on it, or its projectile arrived (`CreatureAI::SpellHit`).
    SkillUsed {
        /// Who used it.
        by: u32,
        /// The skill.
        skill: u32,
    },
    /// It died (`CreatureAI::JustDied`).
    Died {
        /// Who killed it, when somebody did.
        killer: Option<u32>,
    },
    /// It killed another body (`CreatureAI::KilledUnit`).
    Killed {
        /// Who died.
        victim: u32,
    },
    /// It is alive again (`CreatureAI::JustRespawned`).
    Returned,
    /// Its walk reached its end (`CreatureAI::MovementInform`).
    Arrived,
    /// No way leads to the body it was to attack or use a skill on, and it stopped
    /// (`CreatureAI::EnterEvadeMode` with `EVADE_REASON_NO_PATH`).
    NoWay {
        /// Who it could not reach.
        to: u32,
    },
}

/// A body's behaviour. Every method does nothing unless a behaviour says otherwise.
pub trait UnitAi: Send {
    /// Something happened to the body `me`.
    fn happened(&mut self, _me: u32, _what: Happening, _copy: &mut RunningCopy, _laws: &Laws<'_>) {}

    /// The body's turn, every step while it is alive.
    fn update(&mut self, _me: u32, _copy: &mut RunningCopy, _laws: &Laws<'_>, _diff: Duration) {}
}

impl RunningCopy {
    /// Give a body a behaviour, in place of the one it had (`Creature::AIM_Initialize`). Answers whether
    /// there is such a body.
    pub fn set_behaviour(&mut self, agent_id: u32, behaviour: Box<dyn UnitAi>) -> bool {
        let here = self.bodies.contains_key(&agent_id);
        if here {
            self.behaviours.insert(agent_id, behaviour);
        }
        here
    }

    /// Every behaviour hears what happened to its body, then the living ones get their turn.
    pub(crate) fn run_behaviours(&mut self, diff: Duration, laws: &Laws<'_>) {
        let happenings = std::mem::take(&mut self.happenings);
        for (me, what) in happenings {
            self.with_behaviour(me, |behaviour, copy| behaviour.happened(me, what, copy, laws));
        }
        for me in self.behaviours.keys().copied().collect::<Vec<_>>() {
            if self.is_alive(me) {
                self.with_behaviour(me, |behaviour, copy| behaviour.update(me, copy, laws, diff));
            }
        }
    }

    /// A behaviour is out of the copy while it works, so that it can hold the copy. One whose body left
    /// is dropped.
    fn with_behaviour(&mut self, me: u32, work: impl FnOnce(&mut dyn UnitAi, &mut RunningCopy)) {
        let Some(mut behaviour) = self.behaviours.remove(&me).filter(|_| self.bodies.contains_key(&me)) else {
            return;
        };
        work(&mut *behaviour, self);
        // It may have given its own body another one.
        self.behaviours.entry(me).or_insert(behaviour);
    }
}
