//! The context switch: the swap assembly and a new thread's first instructions.
//!
//! [`switch_to`] is the one way the processor changes threads (Windows 2000's KiSwapContext): at
//! the dispatch level, holding the dispatcher, it installs the incoming thread in the processor's
//! current slot and swaps. No borrow of the dispatcher or of a thread record lives across the swap:
//! other threads run and change both before the calling thread's timeline resumes, so what the
//! caller needs after it, it reads afresh. What each raise found stays on the stack of the thread
//! that raised, so the level ledger needs no handover: the switching thread raised to the dispatch
//! level and lowers from it when it resumes, and the thread it switches to does the same — or,
//! fresh, lowers at its start.
//!
//! The dispatcher lock (KiDispatcherLock, [`super::DISPATCHER`]'s cell lock) does need one, and is
//! held across the swap, as Windows 2000's SwapContext holds it: the switching thread takes it
//! (the caller's guard, handed to [`switch_to`]) and the thread the swap resumes frees it, in
//! `switch_to`'s return path, or a fresh thread in its first step, before it lowers. The lock word
//! names the processor, so the free is the same processor's. Until the swap is done, then, no
//! other processor reaches the dispatcher, and so none can see a half-switched thread: the thread
//! switched out is already back on a ready list or a wait (or ended), but its registers and stack
//! are its own until the swap has saved them, and no processor can select it before the lock is
//! free. The incoming thread's Running state is written by the swap under the same lock. An exit
//! switch ([`exit_to`]) hands the lock over the same way; its thread never resumes to free one.
//!
//! [`swap_context`] moves the processor from one thread to another: it saves the caller's
//! nonvolatile registers and `esp` into a switch frame on the old thread's kernel stack, saves its
//! floating-point state (x87, MXCSR and the XMM registers) into its record (restoring the new
//! thread's), installs the new thread's stack top as the TSS `esp0`, rewrites the TEB descriptor's
//! base, loads CR3 when the address space changes, and resumes the new thread. [`THREAD_STARTUP`]
//! is a fresh thread's first instructions, reached as the planted return address of the initial
//! switch: it zeroes the registers, frees the dispatcher lock and lowers the level from the
//! switch's to the passive one, calls the system routine, and a user thread then enters ring 3
//! from its planted trap frame.
//!
//! The address space a thread runs on is its address-space process's (see [`super::attach`]): its
//! owner's, or while attached the process it attached to. The switch compares the two threads'
//! address-space processes, not their owners, and loads the incoming one's directory: a thread
//! attached to another process, switched away and back, resumes on the directory it attached to.
//! CR3 always holds the running thread's address-space directory (an attach moves both together,
//! masked), which debug builds check wherever a thread resumes.
//!
//! Load-bearing discipline: `cli` spans everything from the old `esp`'s save to the new one's load
//! — the `esp0`, the TEB descriptor, the CR3 load — so no interrupt lands on a half-installed
//! thread. Kernel stacks are mapped in every address space (the kernel stack region's tables are
//! shared), so both stacks stay mapped across the CR3 load. One resume tail (`popfd`; `ret`) serves
//! both frame shapes: a saved frame returns into the resume label, a fresh frame's planted return
//! address is the startup stub.

// --- Pinned machine-state offsets -----------------------------------------
//
// The assembly addresses a thread's machine state and its process's scheduling record through these
// byte offsets; the thread record's layout tests pin them to the real `#[repr(C)]` layouts.

/// The `state` byte's offset in the thread record: the swap writes Running here before anything
/// else observes the new thread. Host tests pin this to the thread record's `#[repr(C)]` layout.
pub const THREAD_STATE_OFF: u32 = 0;

/// The saved-esp field's offset in the thread record: what a switch stores the old thread's switch
/// frame at and loads the new thread's stack from. Host tests pin this to the thread record's
/// `#[repr(C)]` layout.
pub const THREAD_KERNEL_STACK_OFF: u32 = 8;

/// The stack-top field's offset in the thread record: the gate-slot top that becomes the TSS ring-0
/// stack pointer at every switch. Host tests pin this to the thread record's `#[repr(C)]` layout.
pub const THREAD_INITIAL_STACK_OFF: u32 = 12;

/// The TEB-page field's offset in the thread record: the base the switch writes into the TEB
/// descriptor (0 for kernel and idle threads). Host tests pin this to the thread record's
/// `#[repr(C)]` layout.
pub const THREAD_TEB_VA_OFF: u32 = 16;

/// The address-space pointer's offset in the thread record: pointer identity between the two
/// threads' address-space processes decides the CR3 load, and the incoming one's names the
/// directory. Host tests pin this to the thread record's `#[repr(C)]` layout.
pub const THREAD_SPACE_OFF: u32 = 20;

/// The saved floating-point state's offset in the thread record (taken from the layout itself:
/// nothing else depends on where it sits, so it is not pinned to a number; the record's layout
/// keeps it 16-byte aligned, as `fxsave` needs).
pub const THREAD_FPU_OFF: u32 = core::mem::offset_of!(super::thread::Thread, fpu) as u32;

/// The directory-base offset inside the scheduling record, read only when the address space
/// changes.
pub const PROCESS_DIR_PHYS_OFF: u32 = 0;

/// The processor's tables' offset in its control region, which the swap addresses them through.
const PCR_TABLES_OFF: u32 = core::mem::offset_of!(crate::pcr::Pcr, tables) as u32;

/// The TSS's ring-0 stack pointer's offset in the processor control region.
const PCR_ESP0_OFF: u32 = PCR_TABLES_OFF + crate::cpu::TSS_ESP0_OFFSET;

/// The TEB descriptor's base-byte offsets in the processor control region: 15:0, 23:16 and 31:24
/// (the descriptor's own offsets, [`SegmentDescriptor::set_base`]'s model).
///
/// [`SegmentDescriptor::set_base`]: crate::cpu::gdt::SegmentDescriptor::set_base
const PCR_TEB_DESCRIPTOR_OFF: u32 = PCR_TABLES_OFF + crate::cpu::TEB_DESCRIPTOR_OFFSET;
const TEB_BASE_LO_OFF: u32 =
    PCR_TEB_DESCRIPTOR_OFF + crate::cpu::gdt::SegmentDescriptor::BASE_LOW_OFFSET;
const TEB_BASE_MID_OFF: u32 =
    PCR_TEB_DESCRIPTOR_OFF + crate::cpu::gdt::SegmentDescriptor::BASE_MID_OFFSET;
const TEB_BASE_HI_OFF: u32 =
    PCR_TEB_DESCRIPTOR_OFF + crate::cpu::gdt::SegmentDescriptor::BASE_HIGH_OFFSET;

/// Switch the processor from `from`, the running thread, to `to`: install `to` in the current
/// slot (its quantum handed over), then swap, the dispatcher lock held across (see the module
/// notes). Returns when a later switch resumes `from`, at the dispatch level, with the lock that
/// switch held freed and every dispatcher borrow the caller held before it gone stale: the caller
/// reads afresh. The guard is the proof of the level and of the lock, and consuming it keeps any
/// dispatch-level borrow from crossing the swap.
#[cfg(target_arch = "x86")]
pub fn switch_to(
    mut dispatcher: crate::level::Held<'_, crate::level::Dispatch, super::dispatcher::Dispatcher>,
    from: super::thread::ThreadId,
    to: super::thread::ThreadId,
) {
    let (old, new) = install(&mut dispatcher, from, to);
    // SAFETY: the thread the swap resumes frees the lock, here below or in a fresh thread's first
    // step, on this processor at the dispatch level, before anything there takes the dispatcher.
    let dispatch = unsafe { dispatcher.hand_over() };
    // SAFETY: both records are the database's, pinned; `to` is the dispatcher's selection (a
    // woken waiter, a ready thread, or the idle fallback), so its frame is planted (fresh) or
    // saved (resumed), and `install` adopted it as the running thread; the dispatcher lock and
    // the dispatch level hold every other user of the dispatcher off until the swap is done.
    unsafe { swap_context(old.cast(), new.cast()) };
    // SAFETY: resumed by a switch, which handed this processor the dispatcher lock at the
    // dispatch level; no reference reached through it is live.
    unsafe { super::DISPATCHER.free_handed_over() };
    debug_assert_on_own_space(dispatch);
}

/// The exit's switch: as [`switch_to`], for a `from` that has ended. Its timeline ends at the swap:
/// the raise its caller made is never lowered, its kernel stack keeps only abandoned frames, and
/// the dispatcher lock it hands over is freed by the thread the swap resumes.
#[cfg(target_arch = "x86")]
pub fn exit_to(
    mut dispatcher: crate::level::Held<'_, crate::level::Dispatch, super::dispatcher::Dispatcher>,
    from: super::thread::ThreadId,
    to: super::thread::ThreadId,
) -> ! {
    let (old, new) = install(&mut dispatcher, from, to);
    // SAFETY: as in `switch_to`: the thread the swap resumes frees the lock.
    unsafe { dispatcher.hand_over() };
    // SAFETY: as in `switch_to`; `from` never runs again, which the record's teardown allows (it
    // is renewed only by a create, which no thread runs before this swap).
    unsafe { swap_context(old.cast(), new.cast()) };
    unreachable!("a terminated thread never resumes")
}

/// The switch's install, in a borrow of the dispatcher that ends before the swap (its lock does
/// not): `to` takes the current slot. Returns the two records' addresses, what the swap is handed.
#[cfg(target_arch = "x86")]
fn install(
    dispatcher: &mut super::dispatcher::Dispatcher,
    from: super::thread::ThreadId,
    to: super::thread::ThreadId,
) -> (*mut super::thread::Thread, *mut super::thread::Thread) {
    debug_assert_ne!(from, to, "a switch to the running thread");
    // The swap saves the flags and the resumed thread's are put back as it saved them: at the
    // dispatch level, enabled, as every switch leaves the ledger.
    debug_assert!(
        crate::pcr::pcr().interrupts_enabled(),
        "a switch at the dispatch level runs enabled"
    );
    debug_assert_eq!(
        dispatcher.current(),
        Some(from),
        "a switch from the running thread"
    );
    let from = dispatcher.thread_address(from);
    (from, dispatcher.enter(to))
}

// Only the records' addresses cross the boundary, as opaque pointers: the asm consumes them through
// the pinned offsets above, which the thread record's `#[repr(C)]` prefix holds to.
#[cfg(target_arch = "x86")]
unsafe extern "C" {
    /// Switch the processor from the thread record at `old` to the one at `new`, entered at the
    /// dispatch level with interrupts enabled. Never "returns" in the calling thread's present: the
    /// return path executes when a later switch resumes `old`.
    ///
    /// Both records are live; `new`'s switch frame is planted (fresh) or saved (resumed), and the
    /// dispatcher has adopted it as the running thread; the caller holds the dispatcher lock, which
    /// the thread resumed frees.
    fn swap_context(old: *mut core::ffi::c_void, new: *mut core::ffi::c_void);

    /// The startup stub's address, planted by the frame builder as a fresh thread's switch-frame
    /// return address. Address-only; the stub is never called from Rust.
    #[link_name = "thread_startup"]
    pub static THREAD_STARTUP: u8;
}

/// Debug builds: CR3 holds the running thread's address-space directory, wherever a thread resumes.
#[cfg(target_arch = "x86")]
fn debug_assert_on_own_space(dispatch: &mut crate::level::At<crate::level::Dispatch>) {
    if cfg!(debug_assertions) {
        let cr3: u32;
        // SAFETY: reading CR3 has no side effect.
        unsafe { core::arch::asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack)) };
        let space = super::DISPATCHER
            .get(dispatch)
            .thread(super::current_thread())
            .space;
        // SAFETY: a running thread's address-space process outlives its scope on it.
        let dir_phys = unsafe { (*space).dir_phys() };
        assert_eq!(
            crate::mem::paging::cr3_directory(cr3),
            dir_phys,
            "a thread resumes on its address-space directory"
        );
    }
}

// The swap. cdecl: [esp+4] = old, [esp+8] = new; eax/ecx/edx are scratch, edi/esi hold the two
// thread pointers. The switch frame, lowest word first: captured EFLAGS, the resume label, then the
// saved nonvolatiles (ebp nearest the frame, so a stack walk finds it first).
#[cfg(target_arch = "x86")]
core::arch::global_asm!(
    ".section .text.swap_context, \"ax\"",
    ".global swap_context",
    "swap_context:",
    // Save the caller's nonvolatiles first, while their caller values are still in the registers.
    "    push ebx",
    "    push esi",
    "    push edi",
    "    push ebp",
    // The switch frame's return-address slot: pushed by the asm itself, so every saved frame
    // resumes through the same label.
    "    mov eax, offset .Lresume",
    "    push eax",
    "    pushfd",
    // Six words pushed: the cdecl arguments now sit at [esp+28] and [esp+32].
    "    mov edi, [esp + 28]",
    "    mov esi, [esp + 32]",
    // The one data effect with IF still per the caller: the new thread reads Running before the
    // dispatcher lock is freed (by the new thread itself, after the swap).
    "    mov byte ptr [esi + {state_off}], {running}",
    // From here until the new esp is live no interrupt may run. Order: save the old esp, install
    // the new esp0, rewrite the TEB base, load CR3 (only on an address-space change), switch esp.
    "    cli",
    // The floating-point state: the old thread's saved, the new thread's restored (`fxrstor`
    // replaces the whole unit's state, so nothing of the old thread's survives the switch). Both
    // records are kernel statics, mapped in every directory.
    "    fxsave [edi + {fpu_off}]",
    "    fxrstor [esi + {fpu_off}]",
    "    mov [edi + {kstack_off}], esp",
    "    mov edx, offset {pcr}",
    "    mov eax, [esi + {init_stack_off}]",
    "    mov [edx + {esp0_off}], eax",
    "    mov eax, [esi + {teb_off}]",
    "    mov [edx + {teb_lo}], ax",
    "    shr eax, 16",
    "    mov [edx + {teb_mid}], al",
    "    shr eax, 8",
    "    mov [edx + {teb_hi}], al",
    "    mov eax, [edi + {space_off}]",
    "    cmp eax, [esi + {space_off}]",
    "    je 1f",
    "    mov eax, [esi + {space_off}]",
    "    add eax, {dir_phys_off}",
    "    mov eax, [eax]",
    "    mov cr3, eax",
    "1:",
    // The new thread is fully installed; from here interrupts are safe again.
    "    mov esp, [esi + {kstack_off}]",
    "    sti",
    "    popfd",
    "    ret",
    // Resumed frames land here: restore the new thread's saved nonvolatiles in reverse push order
    // and return into its Rust caller (the cdecl arguments stay for the caller to pop).
    ".Lresume:",
    "    pop ebp",
    "    pop edi",
    "    pop esi",
    "    pop ebx",
    "    ret",
    state_off = const THREAD_STATE_OFF,
    kstack_off = const THREAD_KERNEL_STACK_OFF,
    init_stack_off = const THREAD_INITIAL_STACK_OFF,
    teb_off = const THREAD_TEB_VA_OFF,
    fpu_off = const THREAD_FPU_OFF,
    space_off = const THREAD_SPACE_OFF,
    dir_phys_off = const PROCESS_DIR_PHYS_OFF,
    pcr = sym crate::pcr::PCR,
    esp0_off = const PCR_ESP0_OFF,
    teb_lo = const TEB_BASE_LO_OFF,
    teb_mid = const TEB_BASE_MID_OFF,
    teb_hi = const TEB_BASE_HI_OFF,
    running = const super::thread::ThreadState::Running as u8,
);

// The startup stub: a fresh thread's first instructions. Entry esp is the system-routine word of
// the planted initial frame; no caller frame exists, so the registers are zeroed first. After the
// flag test nothing may touch the stack except the popad/iretd exit (the frame is consumed).
#[cfg(target_arch = "x86")]
core::arch::global_asm!(
    ".section .text.thread_startup, \"ax\"",
    ".global thread_startup",
    "thread_startup:",
    // No caller's saved-register frame exists on a fresh stack.
    "    xor ebx, ebx",
    "    xor esi, esi",
    "    xor edi, edi",
    "    xor ebp, ebp",
    "    call {lower}",
    "    pop eax",
    "    call eax",
    "    add esp, 8",
    "    pop ecx",
    "    test ecx, ecx",
    "    jz .Lno_context",
    // User thread: load the fixed segment set, then leave through the shared frame's exit tail
    // (popad over the eight register words, drop the vector and error pad, iretd into ring 3).
    "    mov ax, {user_data}",
    "    mov ds, ax",
    "    mov es, ax",
    "    mov ax, {teb}",
    "    mov fs, ax",
    "    xor eax, eax",
    "    mov gs, ax",
    "    popad",
    "    add esp, 8",
    "    iretd",
    // A kernel thread's system routine returned: no user context exists to enter. Halt with
    // interrupts disabled after the report.
    ".Lno_context:",
    "    cli",
    "    jmp {bug}",
    user_data = const crate::cpu::gdt::USER_DATA_SELECTOR | 3,
    teb = const crate::cpu::gdt::TEB_SELECTOR | 3,
    lower = sym fresh_thread_level,
    bug = sym startup_no_user_context,
);

// --- The startup stub's callees ---------------------------------------------

/// A fresh thread's first step (cdecl, called from the startup stub): free the dispatcher lock the
/// switch into it handed over, then lower from the dispatch level the switch ran at to the passive
/// level, interrupts enabled. The switching thread's raise is its own to lower when it resumes.
#[cfg(target_arch = "x86")]
unsafe extern "C" fn fresh_thread_level() {
    // SAFETY: entered only by a switch's swap, which handed this processor the dispatcher lock at
    // the dispatch level; nothing has run since.
    unsafe { super::DISPATCHER.free_handed_over() };
    crate::pcr::pcr().lower(crate::interrupt::irql::OldIrql::THREAD_START);
    if cfg!(debug_assertions) {
        crate::level::raised(debug_assert_on_own_space);
    }
}

/// A kernel thread's system routine returned with no user context to enter: a kernel bug, which
/// stops the machine as a panic does (`crate::bugcheck`). Never returns; the stub jumps here with
/// interrupts already disabled.
#[cfg(target_arch = "x86")]
unsafe extern "C" fn startup_no_user_context() -> ! {
    use crate::bugcheck::STATUS_BREAKPOINT;
    crate::stop!(
        KMODE_EXCEPTION_NOT_HANDLED,
        [STATUS_BREAKPOINT, 0, 0, 0],
        "sched",
        "BUG: a kernel thread's system routine returned with no user context"
    )
}

// --- The switch's data decisions -------------------------------------------
//
// The pure half of the swap: every decision the assembly acts on, as a plain function over the two
// thread records, host-testable.

/// One switch's decisions: what the assembly will write and load.
pub struct SwitchPlan {
    /// Whether the two threads run on one address space (their address-space processes are one).
    pub same_space: bool,
    /// The directory base to load into CR3 — the new thread's address-space process's, only when
    /// the address space changes; a switch within one loads nothing.
    pub cr3: Option<crate::mem::phys::PhysAddr>,
    /// The base written into the TEB segment descriptor: the new thread's own TEB page, on every
    /// switch.
    pub teb_base: u32,
    /// The value installed as the TSS `esp0`: the new thread's stack top (never its saved
    /// mid-syscall stack pointer — a gate entry starts at the top).
    pub esp0: u32,
    /// The value loaded as the new `esp`: the new thread's saved kernel-stack pointer.
    pub new_kernel_esp: u32,
}

/// Compute the switch's data decisions. Refuses (panics) when a DPC routine is active: switching
/// would abandon its frames mid-routine. The caller passes the flag.
pub fn switch_plan(
    old: &super::thread::Thread,
    new: &super::thread::Thread,
    dpc_active: bool,
) -> SwitchPlan {
    assert!(
        !dpc_active,
        "context switch attempted while a DPC routine is active"
    );
    let same_space = core::ptr::eq(old.space, new.space);
    SwitchPlan {
        same_space,
        cr3: if same_space {
            None
        } else {
            // SAFETY: a thread's address-space process outlives its scope on it (the owner, its
            // thread); the accessor reads the leading directory-base field.
            Some(unsafe { (*new.space).dir_phys() })
        },
        teb_base: new.teb_va,
        esp0: new.initial_stack,
        new_kernel_esp: new.kernel_stack,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cpu::gdt::TEB_SELECTOR;
    use crate::sched::process::SchedProcess;
    use crate::sched::testkit::Rec;
    use crate::sched::thread::{Thread, ThreadState};
    use crate::user::TEB_PAGE;

    /// A created thread's TEB: the second thread's, below the main thread's.
    const SECOND_TEB: u32 = TEB_PAGE - 4096;

    /// Two threads of one process and a third of another, with machine state filled in.
    fn threads() -> (Rec<Thread>, Rec<Thread>, Rec<Thread>) {
        crate::sched::testkit::dispatcher();
        let p1 = Box::leak(Box::new(SchedProcess::new(
            crate::mem::phys::PhysAddr::new(0x0090_0000),
            8,
        )));
        let p2 = Box::leak(Box::new(SchedProcess::new(
            crate::mem::phys::PhysAddr::new(0x00B0_0000),
            8,
        )));
        let of = |process: *mut SchedProcess, teb: u32, slot: u32| {
            let mut t = crate::sched::testkit::thread(process);
            t.teb_va = teb;
            t.initial_stack = crate::mem::paging::gate_slot_top(slot);
            t.kernel_stack = t.initial_stack - 84;
            t
        };
        (
            of(p1 as *mut SchedProcess, TEB_PAGE, 0),
            of(p1 as *mut SchedProcess, SECOND_TEB, 1),
            of(p2 as *mut SchedProcess, TEB_PAGE, 0),
        )
    }

    // C2: the CR3 and TEB decisions are pure functions of the pair.

    /// A cross-process switch loads the new process's directory; a same-process switch loads
    /// nothing but still re-points the TEB descriptor (threads of one process never share a TEB);
    /// `esp0` is always the new thread's stack top.
    #[test]
    fn cr3_follows_the_process_and_the_teb_follows_the_thread() {
        let (a, same, cross) = threads();

        let same_process = switch_plan(&a, &same, false);
        assert!(same_process.same_space);
        assert_eq!(same_process.cr3, None);
        assert_eq!(same_process.teb_base, SECOND_TEB);
        assert_eq!(same_process.esp0, same.initial_stack);
        assert_eq!(same_process.new_kernel_esp, same.kernel_stack);

        let cross_process = switch_plan(&a, &cross, false);
        assert!(!cross_process.same_space);
        assert_eq!(
            cross_process.cr3,
            Some(crate::mem::phys::PhysAddr::new(0x00B0_0000))
        );
        assert_eq!(cross_process.teb_base, TEB_PAGE);
    }

    /// A thread attached to another process switches as that process's threads do: away from its
    /// own process's threads it loads the attached directory, and back to it from them it loads
    /// it again — never its owner's — while between it and the attached process's threads nothing
    /// is loaded. Detached, it switches as its owner's thread again.
    #[test]
    fn cr3_follows_the_attached_address_space() {
        let (mut attacher, own_sibling, of_target) = threads();
        let target = of_target.process;
        // SAFETY: the target's record is leaked; the thread is attached to its own process.
        assert_eq!(
            unsafe { attacher.attach_space(target) },
            Some(crate::mem::phys::PhysAddr::new(0x00B0_0000))
        );

        let back_from_sibling = switch_plan(&own_sibling, &attacher, false);
        assert_eq!(
            back_from_sibling.cr3,
            Some(crate::mem::phys::PhysAddr::new(0x00B0_0000)),
            "resumes on the attached directory"
        );
        let to_sibling = switch_plan(&attacher, &own_sibling, false);
        assert_eq!(
            to_sibling.cr3,
            Some(crate::mem::phys::PhysAddr::new(0x0090_0000))
        );
        assert!(switch_plan(&of_target, &attacher, false).same_space);
        assert_eq!(switch_plan(&attacher, &of_target, false).cr3, None);

        attacher.detach_space();
        assert_eq!(
            switch_plan(&of_target, &attacher, false).cr3,
            Some(crate::mem::phys::PhysAddr::new(0x0090_0000))
        );
        assert!(switch_plan(&own_sibling, &attacher, false).same_space);
    }

    // C1's plantable half: the saved stack pointer's shape.

    /// A never-run thread's `kernel_stack` is exactly its planted switch frame (the frame builder's
    /// invariant), and `esp0` is never the mid-stack value: a gate entry starts at the top, a
    /// switch-in starts at the saved frame.
    #[test]
    fn the_saved_stack_pointer_is_the_planted_frame_not_the_top() {
        let (a, _same, _cross) = threads();
        // The builder's contract: kernel_stack points at a valid planted switch frame, esp0 at the
        // slot top.
        assert_eq!(a.kernel_stack, a.initial_stack - 84);
        assert_ne!(a.kernel_stack, a.initial_stack);

        let plan = switch_plan(&a, &a, false);
        assert_eq!(plan.new_kernel_esp, a.kernel_stack);
        assert_eq!(plan.esp0, a.initial_stack);
    }

    // C5: the DPC-active refusal.

    /// A switch attempted while a DPC routine is active is refused: the plan panics before any
    /// state moves.
    #[test]
    fn a_switch_under_an_active_dpc_routine_is_refused() {
        let (a, _same, cross) = threads();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            switch_plan(&a, &cross, true)
        }));
        assert!(result.is_err());
    }

    // C3's dispatcher half: the caller-side install.

    /// The selected thread takes the current slot; the processor is marked idle exactly when it is
    /// the idle thread. The Standby-to-Running state write is the swap's own effect.
    #[test]
    fn the_dispatcher_adopts_the_selected_thread() {
        let (mut idle, _same, worker) = threads();
        idle.state = ThreadState::Running;

        let mut dispatcher = crate::sched::testkit::installed();
        // The boot install: the idle thread is current.
        dispatcher.install_idle_thread(idle.id());
        assert_eq!(dispatcher.current(), Some(idle.id()));
        assert!(dispatcher.processor_idle());

        // Nothing schedulable: the loop stays in the idle call.
        assert!(!dispatcher.has_schedulable());

        // Readying the worker selects it into the standby slot; adoption installs it as current and
        // un-marks the idle processor.
        dispatcher.make_ready(worker);
        assert!(dispatcher.has_schedulable());
        let selected = dispatcher.select_next();
        assert_eq!(selected, Some(worker.id()));
        dispatcher.enter(worker.id());
        assert_eq!(dispatcher.current(), Some(worker.id()));
        assert!(dispatcher.next_thread().is_none());
        assert!(!dispatcher.processor_idle());

        // Adopting the idle thread marks the processor idle again.
        dispatcher.enter(idle.id());
        assert!(dispatcher.processor_idle());
    }

    // B6: the TEB descriptor edit's and the esp0 store's offsets.

    /// The swap's stores address the processor control region's tables: `esp0` in its TSS, the
    /// three base bytes in the GDT's TEB slot, at the descriptor's own base offsets (which
    /// `SegmentDescriptor::set_base` models).
    #[test]
    fn the_switch_stores_address_the_processor_tables() {
        assert_eq!((TEB_SELECTOR >> 3) as usize, 6);
        let tables = core::mem::offset_of!(crate::pcr::Pcr, tables) as u32;
        assert_eq!(PCR_ESP0_OFF, tables + crate::cpu::TSS_ESP0_OFFSET);
        assert_eq!(PCR_TEB_DESCRIPTOR_OFF, tables + TEB_SELECTOR as u32);
        assert_eq!(TEB_BASE_LO_OFF, PCR_TEB_DESCRIPTOR_OFF + 2);
        assert_eq!(TEB_BASE_MID_OFF, PCR_TEB_DESCRIPTOR_OFF + 4);
        assert_eq!(TEB_BASE_HI_OFF, PCR_TEB_DESCRIPTOR_OFF + 7);
    }
}
