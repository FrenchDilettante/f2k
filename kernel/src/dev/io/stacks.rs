//! Which thread runs on each of the drivers' stacks.

/// How many stacks the drivers' code runs on: as many threads at once in the I/O manager's
/// requests, a load or an unload among them.
pub const DRIVER_STACKS: usize = 4;

/// What a thread's claim on the drivers' stacks got.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Claim {
    /// Already on this stack: a driver's call back into the I/O manager goes on where it is.
    Running(usize),
    /// This free stack is the thread's now.
    Took(usize),
    /// Every stack is another thread's: wait for one to be given up.
    Busy,
}

/// Which thread runs on each of the drivers' stacks (its record's index plus one, 0 for free). A
/// thread holds one at most, from its first entry into the I/O manager to its return; its nested
/// calls run on it.
pub struct Stacks {
    owners: [u32; DRIVER_STACKS],
}

impl Stacks {
    pub const fn new() -> Self {
        Stacks {
            owners: [0; DRIVER_STACKS],
        }
    }

    /// `thread`'s claim (see [`Claim`]).
    pub fn claim(&mut self, thread: u32) -> Claim {
        if let Some(index) = self.owners.iter().position(|&owner| owner == thread) {
            return Claim::Running(index);
        }
        match self.owners.iter().position(|&owner| owner == 0) {
            Some(index) => {
                self.owners[index] = thread;
                Claim::Took(index)
            }
            None => Claim::Busy,
        }
    }

    /// Whether `thread` runs on one of the stacks.
    pub fn runs(&self, thread: u32) -> bool {
        self.owners.contains(&thread)
    }

    /// The stack at `index` given up by the thread that took it.
    pub fn give_up(&mut self, index: usize) {
        self.owners[index] = 0;
    }
}

impl Default for Stacks {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A thread runs on one of the drivers' stacks from its first entry to its return: a call
    /// back into the I/O manager runs where it is (no second claim, no wait on itself), while
    /// other threads take the other stacks; with every stack taken a thread waits, until one is
    /// given up.
    #[test]
    fn each_thread_runs_on_a_stack_of_its_own() {
        let mut stacks = Stacks::new();
        assert_eq!(stacks.claim(1), Claim::Took(0));
        assert_eq!(stacks.claim(1), Claim::Running(0));
        assert!(stacks.runs(1) && !stacks.runs(2));
        assert_eq!(stacks.claim(2), Claim::Took(1));
        for thread in 3..=DRIVER_STACKS as u32 {
            assert!(matches!(stacks.claim(thread), Claim::Took(_)));
        }
        assert_eq!(stacks.claim(99), Claim::Busy);
        stacks.give_up(1);
        assert_eq!(stacks.claim(99), Claim::Took(1));
        assert_eq!(stacks.claim(1), Claim::Running(0));
    }
}
