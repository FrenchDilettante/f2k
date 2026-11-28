//! A thread's user-mode context as the context services read and write it (Windows 2000's
//! KeContextFromKframes and KeContextToKframes): the control, integer and segment registers in its
//! user trap frame, the floating-point state in its `fxsave` image. NtGetContextThread and
//! NtSetContextThread go through here, and NtContinue (and NtRaiseException's first chance) put
//! a context's floating-point state back through [`restore_own_floating_state`].
//!
//! Windows 2000's discipline: a thread's context is read and written for the running thread from
//! its own live state, and for another thread from the state it left when it went off its
//! processor (the caller suspends it first, so that state stays put). F2K switches the
//! floating-point state eagerly (`sched::switch`), so a thread off a processor holds its
//! floating-point state in its record, and its user trap frame at the top of its kernel stack; the
//! running thread's floating-point state is the processor's, saved into its record (and, when
//! changed, loaded back) at the dispatch level, so that no switch comes between.
//!
//! Another thread's state is reached under the dispatcher lock, and only while the thread is not
//! running ([`off_processor`] asserts it): a thread goes on or off a processor only under that lock
//! (the switch holds it across the swap), so while it is held a thread that is not running stays
//! off every processor, and nothing writes its frame or its floating-point image. Today the only
//! running thread is the caller, so the assertion never fires. With more processors the target may
//! be running on another one: phase 4 takes Windows 2000's way, PsGetContextThread's and
//! PsSetContextThread's kernel APC queued to the target, which reads or writes its own frames
//! there while the caller waits for it.

use super::seh::{self, Context};
use super::TrapFrame;
use crate::sched::thread::{FxSaveArea, ThreadId, ThreadState};
use crate::status::*;

/// A thread's user trap frame: at the top of its kernel-stack slot (where every ring-3 entry, and a
/// fresh thread's planted frame, puts it).
fn user_frame(initial_stack: u32) -> *mut TrapFrame {
    (initial_stack - core::mem::size_of::<TrapFrame>() as u32) as *mut TrapFrame
}

/// Whether another thread's state, read under the dispatcher lock, may be reached: not when it has
/// ended (STATUS_UNSUCCESSFUL: it has no user state left), and never while it runs, which the
/// caller's own thread alone does today (see the module notes; phase 4 reaches a running thread
/// through its kernel APC instead).
///
/// # Panics
///
/// The thread is running.
fn off_processor(state: ThreadState) -> Result<(), NtStatus> {
    assert_ne!(
        state,
        ThreadState::Running,
        "another thread's context reached while it runs"
    );
    if state == ThreadState::Terminated {
        return Err(STATUS_UNSUCCESSFUL);
    }
    Ok(())
}

/// The running thread's floating-point image, at the dispatch level: its live state saved into its
/// record, `f` run over the image, and the image loaded back when `load` asks (a resume changed
/// it). The host's tests never reach it (they have no processor state of the kernel's), so only
/// the target saves and loads.
#[cfg_attr(not(target_arch = "x86"), allow(unused_variables))]
fn with_own_image<R>(load: bool, f: impl FnOnce(&mut FxSaveArea) -> R) -> R {
    use crate::level::Dispatch;
    let current = crate::sched::current_thread();
    crate::level::raised::<Dispatch, _>(|dispatch| {
        let mut dispatcher = crate::sched::DISPATCHER.get(dispatch);
        let record = dispatcher.thread_mut(current);
        #[cfg(target_arch = "x86")]
        crate::cpu::fpu::save(&mut record.fpu);
        let answer = f(&mut record.fpu);
        #[cfg(target_arch = "x86")]
        if load {
            crate::cpu::fpu::restore(&record.fpu);
        }
        answer
    })
}

/// NtContinue's and NtRaiseException's share of a resume: the floating-point state the context's
/// flags name (FloatSave, the extended registers) into the running thread's own state. Nothing
/// when they name neither.
pub fn restore_own_floating_state(context: &Context) {
    if seh::names_floating_state(context) {
        with_own_image(true, |image| seh::restore_floating_state(image, context));
    }
}

/// Fill the register sets `context`'s flags name from `thread`'s state ([`seh::capture_context`]):
/// the running thread's from `own_frame` (its service's trap frame) and its live floating-point
/// state, another's from what it left going off the processor. STATUS_UNSUCCESSFUL for a thread
/// that has ended: it has no user state left.
pub fn get(thread: ThreadId, own_frame: &TrapFrame, context: &mut Context) -> Result<(), NtStatus> {
    use crate::level::Dispatch;
    if thread == crate::sched::current_thread() {
        with_own_image(false, |image| {
            seh::capture_context(context, own_frame, image)
        });
        return Ok(());
    }
    crate::level::raised::<Dispatch, _>(|dispatch| {
        let dispatcher = crate::sched::DISPATCHER.get(dispatch);
        let record = dispatcher.thread(thread);
        off_processor(record.state())?;
        // SAFETY: a program's thread that has not ended keeps its kernel-stack slot, mapped in
        // every address space, its user trap frame at the slot's top; it is off every processor
        // (`off_processor`), and stays off while the dispatcher lock is held, so nothing writes the
        // frame meanwhile.
        let frame = unsafe { &*user_frame(record.initial_stack) };
        seh::capture_context(context, frame, &record.fpu);
        Ok(())
    })
}

/// Put the register sets `context`'s flags name into `thread`'s state, as a resume does: the
/// control and integer registers into its user trap frame ([`seh::restore_context`]: the running
/// thread's `own_frame`, another's at its kernel stack's top), the floating-point state into its
/// image ([`seh::restore_floating_state`]: the running thread's loaded at once, another's when it
/// next runs). The segment registers are the kernel's. A debug register enabling a breakpoint is
/// logged as not yet implemented and left out; the rest applies. STATUS_UNSUCCESSFUL for a thread
/// that has ended.
pub fn set(thread: ThreadId, own_frame: &mut TrapFrame, context: &Context) -> Result<(), NtStatus> {
    use crate::level::Dispatch;
    if seh::asks_for_breakpoints(context) {
        crate::dbgprint::unhandled(
            "ntoskrnl",
            "NtSetContextThread",
            format_args!("Dr7=0x{:X}", context.dr7),
            format_args!("the debug registers (hardware breakpoints) are not yet implemented"),
        );
    }
    if thread == crate::sched::current_thread() {
        seh::restore_context(own_frame, context);
        restore_own_floating_state(context);
        return Ok(());
    }
    crate::level::raised::<Dispatch, _>(|dispatch| {
        let mut dispatcher = crate::sched::DISPATCHER.get(dispatch);
        let record = dispatcher.thread_mut(thread);
        off_processor(record.state())?;
        // SAFETY: as in `get`: the thread's own frame at its slot's top, the thread off every
        // processor while the dispatcher lock is held.
        let frame = unsafe { &mut *user_frame(record.initial_stack) };
        seh::restore_context(frame, context);
        seh::restore_floating_state(&mut record.fpu, context);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Another thread's state is reached while it is off every processor, refused once it has
    /// ended.
    #[test]
    fn a_thread_off_the_processor_is_reached_and_an_ended_one_refused() {
        for state in [
            ThreadState::Initialized,
            ThreadState::Ready,
            ThreadState::Standby,
            ThreadState::Waiting,
        ] {
            assert_eq!(off_processor(state), Ok(()), "{state:?}");
        }
        assert_eq!(
            off_processor(ThreadState::Terminated),
            Err(STATUS_UNSUCCESSFUL)
        );
    }

    /// A running thread's frames change under the reader: the read is refused outright.
    #[test]
    #[should_panic(expected = "reached while it runs")]
    fn a_running_thread_is_never_reached() {
        let _ = off_processor(ThreadState::Running);
    }
}
