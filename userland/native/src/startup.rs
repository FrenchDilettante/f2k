//! What a native program starts with: the PEB, its entry point's argument (Windows 2000's
//! NtProcessStartup gets it so), and through it the process parameters' image path, command line
//! and environment. ntdll's LdrInitializeThunk has normalized the block before the entry point
//! runs (its strings' buffers are addresses), and nothing changes the image path or the command
//! line after the process's creation; the environment changes only through the program's own
//! calls, [`Startup::set_variable`], which takes the startup mutably: no slice read of the block
//! (which a set may move) outlives it.

use crate::sys::{self, Status};

/// The PEB's ProcessParameters, and the block's ImagePathName, CommandLine and Environment (NT 5.0,
/// x86).
const PEB_PROCESS_PARAMETERS: u32 = 0x10;
const IMAGE_PATH_NAME: u32 = 0x38;
const COMMAND_LINE: u32 = 0x40;
const ENVIRONMENT: u32 = 0x48;

/// The most units an environment block is read for: past them, the block is cut (a block of
/// Windows 2000's is at most 32 KiB of variables).
const ENVIRONMENT_UNITS: usize = 0x8000;

/// The program's start: the PEB its entry point was given.
pub struct Startup {
    peb: u32,
}

impl Startup {
    /// The process parameters block's address.
    fn parameters(&self) -> u32 {
        let at = (self.peb + PEB_PROCESS_PARAMETERS) as *const u32;
        // SAFETY: the process's own PEB, mapped for its whole life (the entry point's argument).
        unsafe { at.read() }
    }

    /// The units of the block's counted string at `offset`.
    fn string(&self, offset: u32) -> &[u16] {
        let at = self.parameters() + offset;
        // SAFETY: a normalized block's UNICODE_STRING (see the module notes): its Length first.
        let length = unsafe { (at as *const u16).read() };
        // SAFETY: as above: its buffer's address two dwords on.
        let buffer = unsafe { ((at + 4) as *const *const u16).read() };
        if buffer.is_null() {
            return &[];
        }
        // SAFETY: the string's buffer holds its Length, unchanged for the process's life.
        unsafe { core::slice::from_raw_parts(buffer, usize::from(length) / 2) }
    }

    /// The program's image path, as its creator gave it.
    pub fn image_path(&self) -> &[u16] {
        self.string(IMAGE_PATH_NAME)
    }

    /// The program's command line.
    pub fn command_line(&self) -> &[u16] {
        self.string(COMMAND_LINE)
    }

    /// The environment block, up to its final empty string (included).
    pub fn environment(&self) -> &[u16] {
        let at = (self.parameters() + ENVIRONMENT) as *const *const u16;
        // SAFETY: the block's Environment field.
        let block = unsafe { at.read() };
        if block.is_null() {
            return &[];
        }
        let mut length = 0;
        let mut previous = 1u16;
        while length < ENVIRONMENT_UNITS {
            // SAFETY: a unit of the environment block, read up to its final empty string.
            let unit = unsafe { block.wrapping_add(length).read() };
            length += 1;
            if unit == 0 && previous == 0 {
                break;
            }
            previous = unit;
        }
        // SAFETY: the units just read, unchanged meanwhile (see the module notes).
        unsafe { core::slice::from_raw_parts(block, length) }
    }

    /// The value of the environment variable `name`, any case; none when unset.
    pub fn variable(&self, name: &str) -> Option<&[u16]> {
        crate::text::variable(self.environment(), name)
    }

    /// The environment variable `name` set to `value` (RtlSetEnvironmentVariable on the process's
    /// own block).
    pub fn set_variable(&mut self, name: &[u16], value: &[u16]) -> Result<(), Status> {
        crate::system::set_variable(name, value)
    }

    /// `source`'s `%NAME%` references expanded through the process's environment
    /// (RtlExpandEnvironmentStrings_U) into `out`: the expansion's units.
    pub fn expand<'o>(&self, source: &[u16], out: &'o mut [u16]) -> Result<&'o [u16], Status> {
        crate::system::expand(source, out)
    }
}

/// The program's start, from its entry point ([`crate::entry!`]): `main` runs with the
/// [`Startup`], its own, then the process ends with the status it returns.
///
/// # Safety
///
/// `peb` is the process's PEB, as the entry point is given it.
#[doc(hidden)]
pub unsafe fn start(peb: u32, main: fn(&mut Startup) -> Status) -> ! {
    let mut startup = Startup { peb };
    sys::terminate_process(main(&mut startup))
}
