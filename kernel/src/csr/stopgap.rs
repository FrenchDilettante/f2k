//! The server's step at a process's end ([`disconnect`]) and the stopgap wired into it and into
//! [`super::ConsoleServer::present`]: the screen given back to the console when the process that
//! set the graphics mode ends.
//!
//! **An accepted divergence from Windows 2000.** On Windows 2000 a display-mode change persists
//! after the program that made it ends, and the console stays visible because the console server
//! hosts it as a window. F2K's console is not a window and is not drawn once the graphics mode is
//! set ([`super::ConsoleServer::present`] drops every change then), and the mode set holds only
//! while it stays set ([`crate::hw::vbe`]) — so without this stopgap the interactive case (a
//! shell running FiSH) ends on a blank desktop with the shell alive and prompting underneath.
//! The stopgap restores the text mode when the mode-setting process ends while a console process
//! is still alive; in the boot configurations (FiSH as the boot's program) no console process
//! outlives FiSH, so nothing changes there. It holds until the console is a window that stays
//! visible in the graphics mode itself.

use super::consoles::Consoles;
#[cfg(target_arch = "x86")]
use crate::hal::{Hal, PLATFORM};
#[cfg(target_arch = "x86")]
use crate::level::Dispatch;
use crate::ob::ObjectId;

/// The server's step at a process's end (and at the deletion of one that never ran): it leaves its
/// console, and no control event nor the session's end reaches it from then on, as Windows 2000's
/// csrss takes a process off its console and forgets it when it ends. Its group leads nothing any
/// more (GenerateConsoleCtrlEvent refuses it). A console made for a program goes once no process
/// is attached to it: its input-wait event is released here, and the screen goes back to the
/// foreground console left. Twice is once.
///
/// The stopgap's restore is decided here, inside the server's level (the attachment is forgotten
/// first), and carried out after it is left, on the ending process's own thread at the passive
/// level the mode set runs at.
#[cfg(target_arch = "x86")]
pub fn disconnect(process: ObjectId) {
    // The restore condition asks whether a console process is still alive, and one the server
    // never heard of — the boot's first program — stands in no attachment map: the walk of the
    // processes still running comes first, at the passive level, as the foreground's settle walk
    // makes it ([`crate::process::foreground`]).
    let console_process_lives = console_process_lives(process);
    let (event, restore) = crate::level::raised::<Dispatch, _>(|dispatch| {
        let mut server = super::SERVER.get(dispatch);
        server.ctrl.disconnect(process);
        let event = server
            .consoles
            .forget(process)
            .and_then(|index| server.consoles.release_unused(index));
        let restore = text_mode_returns(&server.consoles, process, console_process_lives);
        server.present();
        (event, restore)
    });
    if restore {
        leave_text_mode();
    }
    crate::process::foreground::console_changed();
    if let Some(event) = event {
        crate::ob::release(event);
    }
}

/// Whether a process other than `ending` still runs with a console: the walk of the processes
/// still running (the listing's, [`crate::process::pool::listed`]), each asked the server's
/// console for it. A process the server never heard of shares the boot's console without standing
/// in its attachment map ([`Consoles::console_of`]), so the map alone would miss the boot's first
/// program still alive at the mode-setter's end.
#[cfg(target_arch = "x86")]
fn console_process_lives(ending: ObjectId) -> bool {
    crate::process::pool::listed()
        .any(|process| process.object() != ending && has_console(process.object()))
}

/// Whether the server answers a console for `process`: none for one attached to none, the boot's
/// console for one it never heard of.
#[cfg(target_arch = "x86")]
fn has_console(process: ObjectId) -> bool {
    crate::level::raised::<Dispatch, _>(|dispatch| {
        super::SERVER
            .get(dispatch)
            .consoles
            .console_of(process)
            .is_some()
    })
}

/// Whether the text mode comes back at `process`'s end: the graphics mode is set, `process` is
/// the process that set it, and a console process is still alive once `process`'s own attachment
/// is forgotten (the caller forgets first) — attached to a console, or running with one
/// (`console_process_lives`, walked before the server's level is raised).
#[cfg(target_arch = "x86")]
fn text_mode_returns(consoles: &Consoles, process: ObjectId, console_process_lives: bool) -> bool {
    returns(
        PLATFORM.graphics_mode_set(),
        crate::hw::vbe::mode_setter(),
        process,
        consoles.any_attached() || console_process_lives,
    )
}

/// The policy over its inputs, host-tested: the graphics mode is set, the ending process set it,
/// and a console process is still alive.
fn returns(
    graphics_set: bool,
    setter: Option<ObjectId>,
    process: ObjectId,
    console_left: bool,
) -> bool {
    graphics_set && setter == Some(process) && console_left
}

/// The restore itself, called after the server's level is left: the text mode back through
/// [`crate::hw::vbe::leave_graphics_mode`], loudly on failure (the console then stays as it was).
/// The trampoline switches address spaces itself, as the mode set does, so this runs on the
/// ending process's own thread, at the passive level the mode set runs at.
#[cfg(target_arch = "x86")]
fn leave_text_mode() {
    match crate::hw::vbe::leave_graphics_mode() {
        Ok(()) => crate::klog!(Debug, "csr", "csr: the text mode is restored"),
        Err(error) => crate::klog!(
            Debug,
            "csr",
            "csr: the text mode is not restored: {error:?}"
        ),
    }
}

/// Whether a look at the consoles repaints the foreground console's whole window: the shown
/// console changed, or the text mode came back after the graphics mode — the rows' damage dropped
/// while the graphics mode was set is gone, and only a whole repaint from the buffer shows what
/// was written meanwhile.
pub fn whole_window_repaint(
    shown: usize,
    foreground: usize,
    was_graphics: bool,
    graphics: bool,
) -> bool {
    shown != foreground || (was_graphics && !graphics)
}

#[cfg(test)]
mod tests {
    use super::super::consoles::BOOT;
    use super::*;
    use crate::ob::ObjectType;

    fn process(index: u16) -> ObjectId {
        ObjectId {
            kind: ObjectType::Process,
            index,
            generation: 0,
        }
    }

    /// The restore fires only at the setter's own end, only with the graphics mode set, and only
    /// while a console process is still alive.
    #[test]
    fn the_text_mode_returns_only_for_the_setter_while_a_console_process_lives() {
        let (fish, cmd) = (process(1), process(2));
        assert!(
            returns(true, Some(fish), fish, true),
            "the setter ends, cmd lives"
        );
        assert!(
            !returns(false, Some(fish), fish, true),
            "no graphics mode set"
        );
        assert!(
            !returns(true, Some(fish), cmd, true),
            "another process ends"
        );
        assert!(!returns(true, None, fish, true), "no setter recorded");
        assert!(
            !returns(true, Some(fish), fish, false),
            "no console process left (the boot configurations)"
        );
    }

    /// A look repaints the whole window when the shown console changed or the text mode came
    /// back; an ordinary look copies only the changed rows.
    #[test]
    fn the_whole_window_is_repainted_when_the_text_mode_returns() {
        assert!(
            whole_window_repaint(0, 0, true, false),
            "the text mode came back"
        );
        assert!(
            whole_window_repaint(0, 1, false, false),
            "the foreground changed"
        );
        assert!(
            !whole_window_repaint(0, 0, false, false),
            "an ordinary look"
        );
        assert!(
            !whole_window_repaint(0, 0, true, true),
            "still in the graphics mode"
        );
    }

    /// The attachment-map count the policy reads beside the walk of the running processes:
    /// processes attached to a console count, detached ones do not (an unheard-of one is not in
    /// the map at all — the walk covers it).
    #[test]
    fn only_attached_processes_count_as_console_processes() {
        // On the heap, copied from fresh ones in the image: the consoles are too large for a
        // test thread's stack (as [`super::consoles::tests`] puts it).
        static FRESH: Consoles = Consoles::new();
        let mut consoles = Box::<Consoles>::new_uninit();
        // SAFETY: a bitwise copy of the consoles (plain data, owning nothing), into the box's
        // room for them.
        let mut consoles = unsafe {
            core::ptr::copy_nonoverlapping(&FRESH, consoles.as_mut_ptr(), 1);
            consoles.assume_init()
        };
        assert!(!consoles.any_attached(), "none attached");
        assert!(
            consoles.attach(process(1), Some(BOOT)),
            "attached to the boot console"
        );
        assert!(consoles.any_attached(), "one attached to the boot console");
        assert!(consoles.attach(process(2), None), "a detached process");
        consoles.forget(process(1));
        assert!(!consoles.any_attached(), "only a detached process left");
    }
}
