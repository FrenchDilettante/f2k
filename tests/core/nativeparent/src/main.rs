//! nativeparent.exe: a native program (ntdll alone, on the native runtime) that makes a thread of
//! its own with RtlCreateUserThread and a native child with RtlCreateUserProcess, as smss makes
//! csrss and winlogon: its own image again, its command line ending in ` child`. It reports on the
//! debugger's channel what each did, and ends with [`PARENT_STATUS`].
//!
//! - The thread: made suspended, resumed (its suspend count was 1), waited for; it stores its
//!   parameter and ends with [`THREAD_STATUS`].
//! - The child: made from the image's NT path (`\??\` and the parent's own image path), suspended
//!   (its suspend count was 1), its image a native one, resumed, waited for; its exit status is
//!   [`CHILD_STATUS`]. The child itself reports its command line, its image path and the
//!   environment's SystemRoot, which the parent's parameters and environment gave it.

#![no_std]
#![no_main]

use core::sync::atomic::{AtomicU32, Ordering};

use native::{debug, Startup, Status, Wait, Wide, WideBuf};

native::entry!(main);

/// The statuses the parent, the child and the thread end with: values no failure path gives.
const PARENT_STATUS: Status = 0x2A;
const CHILD_STATUS: Status = 0x2B;
const THREAD_STATUS: Status = 0x2C;
/// What the parent gives its thread.
const THREAD_PARAMETER: u32 = 0x1234;
/// The child's argument.
const CHILD_ARGUMENT: &str = " child";
/// How long the parent waits for its thread and its child, in milliseconds.
const TIMEOUT: Option<u32> = Some(5000);
/// IMAGE_SUBSYSTEM_NATIVE.
const SUBSYSTEM_NATIVE: u32 = 1;

/// The parameter the thread saw (zero until it runs).
static SEEN: AtomicU32 = AtomicU32::new(0);

fn main(startup: &mut Startup) -> Status {
    if is_child(startup.command_line()) {
        child(startup)
    } else {
        parent(startup)
    }
}

/// Whether the command line is the child's: it ends in [`CHILD_ARGUMENT`].
fn is_child(command_line: &[u16]) -> bool {
    let suffix = CHILD_ARGUMENT.encode_utf16();
    command_line.len() >= CHILD_ARGUMENT.len()
        && command_line[command_line.len() - CHILD_ARGUMENT.len()..]
            .iter()
            .copied()
            .eq(suffix)
}

/// "yes" or "no".
fn answer(flag: bool) -> &'static str {
    if flag {
        "yes"
    } else {
        "no"
    }
}

/// The child's part: its reports, then [`CHILD_STATUS`].
fn child(startup: &Startup) -> Status {
    debug!(
        "nativeparent child: command line: {}\n",
        Wide(startup.command_line())
    );
    debug!(
        "nativeparent child: image path: {}\n",
        Wide(startup.image_path())
    );
    debug!(
        "nativeparent child: SystemRoot: {}\n",
        Wide(startup.variable("SystemRoot").unwrap_or(&[]))
    );
    CHILD_STATUS
}

/// The thread's start: its parameter kept, then its end with [`THREAD_STATUS`].
extern "system" fn thread_start(parameter: u32) -> ! {
    SEEN.store(parameter, Ordering::Release);
    native::exit_thread(THREAD_STATUS)
}

/// The parent's part: the thread, then the child, then [`PARENT_STATUS`]; a failed call's status
/// is reported and ends the parent with it.
fn parent(startup: &Startup) -> Status {
    if let Err(status) = run_thread() {
        debug!("nativeparent: thread failed: {status:#x}\n");
        return status;
    }
    if let Err(status) = run_child(startup) {
        debug!("nativeparent: child failed: {status:#x}\n");
        return status;
    }
    PARENT_STATUS
}

/// A wait's outcome as a status: a timeout is STATUS_TIMEOUT.
fn waited(wait: Result<Wait, Status>) -> Result<(), Status> {
    match wait? {
        Wait::Signaled => Ok(()),
        Wait::TimedOut => Err(native::STATUS_TIMEOUT),
    }
}

fn run_thread() -> Result<(), Status> {
    let thread = native::create_thread(thread_start, THREAD_PARAMETER, true)?;
    debug!(
        "nativeparent: thread suspend count before resume: {}\n",
        thread.resume()?
    );
    waited(thread.wait(TIMEOUT))?;
    debug!(
        "nativeparent: thread saw its parameter: {}\n",
        answer(SEEN.load(Ordering::Acquire) == THREAD_PARAMETER)
    );
    debug!(
        "nativeparent: thread exit status: {:#x}\n",
        thread.exit_status()?
    );
    Ok(())
}

fn run_child(startup: &Startup) -> Result<(), Status> {
    let too_long = |_| native::STATUS_NAME_TOO_LONG;
    let mut image = WideBuf::<300>::of("\\??\\").map_err(too_long)?;
    image.push_units(startup.image_path()).map_err(too_long)?;
    let mut command_line = WideBuf::<64>::of("nativeparent.exe").map_err(too_long)?;
    command_line.push_str(CHILD_ARGUMENT).map_err(too_long)?;
    let process = native::create_process(image.units(), command_line.units())?;
    debug!(
        "nativeparent: child image subsystem native: {}\n",
        answer(process.image.subsystem == SUBSYSTEM_NATIVE)
    );
    debug!(
        "nativeparent: child client id given: {}\n",
        answer(process.client_id.process != 0 && process.client_id.thread != 0)
    );
    debug!(
        "nativeparent: child suspend count before resume: {}\n",
        process.resume()?
    );
    waited(process.wait(TIMEOUT))?;
    debug!(
        "nativeparent: child exit status: {:#x}\n",
        process.exit_status()?
    );
    Ok(())
}
