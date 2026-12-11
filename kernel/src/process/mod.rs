//! The process object: every piece of per-process state in one place.
//!
//! A process owns its page directory (created per process, sharing the kernel's kernel half) and
//! its address space's regions ([`crate::mem::vm::AddressSpace`], the only writer of its user
//! entries); its heaps are its own user memory, ntdll's. The image, stack, TEB and parameters pages
//! are mapped fresh each run into the process's directory, each inside a region the loader seeds
//! first, so they are per-process by construction.
//!
//! A boot's program starts with its main thread ([`Process::start`]); a process another process
//! creates (NtCreateProcess) starts with none ([`Process::create`]), and its first thread, created
//! later by its creator, is its main thread. Until then nothing ends it: a termination only closes
//! it to new threads, and as on Windows 2000 it neither signals nor takes an exit code. It goes
//! when its object's last reference beside its own does, deleted on the calling thread
//! ([`delete_if_unreferenced`]).
//!
//! The per-thread state split: the ring-0 gate stack (the thread's kernel stack, what the TSS
//! `esp0` points into) is per-thread, a slot of the kernel stack region numbered system-wide and
//! mapped in every address space ([`crate::mem::kstacks`]), each slot's frames recorded by their
//! owning thread. The thread records themselves are the object manager's ([`crate::ob`]), taken
//! from its whole pool; the process numbers its own threads ([`ordinals`]), which places their TEB
//! pages. The scheduling record is pinned with the process record, so a thread's address-space
//! pointer (its owner's record, or the one it attached to) resolves the directory base the context
//! switch loads.
//!
//! Kernel code builds or reads a process's address space from outside its threads by attaching to
//! it ([`Process::attach`], see [`crate::sched::attach`]): the loader, on the idle thread, builds a
//! new process's that way. The teardown does not attach: it reads the dead directory through the
//! scratch window, on the boot address space.
//!
//! A process runs on its threads until its last thread ends — the process's end, which its waiters
//! observe at once — and the idle thread tears it down later. The end and the teardown touch only
//! what the process owns — its handles, its views, its address space, its threads' records — so
//! another process may live on through them. The system-wide checks (the leak sweep over every
//! object pool and the open-file records, the free frames against the post-boot baseline) wait for
//! quiescence: the reap after which no process remains that has not been torn down. The boot's
//! runner starts each program once the last is reaped, so every reap is quiescent then; under the
//! kernel option `concurrent`, only the last one is.
//!
//! The end of a process, in the platform's order:
//!
//! 1. every other thread is terminated (the exit service's and a fault's end): each takes an exit
//!    APC and runs its own exit at its next window — a thread inside a critical region at the
//!    region's end — and the last of the process's threads to exit runs the steps that follow;
//! 2. every handle closes, as CloseHandle would — the objects go with their last references; then
//!    its views are unmapped, each section or image segment losing the view's reference (Windows
//!    2000's MmCleanProcessAddressSpace: an image's file is closed once nothing maps it);
//! 3. the last thread's object signals, then the process object with the exit code: their waiters
//!    wake, and the switch away from the last thread may select one of them;
//! 4. the last thread's gate stack goes, the process's windows and window classes go, and the
//!    object audit runs;
//! 5. the process is deleted with its object's last reference beside its own (Windows 2000's
//!    process deletion): its whole address space goes — every frame, whatever a service of another
//!    process committed in it after its end included — then the object and the record.
//!
//! Steps 1 to 3 run on the last thread, in [`threads`]: by its switch away the process has ended
//! for everyone who can observe it, however long the reap waits for the processor. Step 4 runs on
//! the idle thread's reap, in [`reap`], and step 5 there too when nothing else holds the object —
//! otherwise on the thread that drops the last handle or reference to it; the teardown audit
//! follows the reap. Their checks over the whole system, and the audit lines, wait for quiescence,
//! when no handle to an ended process is left. What the reap does can't run on the dying thread:
//! its gate stack is the one it runs on, and its directory and page tables the ones it runs on.
//!
//! The records live in the process pool ([`pool`]), which also answers which process is current:
//! kernel state (like CR3 and the TSS), not per-process state. Everything per-process lives inside
//! the [`Process`] record — each part behind what guards it (see [`Process`]) — or in the shared
//! databases, at the process's index: its waitable and exit status in the dispatcher's, its thread
//! ordinals with its object in the directory, its objects reached through its handles, and its
//! threads' records through its thread list.

/// The end of a thread and of its process, as decisions: the exit routing, the report lines,
/// the suite's leg order and tally.
pub mod exit;

/// The boot's programs, run one after another.
#[cfg(target_arch = "x86")]
pub mod runner;

/// The kernel's hand-off to the session manager, smss.exe (the kernel option `smss`).
pub mod smss;

/// The subsystem seam: a user process registered as a subsystem, and the reap path's stop when one
/// ends.
pub mod subsys;

/// The process pool and the current process.
pub mod pool;

/// The client-id table: the process and thread ids (PspCidTable).
pub mod cid;
pub use cid::{CLIENT_ID_STEP, FIRST_CLIENT_ID, SYSTEM_PROCESS_ID};

/// The reap step's signal, and the wait for the ended processes' teardowns.
#[cfg(target_arch = "x86")]
pub mod teardowns;

/// The process's thread ordinals: which thread holds which TEB page.
pub mod ordinals;

/// Who a process is, behind the process lock.
mod identity;

/// A process record written in place, at its final address in the pool.
#[cfg(target_arch = "x86")]
mod record;

/// The foreground process and its stretched quantum (Windows 2000's priority separation).
pub mod foreground;

#[cfg(target_arch = "x86")]
pub use pool::{current, queue_reap, reap_pending};

/// The smoke-subset thread surface: child-thread creation, the thread records, the thread-exit
/// path.
#[cfg(target_arch = "x86")]
pub mod threads;

/// The process record (EPROCESS): its parts and their locks, and its end state.
mod eprocess;
pub use eprocess::{Process, NORMAL_PRIORITY_CLASS};

/// A process's name: its image's stem and file name.
mod name;
pub use name::{ProcessName, NAME_ROOM};

/// The process's handle table: inserts, closes, inheritance and the exit's release.
mod handles;

/// A process's creation (PspCreateProcess) and its main thread.
#[cfg(target_arch = "x86")]
mod create;

/// The attach to a process's address space, and the unmapping of its views.
#[cfg(target_arch = "x86")]
mod space;

/// A process's deletion with its object: its whole address space released.
mod delete;
#[cfg(target_arch = "x86")]
pub use delete::delete_if_unreferenced;

/// The idle thread's reap step and an ended process's teardown.
#[cfg(target_arch = "x86")]
mod reaper;
#[cfg(target_arch = "x86")]
pub use reaper::reap;

/// The teardown's audits: the object audit, and the free frames against the post-boot baseline.
#[cfg(target_arch = "x86")]
mod audit;
#[cfg(target_arch = "x86")]
pub use audit::{audit_structures, frames_against_baseline, record_allocator_baseline};
