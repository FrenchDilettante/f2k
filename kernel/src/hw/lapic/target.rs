//! The local APIC on target: CPUID, IA32_APIC_BASE and the two register backends (the xAPIC
//! page through its MMIO mapping, the x2APIC MSRs), and the apic-smoke boot's report.

use core::arch::asm;

#[cfg(feature = "test-hooks")]
use super::Lvt;
use super::{choose, page_address, LocalApic, Mode, Register, Registers, Unusable};
use crate::mem::dma;

/// CPUID leaf 1's ECX and EDX.
fn cpuid_features() -> (u32, u32) {
    let (ecx, edx): (u32, u32);
    // SAFETY: CPUID reads identification only (every processor the kernel runs on has it). EBX
    // is reserved by LLVM, so the instruction runs between a save and a restore of it.
    unsafe {
        asm!("push ebx", "cpuid", "pop ebx", inout("eax") 1u32 => _, out("ecx") ecx,
             out("edx") edx, options(preserves_flags));
    }
    (ecx, edx)
}

/// Read model-specific register `msr` of the running processor.
///
/// # Safety
///
/// Ring 0, and `msr` exists on this processor in its current mode (else a general-protection
/// fault).
unsafe fn rdmsr(msr: u32) -> u64 {
    let (low, high): (u32, u32);
    // SAFETY: the caller's contract: ring 0, an MSR the processor has. RDMSR reads the
    // register into EDX:EAX and touches no memory.
    unsafe {
        asm!("rdmsr", in("ecx") msr, out("eax") low, out("edx") high,
             options(nomem, nostack, preserves_flags));
    }
    u64::from(high) << 32 | u64::from(low)
}

/// Write model-specific register `msr` of the running processor.
///
/// # Safety
///
/// Ring 0, `msr` exists on this processor in its current mode, and `value` is one it takes
/// without changing anything the kernel's memory safety rests on (the x2APIC registers'
/// writes reach the interrupt controller only).
unsafe fn wrmsr(msr: u32, value: u64) {
    // SAFETY: the caller's contract. WRMSR writes EDX:EAX to the register and touches no
    // memory.
    unsafe {
        asm!("wrmsr", in("ecx") msr, in("eax") value as u32, in("edx") (value >> 32) as u32,
             options(nostack, preserves_flags));
    }
}

/// The running processor's IA32_APIC_BASE.
fn apic_base() -> u64 {
    // SAFETY: the kernel runs at ring 0, and IA32_APIC_BASE exists on every processor with an
    // on-chip APIC (P6 and later), the only ones `open` reads it on (CPUID says so first).
    unsafe { rdmsr(super::IA32_APIC_BASE) }
}

/// The local APIC's registers on target: the xAPIC page through its mapping, or the x2APIC
/// MSRs. Only [`open`] makes one, so a page's mapping always exists, and it is never unmapped.
#[derive(Clone, Copy, Debug)]
pub enum Hardware {
    /// The xAPIC page at this virtual address, mapped uncached for the kernel's lifetime.
    XApic {
        page: u32,
    },
    X2Apic,
}

impl Registers for Hardware {
    fn mode(&self) -> Mode {
        match self {
            Hardware::XApic { .. } => Mode::XApic,
            Hardware::X2Apic => Mode::X2Apic,
        }
    }

    fn read(&self, register: Register) -> u32 {
        match *self {
            Hardware::XApic { page } => {
                let at = (page + register.offset()) as usize as *const u32;
                // SAFETY: `page` maps the local APIC's 4 KiB page, uncached, for the kernel's
                // lifetime (`open` made it and nothing unmaps it), and every register offset
                // is a 16-byte-aligned word inside it. The read reaches the device, never
                // memory Rust owns; on every processor it reaches that processor's APIC.
                unsafe { core::ptr::read_volatile(at) }
            }
            Hardware::X2Apic => {
                // SAFETY: ring 0; a `Hardware::X2Apic` exists only once `open` found the
                // processor in x2APIC mode, where every register's MSR exists. (A processor
                // started later must be put in the boot processor's mode before its first
                // access; another mode's access faults, it touches no memory.)
                unsafe { rdmsr(register.msr()) as u32 }
            }
        }
    }

    fn write(&self, register: Register, value: u32) {
        match *self {
            Hardware::XApic { page } => {
                let at = (page + register.offset()) as usize as *mut u32;
                // SAFETY: as in `read`: the mapped APIC page, an aligned register in it; the
                // write reaches the device, never memory Rust owns.
                unsafe { core::ptr::write_volatile(at, value) }
            }
            Hardware::X2Apic => {
                // SAFETY: as in `read`; the registers written reach the interrupt controller
                // alone (the command register, which sends, is not among them yet).
                unsafe { wrmsr(register.msr(), u64::from(value)) }
            }
        }
    }
}

/// The running processor's local APIC in the mode the firmware left it: the xAPIC page
/// (`madt_address`, or IA32_APIC_BASE's when the table gives none) mapped uncached into the
/// MMIO region for good, or the x2APIC MSRs. Called once at boot on the boot processor; the
/// handle then serves every processor.
pub fn open(madt_address: u64) -> Result<LocalApic<Hardware>, Unusable> {
    let (ecx, edx) = cpuid_features();
    if edx & super::CPUID_EDX_APIC == 0 {
        return Err(Unusable::NoApic);
    }
    let base = apic_base();
    let registers = match choose(ecx, edx, base)? {
        Mode::X2Apic => Hardware::X2Apic,
        Mode::XApic => {
            let at = page_address(madt_address, base);
            let page = dma::map_io_space(at, 0x1000, false).ok_or(Unusable::Unmappable(at))?;
            Hardware::XApic { page }
        }
    };
    Ok(LocalApic::new(registers))
}

/// The local APIC on COM1 (the apic-smoke boot): its mode, ID, version, spurious register, LVT
/// and error status, read without changing anything but the error status's latch.
#[cfg(feature = "test-hooks")]
pub fn smoke(madt_address: u64) {
    match open(madt_address) {
        Err(why) => crate::klog!(Debug, "apic", "apic-smoke: local apic unusable: {why}"),
        Ok(apic) => {
            let version = apic.version();
            crate::klog!(
                Debug,
                "apic",
                "apic-smoke: local apic {:?}, id {}, version {:#x}, max lvt {}, integrated {}",
                apic.mode(),
                apic.id(),
                version.version,
                version.max_lvt,
                version.integrated()
            );
            let spurious = apic.spurious();
            crate::klog!(
                Debug,
                "apic",
                "apic-smoke: spurious vector {:#x}, enabled {}; lint0 {:?}; lint1 {:?}; error status {:#x}",
                spurious.vector,
                spurious.enabled,
                apic.lvt(Lvt::Lint0).delivery,
                apic.lvt(Lvt::Lint1).delivery,
                apic.error_status().0
            );
        }
    }
}
