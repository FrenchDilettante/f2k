//! The kernel's hand-off to the session manager: with the kernel option `smss`, the boot starts
//! `\WINNT\system32\smss.exe` as its one user process, as Windows 2000's phase 1 ends by starting
//! `\SystemRoot\System32\smss.exe` (smss.md §2.1, §4.2), instead of running the command line's
//! programs itself (`super::runner`). Without the option the kernel starts the boot's programs as
//! it always has: that stays a supported mode, the one the fixtures' minimal boots use.
//!
//! What smss sees is Windows 2000's: its command line the text `\SystemRoot\System32\smss.exe`
//! ([`COMMAND_LINE`]), its parent the System process, its environment Path (the system directory)
//! and SystemRoot alone (`crate::user::params::SESSION_MANAGER_ENVIRONMENT`), its base priority 11
//! ([`BASE_PRIORITY`]), its token a copy of the System process's: LocalSystem
//! (`crate::se::system`), which the processes it creates inherit. The kernel loads it through its
//! own loader (`exec::loader::load_path`), the boot's way of starting a program (smss.md D2): no
//! kernel-mode RtlCreateUserProcess. Its image path is the boot's programs' DOS path
//! (`C:\WINNT\system32\smss.exe`): `\SystemRoot` names nothing yet (smss.md N2).
//!
//! Before it starts, the kernel writes what Windows 2000's CmpSetSystemValues writes at every boot,
//! `Control\SystemStartOptions` and `Control\SystemBootDevice` ([`write_system_values`]): every
//! boot, with smss or without.
//!
//! The stops, as phase 1's:
//! - smss not started (its file missing or unread, its image refused, its process not made): 0x6F
//!   SESSION3_INITIALIZATION_FAILED, the status first;
//! - smss ended: 0x71 SESSION5_INITIALIZATION_FAILED, its exit status first. Windows 2000 waits 5
//!   seconds on smss's process and stops when it ended in them ([`EARLY_MS`]); what follows a later
//!   end is book question B2, and until it is answered F2K stops the same way, saying so on the
//!   stop screen's last line ([`ended_stop`]). The check runs at smss's reap.
//!
//! The kernel tells smss from any other process by the serial it records when it starts it
//! ([`is_session_manager`]): the subsystem registration service
//! ([`super::subsys`]'s register) refuses any caller that is not it.
//!
//! A boot without smss has the kernel make smss's NtInitializeRegistry call itself before its first
//! program ([`initialize_registry_without_smss`]), so a program finds it made (a second call
//! STATUS_ACCESS_DENIED), as every Windows 2000 program does.
//!
//! Windows 2000's 0x70 SESSION4 (the first thread not resumed) has no counterpart: the kernel's
//! start readies the main thread, which cannot fail.

use core::sync::atomic::{AtomicU32, Ordering};

use super::exit::ProcessEnd;
use super::Process;

/// The kernel option that starts smss instead of the boot's programs.
pub const OPTION: &[u8] = b"smss";

/// smss's image on the boot volume: `\SystemRoot\System32\smss.exe`, the system root `C:\WINNT`.
pub const IMAGE: &[u8] = b"WINNT\\system32\\smss.exe";

/// smss's process name.
#[cfg(target_arch = "x86")]
const NAME: &str = "smss";

/// smss's command line, Windows 2000's: the image's path under the system root, as text.
pub const COMMAND_LINE: &[u8] = b"\\SystemRoot\\System32\\smss.exe";

/// smss's base priority, Windows 2000's (sminfo's prediction: 11).
pub const BASE_PRIORITY: i8 = 11;

/// How long after its start an end of smss is phase 1's SESSION5 (Windows 2000's 5-second wait on
/// its process), in milliseconds.
pub const EARLY_MS: u32 = 5000;

/// The ARC name of the boot partition, `SystemBootDevice`'s value: the first partition of the
/// first disk, as the loader names a BIOS boot disk.
pub const BOOT_DEVICE: &[u8] = b"multi(0)disk(0)rdisk(0)partition(1)";

/// One past smss's process serial (its place in the order of creation, which no other process
/// shares: the first process's is 0), once it is started; zero before. The addition wraps, so a
/// serial of u32::MAX records zero — which names no process, on both the store and the compare.
static SERIAL: AtomicU32 = AtomicU32::new(0);

/// The interrupt time at smss's start, in milliseconds (wrapping).
#[cfg(target_arch = "x86")]
static STARTED_MS: AtomicU32 = AtomicU32::new(0);

/// Whether the boot starts smss: the kernel option [`OPTION`].
#[cfg(target_arch = "x86")]
pub fn selected() -> bool {
    use crate::boot::cmdline::{kernel_command_line, kernel_option};
    kernel_option(kernel_command_line(), OPTION)
}

/// Write the system values Windows 2000's CmpSetSystemValues writes at every boot:
/// `SystemStartOptions`, the whole kernel command line (F2K's options and its ` -- ` part), and
/// `SystemBootDevice`, [`BOOT_DEVICE`] (see `crate::cm`'s seed).
///
/// # Panics
///
/// The registry has no room for them, at the boot.
#[cfg(target_arch = "x86")]
pub fn write_system_values() {
    let options = crate::boot::cmdline::kernel_command_line();
    crate::cm::storing(|registry| registry.set_system_values(options, BOOT_DEVICE))
        .expect("the registry holds the system values");
}

/// smss's NtInitializeRegistry(REG_INIT_BOOT_SM), made by the kernel for a boot that starts its
/// programs itself (see the module notes).
///
/// # Panics
///
/// The call was made already: the boot makes it once, before any program.
#[cfg(target_arch = "x86")]
pub fn initialize_registry_without_smss() {
    crate::cm::initialize_registry(crate::cm::REG_INIT_BOOT_SM)
        .expect("the registry's initialization, once, before the first program");
}

/// Start smss: load its image, give it its environment, its parent and its base priority, and
/// ready its main thread; the idle loop's next pass switches to it. A load that fails stops the
/// machine with SESSION3_INITIALIZATION_FAILED. Runs where the runner starts a leg: masked, on the
/// boot thread.
#[cfg(target_arch = "x86")]
pub fn start() {
    crate::klog!(
        Debug,
        "process",
        "session manager: {}",
        core::str::from_utf8(COMMAND_LINE).unwrap_or("smss")
    );
    let (process, entry) = crate::exec::loader::load_path(IMAGE, NAME, COMMAND_LINE, None)
        .unwrap_or_else(|error| {
            let status = error.status().0;
            crate::stop!(
                SESSION3_INITIALIZATION_FAILED,
                [status, 0, 0, 0],
                "process",
                "session manager not started: {}",
                error.report(IMAGE)
            )
        });
    {
        let _attached = process.attach();
        crate::user::params::replace_environment(&crate::user::params::SESSION_MANAGER_ENVIRONMENT);
    }
    process.adopt_by_system();
    // The System process's token, copied (PspInitializeProcessSecurity's): smss runs as SYSTEM.
    let token = crate::se::system::system_token().subprocess(process.object());
    if crate::ob::locked(|directory| directory.give_process_token(process.object(), token))
        .is_none()
    {
        crate::stop!(
            SESSION3_INITIALIZATION_FAILED,
            [crate::status::STATUS_INSUFFICIENT_RESOURCES.0, 0, 0, 0],
            "process",
            "session manager not started: no token"
        )
    }
    process.set_priority_by_class(false, Some(BASE_PRIORITY));
    SERIAL.store(process.serial().wrapping_add(1), Ordering::Relaxed);
    STARTED_MS.store(now_ms(), Ordering::Relaxed);
    super::threads::start_main_thread(process, crate::user::boot_thread_start(process, entry));
    super::threads::ready_main_thread(process);
}

/// The interrupt time in milliseconds (wrapping).
#[cfg(target_arch = "x86")]
fn now_ms() -> u32 {
    (crate::interrupt::clock::interrupt_time() / 10_000) as u32
}

/// Whether `process` is the boot's session-manager process: the one `start` started and whose
/// serial it recorded. Before the start (nothing recorded) no process is it. This is how the
/// kernel tells smss from any other process — the runner starts it, and nothing else is it.
pub fn is_session_manager(process: &Process) -> bool {
    is_session_manager_serial(process.serial(), SERIAL.load(Ordering::Relaxed))
}

/// The predicate behind [`is_session_manager`]: whether the process of serial `serial` is the one
/// the recorded serial `recorded` names — one past the process's, added with wrapping on both the
/// store and this compare, so they agree at the wrap; zero records no process.
pub fn is_session_manager_serial(serial: u32, recorded: u32) -> bool {
    recorded != 0 && recorded == serial.wrapping_add(1)
}

/// The host tests' way to record a session-manager serial: the target's `start` records it (as one
/// past the process's serial).
#[cfg(test)]
pub fn set_recorded_serial_for_test(recorded: u32) {
    SERIAL.store(recorded, Ordering::Relaxed);
}

/// At a process's reap: when `process` is smss, it ended (`end`), and the machine stops with
/// SESSION5_INITIALIZATION_FAILED ([`ended_stop`]).
#[cfg(target_arch = "x86")]
pub fn reaped(process: &super::Process, end: ProcessEnd) {
    if !is_session_manager(process) {
        return;
    }
    let elapsed = now_ms().wrapping_sub(STARTED_MS.load(Ordering::Relaxed));
    let (status, late) = ended_stop(end, elapsed);
    crate::stop!(
        SESSION5_INITIALIZATION_FAILED,
        [status, 0, 0, 0],
        "process",
        "session manager ended (status {status:#010x}) after {elapsed} ms{}",
        if late {
            ", past phase 1's 5 s wait: F2K stops all the same"
        } else {
            ""
        }
    )
}

/// The stop for smss's end `end`, `elapsed` milliseconds after its start: SESSION5's first
/// parameter (the exit status), and whether the end came after phase 1's wait ([`EARLY_MS`]),
/// which Windows 2000 may not stop for (book B2).
pub fn ended_stop(end: ProcessEnd, elapsed: u32) -> (u32, bool) {
    (end.exit_status(), elapsed >= EARLY_MS)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An end in the first 5 seconds is phase 1's SESSION5; a later one stops too, marked late;
    /// the first parameter is the exit status, a fault's exception code.
    #[test]
    fn an_end_of_smss_stops_with_its_status() {
        assert_eq!(ended_stop(ProcessEnd::Exited(0x2A), 120), (0x2A, false));
        assert_eq!(ended_stop(ProcessEnd::Exited(0), EARLY_MS - 1), (0, false));
        assert_eq!(ended_stop(ProcessEnd::Exited(1), EARLY_MS), (1, true));
    }

    /// The command line is Windows 2000's, and the image is its path on the boot volume.
    #[test]
    fn the_command_line_names_the_image_under_the_system_root() {
        assert_eq!(COMMAND_LINE, b"\\SystemRoot\\System32\\smss.exe");
        let image = core::str::from_utf8(IMAGE).unwrap().to_ascii_lowercase();
        let named = core::str::from_utf8(COMMAND_LINE)
            .unwrap()
            .to_ascii_lowercase()
            .replace("\\systemroot", "winnt");
        assert_eq!(image, named.trim_start_matches('\\'));
    }

    /// The session-manager predicate: the recorded serial (one past the process's, added with
    /// wrapping, as the store does) names the process; before the start (zero) it names none, and
    /// no other serial is it — including at the wrap, where u32::MAX records zero and names no
    /// process on both sides.
    #[test]
    fn the_recorded_serial_names_the_session_manager() {
        assert!(is_session_manager_serial(0, 1));
        assert!(is_session_manager_serial(41, 42));
        assert!(
            !is_session_manager_serial(0, 0),
            "nothing recorded: no process"
        );
        assert!(!is_session_manager_serial(0, 2), "another process's serial");
        assert!(!is_session_manager_serial(41, 0));
        // The wrap: the store and the compare agree — serial u32::MAX records 0, which is no
        // process, not serial 0's.
        assert_eq!(u32::MAX.wrapping_add(1), 0);
        assert!(!is_session_manager_serial(
            u32::MAX,
            u32::MAX.wrapping_add(1)
        ));
        assert!(!is_session_manager_serial(0, u32::MAX.wrapping_add(1)));
    }
}
