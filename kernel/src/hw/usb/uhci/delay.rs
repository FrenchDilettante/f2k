//! The UHCI driver's one time hook: [`Delay`], the wait the driver's timed sequences go through.
//!
//! Every wait the driver makes in real time — the root-port reset's 50 ms hold and its recovery
//! times ([`super::port`]), and later the controller's reset timing and transfer timeouts — is a
//! call to [`Delay::delay_us`] on the driver's register access (`IO: Io + Delay`), never a loop
//! that counts iterations. The register access carries the clock so that the two always agree:
//!
//! - on target, [`crate::hal::Ports`] waits for real: a busy-wait on the performance counter
//!   ([`crate::time::performance_counter`], the 8254's 1,193,182 Hz count, read between ticks as
//!   KeQueryPerformanceCounter reads it), so the wait is measured, not calibrated;
//! - in the host tests, the simulated controller ([`super::sim::Sim`]) advances its simulated time
//!   by the amount asked, so a test asserts on the time a sequence held a bit, and nothing sleeps.
//!
//! The target's wait needs the clock interrupt running (interrupts enabled, below the clock's
//! level): the counter combines the ticks taken with the timer's count, and with the clock held
//! off it stops after one interval. It does not yield the processor, so a caller should not hold
//! a spin lock or sit at a raised level across a long wait; the boot's probe makes its waits on
//! the boot thread, at its own level, holding no lock.

/// A wait of at least a given time, on the driver's register access.
pub trait Delay {
    /// Return no sooner than `microseconds` from now. The wait may be longer (the target's
    /// counter resolves about 0.84 µs, and an interrupt taken meanwhile adds its own time);
    /// never shorter.
    fn delay_us(&mut self, microseconds: u32);
}

/// Any mutable reference to a register access with a clock has the clock too.
impl<T: Delay + ?Sized> Delay for &mut T {
    fn delay_us(&mut self, microseconds: u32) {
        (**self).delay_us(microseconds)
    }
}

/// The performance counter's counts (1,193,182 Hz) that cover at least `microseconds`: rounded
/// up, so a wait is never short.
pub const fn counts_for(microseconds: u32) -> u64 {
    (microseconds as u64 * crate::time::PERFORMANCE_FREQUENCY).div_ceil(1_000_000)
}

/// On target: busy-wait on the performance counter until `microseconds` have passed.
#[cfg(target_arch = "x86")]
impl Delay for crate::hal::Ports {
    fn delay_us(&mut self, microseconds: u32) {
        debug_assert!(
            crate::pcr::pcr().interrupts_enabled(),
            "the UHCI delay reads the clock: interrupts must be enabled"
        );
        let counts = counts_for(microseconds);
        let start = crate::time::performance_counter();
        while crate::time::performance_counter().wrapping_sub(start) < counts {
            core::hint::spin_loop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The counts round up: a microsecond is two counts (1.19), 50 ms is 59,660 (59,659.1), a
    /// second is the frequency exactly, and no wait is zero counts unless asked for none.
    #[test]
    fn the_counts_cover_the_wait() {
        assert_eq!(counts_for(0), 0);
        assert_eq!(counts_for(1), 2);
        assert_eq!(counts_for(10), 12);
        assert_eq!(counts_for(50_000), 59_660);
        assert_eq!(counts_for(1_000_000), crate::time::PERFORMANCE_FREQUENCY);
        assert!(counts_for(u32::MAX) > 0, "no overflow at the top");
    }
}
