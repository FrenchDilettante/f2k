//! msvcrt's stub routine: where a stubbed export's generated body goes (`spec`'s entries and the
//! bodies are generated from exports.toml), and where an implemented export's code goes on a path
//! it does not handle yet, with its own reason (see kernel32's `stub`, whose design this shares).
//!
//! The call is logged through ntdll's DbgPrint (the kernel writes it to COM1: `F2K: debug: stub
//! msvcrt.<Export>(<every argument>): <reason>`, see `rtl::stub`), a string argument read where the
//! probe finds it readable, then fails as the export fails: its failure value, the last error
//! ERROR_CALL_NOT_IMPLEMENTED. An export that returns nothing (`void`) has no failure to report:
//! it returns. An export that cannot fail (`never`) raises STATUS_NOT_IMPLEMENTED instead, through
//! kernel32's RaiseException (noncontinuable).

use core::ffi::CStr;

// STATUS_NOT_IMPLEMENTED: what a stub that cannot fail raises (noncontinuable).
use rtl::status::STATUS_NOT_IMPLEMENTED;
use rtl::stub::Entry;

use crate::imports::Probed;
use crate::kernel32;

/// msvcrt's imports, as the stub routine (`rtl::stub`'s) reaches them.
struct Imports;

impl rtl::stub::Imports for Imports {
    type Memory = Probed;

    const MEMORY: Probed = Probed;

    fn debug_print(line: &CStr) {
        kernel32::debug_print(line);
    }

    fn set_last_error(code: u32) {
        kernel32::set_last_error(code);
    }

    fn cannot_fail(_: &Entry) -> ! {
        kernel32::raise_noncontinuable(STATUS_NOT_IMPLEMENTED)
    }
}

/// Log the call to `entry` with `args` (one value per argument, in order) and `reason`, then fail
/// as `entry` fails.
///
/// # Safety
///
/// `args` are the caller's arguments, read as `entry`'s kinds say (a string's pointer is read
/// where its pages can be read).
pub unsafe fn stubbed(entry: &Entry, reason: &str, args: &[u64]) -> u32 {
    rtl::stub::stubbed::<Imports>(entry, reason, args)
}

/// Log the call to `entry` with `args` and `reason`, as [`stubbed`] does, without failing: for an
/// export that goes on past what it does not handle (one that cannot fail, its unhandled case
/// answered as best it can).
///
/// # Safety
///
/// As [`stubbed`]'s.
pub unsafe fn logged(entry: &Entry, reason: &str, args: &[u64]) {
    rtl::stub::unhandled::<Imports>(entry, reason, args);
}

#[cfg(test)]
mod tests {
    use crate::imports::host::{DEBUG_PRINTS, LAST_ERROR};

    /// The stub routine, as a stubbed export's generated body or a native's unhandled path reaches
    /// it: _popen's call logs its command and its mode, then answers its failure value (NULL) with
    /// the last error set.
    #[test]
    fn a_stub_logs_its_call_and_fails() {
        let (command, mode) = (b"dir\n\0", b"r\0");
        let args = [command.as_ptr() as u64, mode.as_ptr() as u64];
        // SAFETY: the arguments as _popen's kinds read them: NUL-terminated strings.
        let result = unsafe { super::stubbed(&crate::spec::_popen, "not yet implemented", &args) };
        assert_eq!(result, 0);
        assert_eq!(LAST_ERROR.with(|error| error.get()), 120);
        let printed = DEBUG_PRINTS.with(|prints| prints.borrow().clone());
        assert_eq!(
            printed,
            ["stub msvcrt._popen(command=\"dir\\x0A\", mode=\"r\"): not yet implemented\n"]
        );
    }
}
