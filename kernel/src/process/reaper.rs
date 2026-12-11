//! The idle thread's reap step: an ended process's teardown, step 4 of its end.

use super::audit::audit_objects;
use super::eprocess::locked;
use super::{delete_if_unreferenced, pool, runner, teardowns, Process};

/// The idle thread's reap step: tear the ended process down, then let the runner decide what
/// follows by the process's own leg — the teardown audit, and on a boot of several programs the
/// next one (or the summary); the idle thread rests after the last. Whether the reap is quiescent —
/// no other process remains that has not been torn down — is decided once, before the teardown: it
/// decides whether the system-wide checks run now. Last, the reap is signaled to a thread waiting
/// for the teardowns ([`teardowns`]).
#[cfg(target_arch = "x86")]
pub fn reap() {
    teardowns::reap_begins();
    let process = pool::ended().expect("reap with no ended process");
    let end = process.end().expect("an ended process recorded its end");
    let leg = process.leg();
    // The session manager's end stops the machine (SESSION5), before its teardown.
    super::smss::reaped(process, end);
    // A registered subsystem's end stops the machine (STATUS_SYSTEM_PROCESS_TERMINATED), before
    // its teardown; an unregistered process changes nothing here.
    super::subsys::reaped(process, end);
    let quiescent = pool::quiescent_after(process);
    teardown(process, quiescent);
    runner::process_reaped(leg, end, quiescent);
    #[cfg(feature = "test-hooks")]
    if crate::boot::testhook::is(crate::boot::testhook::Hook::FaultExitio) {
        crate::user::check_volume_after_teardown();
    }
    teardowns::signal_reaped();
}

/// Tear the ended `process` down, step 4 of its end (see [`crate::process`]): the parked gate stack
/// goes, then its GDI objects (`crate::win32k::gdi`), its windows and window classes (see
/// `crate::win32k::window`) and the fonts it loaded for itself alone (`crate::win32k::fonts`),
/// then its client id ([`super::cid`]), then the object audit — its threads' records start over,
/// and at a `quiescent` reap the leak sweep runs — then, step 5, the process is deleted if nothing
/// beside its own reference holds its object (see [`delete_if_unreferenced`]); otherwise the last
/// handle or reference to go deletes it. Nothing here is observable to the process's waiters: its
/// object signalled at its last thread's exit, which the teardown checks first.
///
/// Runs on the idle thread, on the boot address space: the deletion's walk reads the dead
/// directory through the scratch window, never through a mapping, and nothing else here reaches the
/// process's user pages (its views' sections give their frames back through the frame database).
#[cfg(target_arch = "x86")]
fn teardown(process: &'static Process, quiescent: bool) {
    let end = process.end().expect("a torn-down process has ended");
    let object = crate::ob::locked(|directory| directory.process(process.object()))
        .expect("an ended process's object outlives its teardown");
    let signaled = crate::level::raised::<crate::level::Dispatch, _>(|dispatch| {
        let mut dispatcher = crate::sched::DISPATCHER.get(dispatch);
        let object = dispatcher.process_object_mut(object);
        object.waitable.signal_state() > 0 && object.exit_status == end.exit_status()
    });
    assert!(
        signaled,
        "a process's object signals its end before the teardown"
    );
    // Per thread first: the parked gate stack (the last exit's, or a later exit's in another
    // process: whichever is parked, its owner off it for good, since this runs on the idle
    // thread's boot stack). Then per process: its GDI objects (they live in GDI's own table, not
    // its handle table, so its handles' release left them); its windows, window classes and
    // private fonts, if it ever entered win32k; the audit, with the record still the process's;
    // then the deletion, which may free it.
    crate::mem::kstacks::release_parked();
    crate::win32k::gdi::end_process(crate::win32k::gdi::Owner {
        process: process.object().index,
        id: process.id(),
    });
    if process.win32k().is_some() {
        // A process connects at its first win32k service, which a boot without win32k refuses
        // (`user::syscall`): a connection there is a bug, not a step to skip.
        use crate::boot::subsys::{require, Subsystem};
        require(Subsystem::WinSta, "a process's win32k teardown");
        require(Subsystem::Fonts, "a process's win32k teardown");
        let owner = process.object().index;
        crate::win32k::queue::locked(|manager| manager.end_process(owner));
        crate::win32k::fonts::end_process(owner);
    }
    // Then its client id goes back (see `cid`), as Windows 2000 frees it after win32k's process
    // callout: the GDI table names an object's owner by the id, and none names this one any more,
    // so a process that takes the id next owns nothing of this one's. Its threads' ids go with
    // their objects' deletions: the main thread's, when a handle holds it past this point, comes
    // back after the process's (`manyproc`'s `reuse`).
    assert!(
        !crate::win32k::gdi::owns_any(process.id()),
        "a process's id goes back with no GDI object of its left"
    );
    process.give_back_id();
    audit_objects(process, quiescent);
    locked(&process.state, |state| state.torn_down = true);
    delete_if_unreferenced(process.object());
}
