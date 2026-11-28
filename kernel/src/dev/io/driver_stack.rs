//! The stacks the drivers' code runs on, and the switch onto them.

use core::cell::UnsafeCell;
use core::ptr::NonNull;

use super::*;
use crate::level;
use crate::sched::event::{Event, EventKind};
use crate::sched::wait::{WaitReason, WaitableId};
use crate::sync::SyncCell;

/// A drivers' stack: 64 KiB of kernel memory. A 32 KiB kernel stack under a system service's
/// unoptimized frames leaves a driver too little of the 12 KiB Windows 2000 gives it.
const DRIVER_STACK: usize = 64 * 1024;

#[repr(C, align(16))]
struct DriverStack([u8; DRIVER_STACK]);

// The drivers' stacks: each reached only by the thread [`Stacks`] gives it to, by address.
static STACKS: SyncCell<[DriverStack; DRIVER_STACKS]> =
    SyncCell::new([const { DriverStack([0; DRIVER_STACK]) }; DRIVER_STACKS]);

/// The event a thread waiting for a free stack waits on, set as each is given up.
// An event embedded in a static: named by its header's address (`WaitableId::Embedded`), and
// reached only through the dispatcher once named.
pub(super) struct StackFreed(pub(super) UnsafeCell<Event>);

// SAFETY: one processor. The event is touched directly once, by `init` at boot, before any
// driver's call; from then on only the dispatcher reaches its header, by its address,
// serialized at the dispatch level.
unsafe impl Sync for StackFreed {}

pub(super) static FREED: StackFreed = StackFreed(UnsafeCell::new(Event::new(
    EventKind::Synchronization,
    false,
)));

impl StackFreed {
    /// The event's name: its header's address. No reference to the event is formed.
    fn id(&self) -> WaitableId {
        // SAFETY: a projection inside the static's own cell: it computes the header's address
        // and reads nothing.
        let header = unsafe { core::ptr::addr_of_mut!((*self.0.get()).waitable) };
        WaitableId::Embedded(NonNull::new(header).expect("a static is not null"))
    }
}

/// Run `body` on a drivers' stack of the running thread's own, inside a critical region,
/// waiting while every stack is taken; at once when already on one (a driver's call back). No
/// lock is held across the call; a request left pending is waited for off the stack.
pub fn on_driver_stack<R>(body: impl FnOnce() -> R) -> R {
    let me = u32::from(crate::sched::current_thread().index()) + 1;
    if with_io(|io| io.stacks.runs(me)) {
        return body();
    }
    crate::process::threads::critical_region(|| {
        let index = loop {
            match with_io(|io| io.stacks.claim(me)) {
                Claim::Took(index) | Claim::Running(index) => break index,
                Claim::Busy => {
                    crate::sched::wait::wait_current_for(FREED.id(), WaitReason::Executive, None);
                }
            }
        };
        let mut result = None;
        let mut call = Some(|| result = Some(body()));
        // SAFETY: the stack's address, computed without a reference (a place projection
        // through the cell's pointer, bounds-checked).
        let top = unsafe { (&raw const (*STACKS.get())[index]) as u32 } + DRIVER_STACK as u32;
        // SAFETY: the stack is this thread's alone until it gives it up; the trampoline runs
        // `call` there and returns to this one.
        unsafe { switch_and_call(top, trampoline_of(&call), (&raw mut call).cast()) };
        with_io(|io| io.stacks.give_up(index));
        level::raised::<crate::level::Dispatch, _>(|dispatch| {
            crate::sched::DISPATCHER
                .get(dispatch)
                .set_event(FREED.id(), 0)
        });
        result.expect("the body ran")
    })
}

/// The trampoline for a closure of type `F`: `context` is its `Option<F>`, taken and called.
fn trampoline_of<F: FnOnce()>(_: &Option<F>) -> extern "C" fn(*mut u8) {
    extern "C" fn trampoline<F: FnOnce()>(context: *mut u8) {
        // SAFETY: `on_driver_stack`'s Option<F>, alive across the call.
        let call = unsafe { &mut *context.cast::<Option<F>>() };
        (call.take().expect("called once"))();
    }
    trampoline::<F>
}

/// Call `function(context)` with the stack pointer at `top` (16-byte aligned at the call),
/// and come back to the caller's stack.
///
/// # Safety
///
/// `top` is the top of a stack no one else uses meanwhile, large enough for the call.
unsafe fn switch_and_call(top: u32, function: extern "C" fn(*mut u8), context: *mut u8) {
    // SAFETY: the caller's contract; the old stack pointer is kept on the new stack and
    // restored once the call returns, every caller-saved register given up to the call.
    unsafe {
        core::arch::asm!(
            "mov edx, esp",
            "mov esp, edi",
            "sub esp, 8",
            "push edx",
            "push ecx",
            "call eax",
            "add esp, 4",
            "pop esp",
            in("edi") top,
            in("eax") function,
            in("ecx") context,
            clobber_abi("C"),
        );
    }
}
