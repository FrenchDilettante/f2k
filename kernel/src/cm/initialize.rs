//! NtInitializeRegistry's rules (`nt::key`'s service): the call that tells the configuration
//! manager the boot has gone far enough for the rest of the registry, which smss makes once, after
//! its BootExecute programs and its file renames (smss.md §2.2, step 8).
//!
//! Its argument is a boot condition, as Windows 2000's: REG_INIT_BOOT_SM (0, smss's call) or
//! REG_INIT_BOOT_SETUP (1, setup's) loads the hives, once per boot; REG_INIT_BOOT_ACCEPTED_BASE
//! plus a control set's number (2 to REG_INIT_MAX_VALID_CONDITION, 1001) accepts the boot, saving
//! that control set as LastKnownGood, once per boot as well. Past the last condition is
//! STATUS_INVALID_PARAMETER, before either rule; a second call of either kind is
//! STATUS_ACCESS_DENIED (CmFirstTime's and CmBootAcceptFirstTime's rule; sminfo's `initreg`
//! prediction). No privilege is asked of the caller, as on Windows 2000.
//!
//! F2K's registry lives in memory, its seed whole from the start, so the load arm has nothing to
//! do yet (registry-persistence.md's slice 7 hangs its hive loading here) and the accept arm saves
//! nothing (its slice 14). A boot without smss (the kernel starting the boot's programs itself)
//! makes smss's call from the kernel before the first program ([`initialize_registry`] with
//! REG_INIT_BOOT_SM), so a program always finds the first call made, as on Windows 2000.

use core::sync::atomic::{AtomicBool, Ordering};

use crate::status::*;

/// smss's boot condition: the hives loaded.
pub const REG_INIT_BOOT_SM: u16 = 0;
/// The first condition that accepts the boot: REG_INIT_BOOT_ACCEPTED_BASE plus a control set's
/// number.
pub const REG_INIT_BOOT_ACCEPTED_BASE: u16 = 2;
/// The last condition there is: REG_INIT_BOOT_ACCEPTED_BASE plus 999.
pub const REG_INIT_MAX_VALID_CONDITION: u16 = REG_INIT_BOOT_ACCEPTED_BASE + 999;

/// What a call did: the hives' load, or the boot's acceptance of the control set numbered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arm {
    Load,
    Accept(u16),
}

/// The once rules' state: whether each arm has run this boot.
pub struct Initialization {
    loaded: AtomicBool,
    accepted: AtomicBool,
}

impl Initialization {
    /// A boot's start: neither arm run.
    pub const fn new() -> Self {
        Initialization {
            loaded: AtomicBool::new(false),
            accepted: AtomicBool::new(false),
        }
    }

    /// A call with `condition` (see the module notes): the arm it runs, or the status refusing it.
    /// Each arm's flag is taken in one atomic step, so of two calls at once one runs it.
    pub fn initialize(&self, condition: u16) -> Result<Arm, NtStatus> {
        if condition > REG_INIT_MAX_VALID_CONDITION {
            return Err(STATUS_INVALID_PARAMETER);
        }
        let (flag, arm) = if condition >= REG_INIT_BOOT_ACCEPTED_BASE {
            (
                &self.accepted,
                Arm::Accept(condition - REG_INIT_BOOT_ACCEPTED_BASE),
            )
        } else {
            (&self.loaded, Arm::Load)
        };
        if flag.swap(true, Ordering::AcqRel) {
            return Err(STATUS_ACCESS_DENIED);
        }
        Ok(arm)
    }
}

impl Default for Initialization {
    fn default() -> Self {
        Self::new()
    }
}

/// The kernel's state of the rules.
static STATE: Initialization = Initialization::new();

/// NtInitializeRegistry(`condition`)'s work (see the module notes): nothing yet in either arm.
pub fn initialize_registry(condition: u16) -> Result<(), NtStatus> {
    match STATE.initialize(condition)? {
        // Nothing to load: the registry is in memory, seeded whole.
        Arm::Load => Ok(()),
        // Nothing to save: no control set is kept apart.
        Arm::Accept(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each arm runs once; a second call of the same kind is denied, the other kind's still runs.
    #[test]
    fn each_arm_runs_once_per_boot() {
        let state = Initialization::new();
        assert_eq!(state.initialize(REG_INIT_BOOT_SM), Ok(Arm::Load));
        assert_eq!(
            state.initialize(REG_INIT_BOOT_SM),
            Err(STATUS_ACCESS_DENIED)
        );
        assert_eq!(state.initialize(1), Err(STATUS_ACCESS_DENIED), "setup's");
        assert_eq!(state.initialize(3), Ok(Arm::Accept(1)));
        assert_eq!(
            state.initialize(REG_INIT_BOOT_ACCEPTED_BASE),
            Err(STATUS_ACCESS_DENIED)
        );
        let fresh = Initialization::new();
        assert_eq!(
            fresh.initialize(REG_INIT_MAX_VALID_CONDITION),
            Ok(Arm::Accept(999))
        );
        assert_eq!(fresh.initialize(1), Ok(Arm::Load));
    }

    /// A condition past the last is refused before either rule, and uses neither.
    #[test]
    fn a_condition_past_the_last_is_an_invalid_parameter() {
        let state = Initialization::new();
        for condition in [REG_INIT_MAX_VALID_CONDITION + 1, u16::MAX] {
            assert_eq!(state.initialize(condition), Err(STATUS_INVALID_PARAMETER));
        }
        assert_eq!(state.initialize(REG_INIT_BOOT_SM), Ok(Arm::Load));
    }
}
