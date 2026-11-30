//! A thread's user-mode stack and its first context, one rule for kernel32's CreateThread and
//! CreateProcess (BaseCreateStack) and ntdll's RtlCreateUserThread (RtlpCreateStack,
//! RtlInitializeContext), as Windows 2000 sizes, lays out and starts them:
//!
//! - the sizes ([`stack_sizes`]): the commit rounded up to pages (one at least), a commit that
//!   reaches the reservation taking a reservation of whole MiBs, the reservation rounded up to the
//!   allocation granularity;
//! - the layout ([`Layout`]): the reservation's top `commit` bytes committed, and the page below
//!   them guarded when the reservation has room for it, the stack's limit above the guard page;
//!   INITIAL_TEB ([`InitialTeb`]) describes the result to NtCreateThread;
//! - the context RtlInitializeContext gives a native thread ([`native_context`]): EIP the start
//!   address, the parameter on the stack under a return address of zero (ESP the stack's base less
//!   two dwords), EAX 0 (so the kernel records no Win32 start address), EBX 1, ECX 2, EDX 3, ESI 4,
//!   EDI 5, EBP 0, the user segments, EFLAGS with interrupts enabled; CONTEXT_FULL. The kernel's
//!   own start of a native image (`user::native_thread_start`) builds the same.

use crate::pod::Pod;
use crate::seh::{Context, CONTEXT_FULL};

/// The page, the allocation granularity, and a MiB.
pub const PAGE: u32 = 0x1000;
pub const GRANULARITY: u32 = 0x1_0000;
pub const MIB: u32 = 0x10_0000;

/// The user selectors a thread starts with (Windows 2000's KGDT_R3_CODE, KGDT_R3_DATA and
/// KGDT_R3_TEB, RPL 3; the kernel installs its own whatever a CONTEXT says) and its EFLAGS (the
/// interrupt flag).
pub const USER_CODE: u32 = 0x1B;
pub const USER_DATA: u32 = 0x23;
pub const USER_TEB: u32 = 0x3B;
pub const START_EFLAGS: u32 = 0x200;

/// `size` rounded up to a multiple of `unit` (a power of two), the highest multiple when that
/// overflows (a reservation no address space holds: the allocation refuses it).
fn round_up(size: u32, unit: u32) -> u32 {
    size.checked_next_multiple_of(unit).unwrap_or(!(unit - 1))
}

/// A stack's sizes, (reservation, commit), for a stack of `reserve` bytes reserved and `commit`
/// committed (an image's SizeOfStackReserve and SizeOfStackCommit, or a caller's), as Windows 2000
/// rounds them: a commit that reaches the reservation takes a reservation of whole MiBs; the commit
/// rounds up to pages (one at least), the reservation to the allocation granularity.
pub fn stack_sizes(reserve: u32, commit: u32) -> (u32, u32) {
    let commit = round_up(commit.max(PAGE), PAGE);
    let reserve = if commit >= reserve {
        round_up(commit, MIB)
    } else {
        reserve
    };
    (round_up(reserve, GRANULARITY), commit)
}

/// INITIAL_TEB: the stack NtCreateThread gives the thread — no old (fiber) stack; its base (one
/// past its top), its limit (the lowest committed byte, above the guard page) and its reservation's
/// base.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct InitialTeb {
    pub old_stack_base: usize,
    pub old_stack_limit: usize,
    pub stack_base: usize,
    pub stack_limit: usize,
    pub allocation_base: usize,
}

/// Where a stack reserved at `base`, `size` bytes, commits its top: the committed range (its start
/// and length, the guard page included) and whether its first page is the guard page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub base: usize,
    pub size: usize,
    pub committed: usize,
    pub length: usize,
    pub guard: bool,
}

impl Layout {
    /// The layout of a reservation at `base`, `size` bytes, its top `commit` bytes committed.
    pub fn new(base: usize, size: usize, commit: u32) -> Self {
        let top = base + size;
        let guard = size > commit as usize;
        let committed = top - commit as usize - if guard { PAGE as usize } else { 0 };
        Self {
            base,
            size,
            committed,
            length: top - committed,
            guard,
        }
    }

    /// The INITIAL_TEB the layout makes: its base the reservation's top, its limit above the guard
    /// page.
    pub fn initial_teb(&self) -> InitialTeb {
        InitialTeb {
            old_stack_base: 0,
            old_stack_limit: 0,
            stack_base: self.base + self.size,
            stack_limit: self.committed + if self.guard { PAGE as usize } else { 0 },
            allocation_base: self.base,
        }
    }
}

/// RtlInitializeContext's x86 context for a thread starting at `start`, its stack's base
/// `stack_base` (see the module notes): the context, and the two dwords the caller writes at its
/// ESP first (the zero return address, then the parameter).
pub fn native_context(start: u32, parameter: u32, stack_base: u32) -> (Context, [u32; 2]) {
    let mut context = Context::zeroed();
    context.context_flags = CONTEXT_FULL;
    context.seg_fs = USER_TEB;
    [context.seg_es, context.seg_ds, context.seg_ss] = [USER_DATA; 3];
    context.seg_cs = USER_CODE;
    context.eflags = START_EFLAGS;
    [
        context.eax,
        context.ebx,
        context.ecx,
        context.edx,
        context.esi,
        context.edi,
    ] = [0, 1, 2, 3, 4, 5];
    context.eip = start;
    context.esp = stack_base - 8;
    (context, [0, parameter])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sizes, as Windows 2000 reads them: the image's reservation kept while the commit stays
    /// below it (the threads fixture's stacksize block: 64 KiB committed under the 1 MiB default,
    /// and stackkid.exe's /STACK:0x400000 reservation for its threads of stack size 0 and 0x10000;
    /// the memory fixture's stack block: a 256 KiB commit under 1 MiB, a 4 MiB one reserving
    /// 4 MiB); a commit reaching it reserves whole MiBs; the commit rounds to pages.
    #[test]
    fn stack_sizes_follow_windows_2000s_rule() {
        assert_eq!(stack_sizes(0x10_0000, 0x1000), (0x10_0000, 0x1000));
        assert_eq!(stack_sizes(0x10_0000, 0x1_0000), (0x10_0000, 0x1_0000));
        assert_eq!(stack_sizes(0x40_0000, 0x1000), (0x40_0000, 0x1000));
        assert_eq!(stack_sizes(0x40_0000, 0x1_0000), (0x40_0000, 0x1_0000));
        assert_eq!(stack_sizes(0x10_0000, 256 * 1024), (0x10_0000, 256 * 1024));
        assert_eq!(stack_sizes(0x10_0000, 4 << 20), (4 << 20, 4 << 20));
        assert_eq!(stack_sizes(0x10_0000, 0x10_0001), (0x20_0000, 0x10_1000));
        assert_eq!(stack_sizes(0x10_0000, 0x10_0000), (0x10_0000, 0x10_0000));
        assert_eq!(stack_sizes(0x10_0000, 0x123), (0x10_0000, 0x1000));
        assert_eq!(stack_sizes(0x12_3456, 0x1000), (0x13_0000, 0x1000));
        // An image asking nothing: a MiB reserved, a page committed.
        assert_eq!(stack_sizes(0, 0), (0x10_0000, 0x1000));
        // A commit no address space holds keeps a reservation the allocation refuses.
        assert_eq!(stack_sizes(0x10_0000, u32::MAX), (0xFFF0_0000, 0xFFFF_F000));
    }

    /// A reservation larger than the commit guards the page under it; one the commit fills has no
    /// guard page, its limit its base.
    #[test]
    fn the_top_is_committed_over_a_guard_page() {
        let layout = Layout::new(0x0003_0000, 0x10_0000, 0x2000);
        assert_eq!(
            layout,
            Layout {
                base: 0x0003_0000,
                size: 0x10_0000,
                committed: 0x0012_D000,
                length: 0x3000,
                guard: true,
            }
        );
        assert_eq!(
            layout.initial_teb(),
            InitialTeb {
                old_stack_base: 0,
                old_stack_limit: 0,
                stack_base: 0x0013_0000,
                stack_limit: 0x0012_E000,
                allocation_base: 0x0003_0000,
            }
        );
        let full = Layout::new(0x0003_0000, 0x10_0000, 0x10_0000);
        assert!(!full.guard);
        assert_eq!((full.committed, full.length), (0x0003_0000, 0x10_0000));
        assert_eq!(full.initial_teb().stack_limit, 0x0003_0000);
    }

    /// RtlInitializeContext's registers: the start address, the parameter under a zero return
    /// address, EAX 0 and the integer registers' markers, the user segments.
    #[test]
    fn a_native_context_carries_its_parameter_on_the_stack() {
        let (context, words) = native_context(0x0040_1000, 0x7FFD_F000, 0x0013_0000);
        assert_eq!(context.context_flags, CONTEXT_FULL);
        assert_eq!((context.eip, context.esp), (0x0040_1000, 0x0012_FFF8));
        assert_eq!(words, [0, 0x7FFD_F000]);
        assert_eq!(
            [
                context.eax,
                context.ebx,
                context.ecx,
                context.edx,
                context.esi,
                context.edi,
                context.ebp
            ],
            [0, 1, 2, 3, 4, 5, 0]
        );
        assert_eq!(
            [
                context.seg_cs,
                context.seg_ds,
                context.seg_es,
                context.seg_ss
            ],
            [0x1B, 0x23, 0x23, 0x23]
        );
        assert_eq!(
            (context.seg_fs, context.seg_gs, context.eflags),
            (0x3B, 0, 0x200)
        );
    }
}
