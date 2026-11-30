//! The ACPI PC personality (halmacpi.dll): the local APIC and the I/O APICs the MADT names, the
//! 8259 pair remapped and masked, the 8254 still the clock (through the I/O APIC).
//!
//! What the personality is, in halmacpi's terms:
//!
//! - **Lines.** Each ISA line arrives on the I/O APIC pin of its GSI after the MADT's overrides
//!   (QEMU's IRQ 0 on GSI 2), at the override's polarity and trigger, delivered in physical mode to
//!   the boot processor's APIC ID. A line is handed a vector the first time it is asked for
//!   (HalGetInterruptVector's allocation, [`LineVectors`]), its pin programmed masked; the
//!   interrupt connect unmasks it (HalEnableSystemInterrupt).
//! - **Vectors and IRQLs.** A device vector lies in the APIC's device priority classes, 5 to 11;
//!   the allocation takes the highest class with a free vector first, cycling through the classes
//!   before it takes a second vector in any one ([`next_vector`]), skipping the system vectors
//!   ([`apic::is_reserved`]). The vector's IRQL is its class's ([`apic::class_irql`]), so a line's
//!   level and its vector's priority are one fact.
//! - **IRQL is the task priority.** Raising or lowering the processor's IRQL writes the local
//!   APIC's task-priority register ([`task_priority`]), as the MP HAL's KfRaiseIrql and KfLowerIrql
//!   do: the APIC itself then holds off every vector at or below the level's class. F2K's software
//!   levels (APC, DISPATCH) are its ledger's, never requested as interrupts, so they write no TPR:
//!   the register changes only when a transition crosses a device or hardware level.
//! - **The 8259 pair** stays remapped at the standard PC's 0x30 with every line masked, and LINT0
//!   (its virtual wire) is masked too, so nothing reaches the processor through it. A spurious IRQ
//!   7 would still arrive on 0x37 ([`apic::PIC_SPURIOUS`]), which is dropped as spurious.
//! - **The local APIC** is software-enabled with its spurious vector at 0x1F, the error entry on
//!   0xE3 (an object connected there reads and counts the error status), the performance entry on
//!   0xFE masked, the timer and thermal entries masked, LINT1 left as the firmware wired it (NMI).
//! - **The clock** is the 8254 through the I/O APIC (IRQ 0's GSI) on the MP HAL's clock vector,
//!   0xD1 at CLOCK2_LEVEL, as halmps's clock; the APIC timer is slice T1's.
//!
//! Per processor: the local APIC's TPR, EOI and LVT entries are the running processor's. Only the
//! boot processor is set up here; each processor phase 4 starts programs its own (HalInitialize
//! Processor's part), and the I/O APIC entries name the boot processor until then.

use core::sync::atomic::{AtomicU8, Ordering};

use crate::interrupt::irql::{self, Irql};
use crate::interrupt::reserved::apic;
use crate::level::LevelIrqls;
use crate::sync::spin::SpinLock;

#[cfg(target_arch = "x86")]
mod target;
#[cfg(target_arch = "x86")]
pub use target::{line_vector, open, query, set_priority, AcpiPc, OWN_OBJECTS};

/// The ISA lines the personality routes: 0 to 15.
pub const ISA_LINES: usize = 16;

/// The interval timer's line, which the HAL connects itself at the clock vector.
pub const CLOCK_LINE: u8 = 0;

/// The lines the kernel's own drivers connect, in the order their levels rank (lowest first): the
/// IDE disk's (14), the mouse's (12), then the keyboard's (1). Their vectors are allocated at boot
/// in the reverse order, so the keyboard takes the highest class: the level types rise Ide < Mouse
/// < Keyboard, and every compile-time raise relies on it.
pub const DEVICE_LINES: [u8; 3] = [14, 12, 1];

/// The first and last device priority classes: IRQLs 4 to 10 ([`apic::CLASS_IRQL`]).
const FIRST_DEVICE_CLASS: u8 = 5;
const LAST_DEVICE_CLASS: u8 = 11;

/// The task-priority register's value at `level`: the highest priority class whose IRQL is at or
/// below the level, in the register's class bits (7-4), so the APIC holds off every vector that
/// level masks. The software levels write none (0): F2K delivers them from its ledger, and no
/// vector is ever requested at them.
pub const fn task_priority(level: Irql) -> u8 {
    if level.0 <= irql::DISPATCH.0 {
        return 0;
    }
    let mut class = apic::CLASS_IRQL.len();
    while class > 0 {
        class -= 1;
        if let Some(class_level) = apic::CLASS_IRQL[class] {
            if class_level.0 <= level.0 {
                return (class as u8) << 4;
            }
        }
    }
    0
}

/// The next device vector to hand a line, `taken` saying which are in use: the highest device
/// class first, each class's next free vector from offset 1, a second vector in a class only once
/// every class has one at that offset. None when the classes are full.
pub fn next_vector(taken: impl Fn(u8) -> bool) -> Option<u8> {
    (1..16u8).find_map(|offset| {
        (FIRST_DEVICE_CLASS..=LAST_DEVICE_CLASS)
            .rev()
            .map(|class| class << 4 | offset)
            .find(|&vector| !apic::is_reserved(vector) && !taken(vector))
    })
}

/// The personality's level table: each device level the class IRQL of the vector its line was
/// handed.
pub fn level_irqls(ide_vector: u8, mouse_vector: u8, keyboard_vector: u8) -> LevelIrqls {
    let irql = |vector| apic::class_irql(vector).expect("a device vector has a class IRQL");
    LevelIrqls::with_devices(irql(ide_vector), irql(mouse_vector), irql(keyboard_vector))
}

/// No vector handed out yet.
const UNASSIGNED: u8 = 0;

/// The ISA lines' vectors: each handed out once, kept for the boot's lifetime.
///
/// Read without the lock (a line's vector, once published, never changes); handed out under it, so
/// two processors asking for lines at once never take the same vector. The lock is taken with
/// interrupts masked: the boot asks before interrupts are enabled, and a raise to the dispatch
/// level would enable them.
pub struct LineVectors {
    vectors: [AtomicU8; ISA_LINES],
    lock: SpinLock,
}

impl LineVectors {
    pub const fn new() -> Self {
        Self {
            vectors: [const { AtomicU8::new(UNASSIGNED) }; ISA_LINES],
            lock: SpinLock::new(),
        }
    }

    /// The vector `line` was handed; none before it was, or for a line past the ISA lines.
    pub fn vector(&self, line: u8) -> Option<u8> {
        let slot = self.vectors.get(usize::from(line))?;
        // Acquire: the line's pin was programmed before its vector was published.
        Some(slot.load(Ordering::Acquire)).filter(|&vector| vector != UNASSIGNED)
    }

    /// The line handed `vector`, if any.
    pub fn line(&self, vector: u8) -> Option<u8> {
        if vector == UNASSIGNED {
            return None;
        }
        (0..ISA_LINES as u8).find(|&line| self.vector(line) == Some(vector))
    }

    /// `line`'s vector, handing it one first if it has none: `choose` picks it (given which
    /// vectors are taken), `program` sets the line's pin up for it (masked) before it is
    /// published. None when the line is past the ISA lines or `choose` finds none.
    pub fn assign(
        &self,
        line: u8,
        choose: impl FnOnce(&dyn Fn(u8) -> bool) -> Option<u8>,
        program: impl FnOnce(u8),
    ) -> Option<u8> {
        let slot = self.vectors.get(usize::from(line))?;
        if let Some(vector) = self.vector(line) {
            return Some(vector);
        }
        let _lock = self.lock.acquire_masked();
        // Again under the lock: another processor may have handed it one meanwhile.
        let current = slot.load(Ordering::Relaxed);
        if current != UNASSIGNED {
            return Some(current);
        }
        let taken = |vector: u8| {
            self.vectors
                .iter()
                .any(|slot| slot.load(Ordering::Relaxed) == vector)
        };
        let vector = choose(&taken)?;
        program(vector);
        slot.store(vector, Ordering::Release);
        Some(vector)
    }

    /// `line`'s vector, allocated by [`next_vector`] if it has none.
    pub fn allocate(&self, line: u8, program: impl FnOnce(u8)) -> Option<u8> {
        self.assign(line, |taken| next_vector(taken), program)
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;

    /// The TPR at each level: nothing at the software levels; at a device level its class; the
    /// IRQLs between the device classes and the profile level hold off the top device class;
    /// then the profile, clock, IPI and high classes.
    #[test]
    fn each_level_holds_off_its_class_and_below() {
        assert_eq!(task_priority(irql::PASSIVE), 0);
        assert_eq!(task_priority(irql::APC), 0);
        assert_eq!(task_priority(irql::DISPATCH), 0);
        assert_eq!(task_priority(Irql(3)), 0x40);
        for (level, class) in (4..=10).zip(5..=11) {
            assert_eq!(task_priority(Irql(level)), class << 4, "IRQL {level}");
        }
        for level in 11..=26 {
            assert_eq!(task_priority(Irql(level)), 0xB0, "IRQL {level}");
        }
        assert_eq!(task_priority(irql::PROFILE), 0xC0);
        assert_eq!(task_priority(irql::CLOCK), 0xD0);
        assert_eq!(task_priority(irql::IPI), 0xE0);
        assert_eq!(task_priority(irql::POWER), 0xE0);
        assert_eq!(task_priority(irql::HIGH), 0xF0);
        // A vector is held exactly when its class is at or below the TPR's: each class's own IRQL
        // holds its vectors off, the level below lets them in.
        for class in FIRST_DEVICE_CLASS..=15 {
            let level = apic::CLASS_IRQL[usize::from(class)].unwrap();
            assert!(class <= task_priority(level) >> 4);
            assert!(class > task_priority(Irql(level.0 - 1)) >> 4);
        }
    }

    /// The allocation's order: one vector a class from the top class down at offset 1, then
    /// offset 2, and so on; the reserved vectors are skipped, and a full table hands out none.
    #[test]
    fn vectors_are_handed_out_top_class_first() {
        let mut taken: Vec<u8> = Vec::new();
        while let Some(vector) = next_vector(|v| taken.contains(&v)) {
            taken.push(vector);
        }
        assert_eq!(
            taken[..9],
            [0xB1, 0xA1, 0x91, 0x81, 0x71, 0x61, 0x51, 0xB2, 0xA2]
        );
        assert_eq!(taken.len(), 7 * 15, "every device class's offsets 1-15");
        assert!(taken.iter().all(|&v| !apic::is_reserved(v)));
        assert!(taken
            .iter()
            .all(|&v| (FIRST_DEVICE_CLASS..=LAST_DEVICE_CLASS).contains(&(v >> 4))));
    }

    /// A line is handed one vector, programmed once before it is published; another line gets
    /// another; a line past the ISA lines gets none.
    #[test]
    fn a_line_keeps_the_vector_it_was_handed() {
        let lines = LineVectors::new();
        let mut programmed = Vec::new();
        assert_eq!(lines.vector(1), None);
        let keyboard = lines.allocate(1, |v| programmed.push((1, v)));
        assert_eq!(keyboard, Some(0xB1));
        assert_eq!(lines.allocate(1, |_| panic!("programmed twice")), keyboard);
        let disk = lines.allocate(14, |v| programmed.push((14, v)));
        assert_eq!(disk, Some(0xA1));
        assert_eq!(programmed, [(1, 0xB1), (14, 0xA1)]);
        assert_eq!(lines.line(0xA1), Some(14));
        assert_eq!(lines.line(0x93), None);
        assert_eq!(lines.allocate(16, |_| ()), None);
        // A fixed vector (the clock's) is taken like any other.
        let clock = lines.assign(CLOCK_LINE, |_| Some(apic::CLOCK), |_| ());
        assert_eq!(clock, Some(apic::CLOCK));
        assert_eq!(lines.line(apic::CLOCK), Some(CLOCK_LINE));
    }

    /// The boot's order gives the kernel's device levels a table the level types run on: the
    /// keyboard's vector allocated first ranks above the mouse's, the mouse's above the disk's.
    #[test]
    fn the_boot_allocation_keeps_the_level_order() {
        let lines = LineVectors::new();
        lines.assign(CLOCK_LINE, |_| Some(apic::CLOCK), |_| ());
        for line in DEVICE_LINES.iter().rev() {
            lines.allocate(*line, |_| ());
        }
        assert_eq!(lines.vector(1), Some(0xB1));
        assert_eq!(lines.vector(12), Some(0xA1));
        assert_eq!(lines.vector(14), Some(0x91));
        let table = level_irqls(
            lines.vector(14).unwrap(),
            lines.vector(12).unwrap(),
            lines.vector(1).unwrap(),
        );
        assert_eq!(table.check(), Ok(()));
        assert_eq!(table.of(crate::level::LevelId::Keyboard), Irql(10));
        assert_eq!(table.of(crate::level::LevelId::Mouse), Irql(9));
        assert_eq!(table.of(crate::level::LevelId::Ide), Irql(8));
    }
}
