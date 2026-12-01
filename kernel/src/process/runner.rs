//! The boot's programs, run one after another (or side by side, with the `concurrent` option).
//!
//! The user command line lists the programs to run (see [`crate::boot::cmdline::programs`]): one
//! command line, or several separated by ` ;; `; without one the boot runs exit0. Each runs as its
//! own process, in order: created, run to its end, torn down with the allocator audits re-run, then
//! the next, the way the corpus's capture script runs a fixture's sections one after another on
//! the real machine. Each process's start is announced on COM1 (`F2K: process 2 of 3: CORPUS\
//! runtime.exe env`), the line the test harness splits a boot's log on.
//!
//! A boot of one program reports in the one-process forms (`F2K: user process exited normally
//! ...`, `F2K: teardown audit: ...`). A boot of several numbers each process's lines and ends with
//! the summary (`F2K: process suite complete: ...`). The kernel's multi-process case lists exit0,
//! ret0, bare, bare, bare null-write, exit0: the first and last are the same fixture at the same
//! image base, so it can only pass with per-process directories; `bare`'s default run (its image
//! checks, 256 KiB of stack grown on demand) twice proves teardown returns frames re-zeroed; `bare
//! null-write` proves a user fault ends the process with its exception code (through kernel32's
//! BaseProcessStart frame), not the kernel.
//!
//! The runner is a loop the idle thread drives. Each process is created and entered as its main
//! thread — the ladder every boot uses — and runs on the scheduler to its exit or fault. Its last
//! thread's exit reports and switches to the idle thread, whose reap step tears the process down on
//! the boot stack and address space and hands the outcome here: the audit line, then the next
//! process, or the summary. An audit line waits for quiescence, when no process remains that has
//! not been torn down (only then can the free frames be held to the post-boot baseline); the next
//! process starts at that point too, so each line follows its own process's end. The perf trace
//! dump (the `perf-trace` feature) lands at the last quiescent point, before the boot's last line.
//!
//! A leg is finished when its whole process tree has ended: its process and every process descended
//! from it (a child it started, that child's own...), as the capture script's block ends only once
//! the program's descendants are done (a `_P_OVERLAY` child prints after its parent's end). The
//! runner holds that rule through quiescence: a leg's audit line, the next leg's start and the
//! summary all wait for the quiescent point, when no process at all remains, so a descendant that
//! outlives its leg's process — its lines, its end line — always lands before them, inside its
//! leg's part of the log, where the test harness takes a block's output up to the leg's audit line.
//!
//! Each process carries its leg, its index in the list, and everything it reports goes by that leg
//! — its end line, its audit line, its count in the summary — never by which
//! leg started last. A process with no leg, one another process started, reports its end as a
//! child (`F2K: child process 136 (spawn) exited normally (exit code=0)`, by its process id and its
//! image's name), with no audit line and no count of its own.
//!
//! With the kernel option `concurrent` (`... concurrent -- CORPUS\sched.exe sleep ;; hello`), the
//! legs run side by side instead: the runner loads every leg first, announcing each with its
//! start line as it is loaded, then readies every main thread, and the scheduler runs them all at
//! once. Every load is done before any thread is ready: a load runs on the idle thread, attached to
//! the loaded process, and a ready thread could preempt it. No reap starts a leg (every leg has
//! started); each leg's end line prints as it ends, its audit line at the next quiescent point,
//! and the summary once every leg is reaped. The program output of legs that overlap
//! interleaves on COM1, so the log is judged whole, not split by leg. A boot of more legs than
//! memory holds processes for at once stops at the first leg it has no room for: its start line,
//! then `F2K: process not created (status 0xc000009a)` (STATUS_INSUFFICIENT_RESOURCES), and the
//! boot halts, as on any leg that does not load (its file unread, its image rejected).
//!
//! With the kernel option `smss` the runner starts no leg: it starts the session manager instead
//! ([`super::smss`]), the boot's one user process, which never ends (its end stops the machine).
//! Every boot first writes the system values Windows 2000 writes at its start (SystemStartOptions,
//! SystemBootDevice).

use crate::level::{self, High, LevelCell};
use crate::process::exit::{self, AtQuiescence, Identity, ProcessEnd, Suite};
use crate::process::Process;

/// The program a boot without a user command line runs.
const DEFAULT_PROGRAM: &[u8] = b"exit0";

/// The runner's account of the boot's programs: how many there are, the legs started and reaped,
/// their outcomes, and what waits to be reported.
///
/// Its callers are the runner's start on the boot thread, the start of a leg and the idle thread's
/// reap step (the last two with interrupts masked, under the idle loop's mask), and an ending
/// process's report, which reads the leg count from a system service, masked too. No interrupt and
/// no DPC reaches it: the DPC a load guards against reaches the object directory, not this. It is
/// passive state, touched by one thread at a time, which a short lock would guard; but none of its
/// callers holds a passive token, and a short lock raises to the APC level, which would open
/// interrupts in the masked ones. So it lives at the high level, reached through the bridge: each
/// access masks interrupts for its own length, as its callers mostly have already, which keeps the
/// interrupt exposure as it was, and an access from inside another's borrow is refused.
static SUITE: LevelCell<High, Suite> = LevelCell::new(Suite::new());

/// Run `step` on the runner's account (see [`SUITE`]), through the bridge to the high level.
fn with_suite<R>(step: impl FnOnce(&mut Suite) -> R) -> R {
    level::raised::<High, _>(|high| step(&mut SUITE.get(high)))
}

/// Run the boot's programs: write the system values, record the allocator baseline, ready the
/// first program's main thread (every program's, with the `concurrent` option; smss's alone, with
/// the `smss` option), and enter the idle loop. Never returns.
pub fn run() -> ! {
    super::smss::write_system_values();
    let smss = super::smss::selected();
    if !smss {
        super::smss::initialize_registry_without_smss();
    }
    let legs = if smss { 0 } else { programs().count() as u32 };
    // The deferred audits' room, one of the boot's permanent allocations.
    let ledger = exit::ledger(legs);
    with_suite(|suite| suite.begin(legs, ledger));
    // The console's control thread, the kernel's worker that delivers its control events: its
    // stack is one of the boot's permanent allocations.
    crate::csr::start_control_thread();
    // win32k's raw input thread, which takes the keyboard's keystrokes to the windows while a GUI
    // program is in the foreground: a permanent allocation too. Part of win32k: a boot whose
    // `subsys=` left the window station out has no GUI program to give keys to (its win32k
    // services are refused), and no thread (the keyboard's hand-over to it checks). Started here,
    // at the boot, when the boot selected the window station, though the window station itself
    // waits for the first win32k service (a Demand row): Windows 2000's csrss starts the thread
    // at the session's start, whether or not a GUI program ever runs, and programs see it (the
    // System process's threads: the toolhelp fixture counts more than one, the console control
    // thread and this one). Nothing reaches it before the window station starts: its keystrokes
    // come only while a connected GUI program is in the foreground.
    if crate::boot::subsys::STATE.selected_set() & crate::boot::subsys::Subsystem::WinSta.bit() != 0
    {
        crate::win32k::input::start();
    }
    // The baseline for the per-process teardown audits: recorded once the boot's permanent
    // allocations are done, before the first process takes any frame.
    crate::process::record_allocator_baseline();
    // The loads run masked, as the reap step's do (the idle loop masks before each step): a load
    // creates objects in the object directory, which a DPC may reach too, and its disk waits open
    // interrupts only inside their halts.
    crate::pcr::pcr().mask_interrupts();
    use crate::boot::cmdline::{kernel_command_line, kernel_option};
    if smss {
        super::smss::start();
    } else if kernel_option(kernel_command_line(), b"concurrent") {
        start_every_leg(legs);
    } else {
        start_leg(1);
    }
    crate::sched::idle::idle_loop()
}

/// Who `process`'s end reports as, by its own leg: a suite's leg by its index and name, the lone
/// program of a boot of one (or of a boot the runner does not drive), or a child by its process id
/// and name.
/// `name` is the process's name, as the caller copied it out.
pub fn identity<'a>(process: &Process, name: &'a super::ProcessName) -> Identity<'a> {
    exit::identity(process.leg(), leg_count(), process.id(), name.as_str())
}

/// The reap step's landing point, on the idle thread after a process's teardown: audit the frame
/// database's structure and, for a leg (`leg`, none for a child), defer its audit line. At a
/// `quiescent` reap, compare the free frames with the post-boot baseline and report every deferred
/// line, counting each leg on a boot of several programs (see [`Suite`]); then ready the next leg —
/// or print the summary, after which the idle thread rests.
pub fn process_reaped(leg: Option<u32>, end: ProcessEnd, quiescent: bool) {
    let frames_audit_ok = crate::process::audit_structures();
    let frames = quiescent.then(crate::process::frames_against_baseline);
    with_suite(|suite| suite.reaped(leg, end, frames_audit_ok));
    let Some((available, baseline)) = frames else {
        return;
    };
    // On a boot of one program, before the audit line: the harness stops the boot on it, so the
    // dump must land first.
    #[cfg(feature = "perf-trace")]
    if leg_count() <= 1 {
        crate::perf::report();
    }
    let after = with_suite(|suite| {
        suite.settle(available, baseline, |report| {
            crate::klog!(Debug, "process", raw, "{report}");
        })
    });
    match after {
        AtQuiescence::Start(next) => start_leg(next),
        AtQuiescence::Summary(tally) => {
            // Before the summary line: the harness stops the boot on it.
            #[cfg(feature = "perf-trace")]
            crate::perf::report();
            crate::klog!(Debug, "process", raw, "{tally}");
        }
        AtQuiescence::Rest => {}
    }
}

/// The programs' command lines the boot runs: the user command line's list, else exit0 alone.
fn programs() -> impl Iterator<Item = &'static [u8]> {
    use crate::boot::cmdline::{kernel_command_line, programs, user_command_line};
    let listed = user_command_line(kernel_command_line())
        .filter(|line| programs(line).next().is_some())
        .unwrap_or(DEFAULT_PROGRAM);
    programs(listed)
}

/// Start leg `index`: load it, then ready its main thread; the idle loop's next pass switches to
/// it.
fn start_leg(index: u32) {
    let process = load_leg(index);
    crate::process::threads::ready_main_thread(process);
}

/// With the `concurrent` option, start all `legs` at once: load every leg, in order, then ready
/// every main thread, in the same order (see the module's documentation). Two passes, keeping
/// nothing between them: the second finds each leg's process among the listed ones by its leg
/// number (none of them runs yet, so none has ended). A leg that does not load — more legs than
/// memory holds processes for among the reasons — halts the boot, as any does.
fn start_every_leg(legs: u32) {
    for index in 1..=legs {
        load_leg(index);
    }
    for index in 1..=legs {
        let process = crate::process::pool::listed()
            .find(|process| process.leg() == Some(index))
            .expect("a loaded leg's process, listed until it runs");
        crate::process::threads::ready_main_thread(process);
    }
}

/// Announce leg `index` and load it: create its process — its program read off the boot volume, the
/// leg its own, its address space built attached to it — and plant its main thread's start. The
/// thread is not readied: nothing runs until the caller readies it, so another leg could be loaded
/// first. A leg that does not load — its file unread, its image rejected, its process refused — is
/// reported on COM1 and halts the boot.
fn load_leg(index: u32) -> &'static crate::process::Process {
    with_suite(|suite| suite.started(index));
    let command_line = programs()
        .nth(index as usize - 1)
        .expect("a leg the list holds");
    let legs = leg_count();
    crate::klog!(
        Debug,
        "process",
        "process {index} of {legs}: {}",
        core::str::from_utf8(command_line).unwrap_or("(not ASCII)")
    );
    let mut path = [0u8; crate::user::MAX_PATH];
    let (length, name) = crate::user::program_image(command_line, &mut path);
    let path = &path[..length];
    let (process, entry) = crate::exec::loader::load_path(path, name, command_line, Some(index))
        .unwrap_or_else(|error| {
            let status = error.status().0;
            crate::stop!(
                SESSION3_INITIALIZATION_FAILED,
                [status, 0, 0, 0],
                "loader",
                "{}",
                error.report(path)
            )
        });
    crate::process::threads::start_main_thread(
        process,
        crate::user::boot_thread_start(process, entry),
    );
    process
}

/// How many programs the boot runs: 0 before the runner starts (the fault-test boots never start
/// it).
fn leg_count() -> u32 {
    with_suite(|suite| suite.legs())
}
