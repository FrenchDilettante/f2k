//! The vectors each HAL personality keeps for itself: the system vectors no device line is handed.
//!
//! **The standard PC** (hal.dll, the 8259 pair): line `n` arrives on 0x30 + `n` and the interval
//! clock is line 0's vector, 0x30 ([`super::clock::CLOCK_VECTOR`]). It keeps no other vector; the
//! 8259's own spurious interrupts arrive on lines 7 and 15 and its controller settles them.
//!
//! **The MP HAL** (halmps.dll, halmacpi.dll: the local APIC and the I/O APIC) keeps the vectors in
//! [`apic`], at Windows' numbers. The APIC ranks a vector by its priority class, `vector >> 4`, and
//! the HAL ranks the classes by IRQL ([`apic::class_irql`]): a system vector sits in the class of
//! its level, so the task-priority register that holds a level off holds its vector off too. The
//! ACPI PC personality (`hal::acpi_pc`) delivers the clock (the 8254 through the I/O APIC), the
//! local APIC's error entry and its spurious vector, and keeps the 8259's spurious line; the IPI,
//! the broadcast call, the reboot request and the profile interrupt are phase 4's (multicore.md)
//! and later slices': nothing delivers them yet, and their stubs reach the core's
//! unconnected-vector path like any other.

use crate::interrupt::irql::{self, Irql};

/// The MP HAL's system vectors and its priority classes.
///
/// The numbers are the layout Windows' APIC HALs (halmps, halmacpi) give the IDT, as a kernel
/// debugger's `!idt` lists it on an MP machine (`hal!HalpApicSpuriousService` at 0x1F,
/// `hal!HalpClockInterrupt` at 0xD1 and so on); Windows 2000's and XP's HALs share it. Each
/// constant says how sure it is: **settled** for what NT's MP HAL has used since NT 4 and every
/// listing agrees on; **predicted** for what slice A5's capture on the MP VM should confirm.
// The IPI-side vectors have no reader until multicore phase 4 sends them.
#[cfg_attr(not(test), allow(dead_code))]
pub mod apic {
    use super::{irql, Irql};

    /// The local APIC's spurious-interrupt vector (`HalpApicSpuriousService`, a bare `iretd`, no
    /// end-of-interrupt). Below the band: the IDT gives it a stub of its own. Its low four bits
    /// are set, as the P6 family's APIC requires (bits 0-3 of the spurious register read as
    /// ones). Settled.
    pub const SPURIOUS: u8 = 0x1F;

    /// The 8259's spurious line 7 while the APIC personality runs with the pair masked
    /// (`PicSpuriousService37`): the pair stays programmed at the standard PC's base, so a
    /// spurious request from it still arrives here. Predicted (XP's listing); the ACPI PC keeps
    /// the pair's base, so a spurious IRQ 7 lands here.
    pub const PIC_SPURIOUS: u8 = 0x37;

    /// The APC software interrupt's vector (`HalpApcInterrupt`), class 3, APC_LEVEL. F2K delivers
    /// the software levels from its ledger and never requests it; kept free so no device lands
    /// on it. Settled.
    pub const APC: u8 = 0x3D;

    /// The DISPATCH software interrupt's vector (`HalpDispatchInterrupt`), class 4,
    /// DISPATCH_LEVEL. As [`APC`]: kept free. Settled.
    pub const DISPATCH: u8 = 0x41;

    /// The reboot request another processor sends (`HalpApicRebootService`). Predicted.
    pub const REBOOT: u8 = 0x50;

    /// The generic broadcast-call IPI (`HalpBroadcastCallService`), class 12, PROFILE_LEVEL.
    /// Predicted.
    pub const BROADCAST_CALL: u8 = 0xC1;

    /// The interval clock (`HalpClockInterrupt`): the local APIC timer on the boot processor
    /// (halmacpi) or the 8254 through the I/O APIC (halmps), class 13, CLOCK2_LEVEL. Settled.
    pub const CLOCK: u8 = 0xD1;

    /// The inter-processor interrupt (`HalpIpiHandler`, KiIpiServiceRoutine's entry): phase 4's
    /// dispatch requests, TLB shootdowns and freezes, class 14, IPI_LEVEL. Settled.
    pub const IPI: u8 = 0xE1;

    /// The local APIC's error interrupt (`HalpLocalApicErrorService`), the LVT error entry's
    /// vector, class 14. Predicted.
    pub const ERROR: u8 = 0xE3;

    /// The profile interrupt (`HalpProfileInterrupt`), class 15. Settled.
    pub const PROFILE: u8 = 0xFD;

    /// The performance-counter interrupt (`HalpPerfInterrupt`), the LVT performance entry's
    /// vector, class 15. Predicted.
    pub const PERF: u8 = 0xFE;

    /// Every system vector, low to high.
    pub const SYSTEM_VECTORS: [u8; 11] = [
        SPURIOUS,
        PIC_SPURIOUS,
        APC,
        DISPATCH,
        REBOOT,
        BROADCAST_CALL,
        CLOCK,
        IPI,
        ERROR,
        PROFILE,
        PERF,
    ];

    /// Whether the MP HAL keeps `vector` for itself: never a device line's.
    pub const fn is_reserved(vector: u8) -> bool {
        let mut index = 0;
        while index < SYSTEM_VECTORS.len() {
            if SYSTEM_VECTORS[index] == vector {
                return true;
            }
            index += 1;
        }
        false
    }

    /// The APIC's priority class of a vector: its high four bits.
    pub const fn class(vector: u8) -> u8 {
        vector >> 4
    }

    /// The IRQL each priority class runs at (the HAL's HalpVectorToIRQL): classes 0-2 hold no
    /// interrupt (the exceptions and the gates, none of them maskable by priority), class 3 the
    /// APC level, 4 the dispatch level, 5 to 11 the device IRQLs 4 to 10, then the profile, clock,
    /// IPI and high levels. The fixed rows are settled; the device rows (5-11 to 4-10) are
    /// predicted, A5's to match against the MP VM's halvec and irql captures.
    pub const CLASS_IRQL: [Option<Irql>; 16] = [
        None,
        None,
        None,
        Some(irql::APC),
        Some(irql::DISPATCH),
        Some(Irql(4)),
        Some(Irql(5)),
        Some(Irql(6)),
        Some(Irql(7)),
        Some(Irql(8)),
        Some(Irql(9)),
        Some(Irql(10)),
        Some(irql::PROFILE),
        Some(irql::CLOCK),
        Some(irql::IPI),
        Some(irql::HIGH),
    ];

    /// The IRQL a vector's priority class runs at; none below class 3.
    pub const fn class_irql(vector: u8) -> Option<Irql> {
        CLASS_IRQL[class(vector) as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::apic::*;
    use super::*;
    use crate::interrupt::{FIRST_VECTOR, LAST_VECTOR};

    /// Each system vector sits in the class of the level it serves, so the TPR that holds that
    /// level off holds the vector off too.
    #[test]
    fn system_vectors_sit_in_their_levels_classes() {
        assert_eq!(class_irql(APC), Some(irql::APC));
        assert_eq!(class_irql(DISPATCH), Some(irql::DISPATCH));
        assert_eq!(class_irql(BROADCAST_CALL), Some(irql::PROFILE));
        assert_eq!(class_irql(CLOCK), Some(irql::CLOCK));
        assert_eq!(class_irql(IPI), Some(irql::IPI));
        assert_eq!(class_irql(ERROR), Some(irql::IPI));
        assert_eq!(class_irql(PROFILE), Some(irql::HIGH));
        assert_eq!(class_irql(PERF), Some(irql::HIGH));
        // The spurious vector has no class the TPR can hold off: it is delivered regardless.
        assert_eq!(class_irql(SPURIOUS), None);
    }

    /// The classes rise with the levels: a higher class never runs at a lower IRQL.
    #[test]
    fn the_classes_rise_with_the_levels() {
        let levels: Vec<Irql> = CLASS_IRQL.iter().flatten().copied().collect();
        assert!(levels.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(CLASS_IRQL[15], Some(irql::HIGH));
    }

    /// Every system vector but the spurious one lies in the band, so the IDT has its stub; the
    /// spurious vector lies below it with a stub of its own, and keeps its low four bits set.
    #[test]
    fn the_system_vectors_have_stubs() {
        for vector in SYSTEM_VECTORS {
            if vector == SPURIOUS {
                assert!(vector < FIRST_VECTOR);
            } else {
                assert!((FIRST_VECTOR..=LAST_VECTOR).contains(&vector));
            }
        }
        assert_eq!(SPURIOUS & 0x0F, 0x0F);
        assert!(SYSTEM_VECTORS.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(SYSTEM_VECTORS.iter().all(|vector| is_reserved(*vector)));
        assert!(!is_reserved(0x93));
    }

    /// None of the MP HAL's system vectors collides with the system services' gates or the
    /// exceptions the processor raises.
    #[test]
    fn the_system_vectors_leave_the_gates_alone() {
        for gate in 0x2A..=0x2E {
            assert!(!is_reserved(gate));
        }
        for vector in SYSTEM_VECTORS {
            assert!(vector >= 0x1F, "an exception the processor raises");
        }
    }
}
