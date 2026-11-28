//! The teardown's audits: the object audit and leak sweep, and the free frames against the
//! post-boot baseline.

use super::{cid, Process};

/// The object audit. With its handles closed, its waits returned and its threads ended, the
/// process holds no object any more: what only it held is gone, and its threads' records start
/// over. An object still live may be another process's too, so the leak sweep waits for a
/// `quiescent` reap: with no process left, no object is left either — nor any open-file record or
/// pipe instance. One that is would be a reference leak: it is reported, and swept all the same (a
/// leaked section's frames given back; the file records are forgotten whole; a pipe's rings go
/// back to the pool).
#[cfg(target_arch = "x86")]
pub(super) fn audit_objects(process: &Process, quiescent: bool) {
    crate::ob::locked(|directory| directory.process_ended(process.sched_ptr()));
    if !quiescent {
        return;
    }
    // With no process left, the console has none attached: its input-wait event goes with it.
    crate::csr::release_input_event();
    // The images cached for their next run are no leak: they stay, their file objects and file
    // records with them, for the next process to map without reading them again — unless a leak
    // holds one's file too, which purges the cache for the sweep to find it.
    crate::nt::section::settle_image_cache();
    // The sweep, one leak at a time: a leaked section's frames are given back between the steps,
    // outside the directory's lock (the file records are forgotten whole after).
    let mut leaked = 0;
    while let Some(leak) = crate::ob::locked(crate::ob::Directory::sweep_next) {
        leaked += 1;
        if let Some(crate::ob::Followup::Section { frames, parked, .. }) = leak.followup {
            crate::nt::section::release_frames(frames, parked);
        }
    }
    crate::ob::locked(crate::ob::Directory::sweep_end);
    leaked += crate::ob::locked(|directory| {
        crate::fs::file::with_records(|records| {
            records.clear(|record| directory.caches_record(record))
        })
    });
    leaked += crate::fs::pipes::sweep();
    // A window or window class of a process is one its end left behind (they are counted, not
    // swept: the window manager's records hold no frames).
    leaked += crate::win32k::window::locked(|manager| manager.process_records());
    // So is a GDI table entry: every process's were freed at its end.
    leaked += crate::win32k::gdi::live() as usize;
    // And a client id naming an object: a process's goes at teardown, a thread's with its object.
    leaked += cid::objects();
    if leaked != 0 {
        crate::klog!(
            Debug,
            "process",
            "object audit FAILED: {leaked} objects or file records outlived their process"
        );
    }
}

/// The post-boot free-frame count: the baseline the teardown audits compare against at
/// quiescence. Recorded once the boot's own permanent allocations are done, before the first
/// process starts.
#[cfg(target_arch = "x86")]
static BASELINE_FRAMES: crate::sync::InitOnce<u32> = crate::sync::InitOnce::new();

/// The free frames as the teardown audits count them: the frame database's, with the page tables
/// made on demand for the nonpaged pool and the kernel stacks (kept once made, see
/// [`crate::mem::ktables`]), the frames the slot pools' chunks and directory pages hold — permanent
/// allocations kept at their peak, which no process's end gives back: the process records among
/// them (see [`super::pool`] and [`crate::slots::chunk_frames`]) — the registry's storage's, which
/// outlive the process that made them (see [`crate::cm`]), the image cache's frame tables, which
/// outlive quiescence (the pages they name wait on Standby, counted available: see
/// [`crate::ob::Directory::cached_frames`]), and the boot's fonts', loaded for the system's life at
/// the first win32k service, which may come after the baseline (see
/// [`crate::win32k::fonts::boot_frames`]).
#[cfg(target_arch = "x86")]
fn audited_frames() -> u32 {
    crate::mem::bootmem::with_frame_db(|db| db.available())
        + crate::mem::paging::kernel_table_frames()
        + crate::slots::chunk_frames()
        + crate::cm::held_frames()
        + crate::ob::locked(|directory| directory.cached_frames())
        + crate::win32k::fonts::boot_frames()
}

/// Record the allocator baseline (`available()` at the call site).
///
/// # Panics
///
/// The baseline is recorded already: the boot records it once.
#[cfg(target_arch = "x86")]
pub fn record_allocator_baseline() {
    BASELINE_FRAMES.set(audited_frames());
}

/// The frame database's structure audit, valid at any time and run at every reap: true, or a stop.
#[cfg(target_arch = "x86")]
pub fn audit_structures() -> bool {
    crate::mem::bootmem::with_frame_db(|db| crate::bugcheck::frames_hold(db.audit()))
}

/// The free frames now and at the post-boot baseline, the process records' counted with them (see
/// [`audited_frames`]): equal at quiescence, when no process holds a frame (see
/// [`super::exit::DeferredAudits`]).
///
/// # Panics
///
/// The baseline is not recorded yet: it is, before the first process starts.
#[cfg(target_arch = "x86")]
pub fn frames_against_baseline() -> (u32, u32) {
    let baseline = *BASELINE_FRAMES.get();
    (audited_frames(), baseline)
}
