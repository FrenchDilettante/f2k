//! Fonts: the font files a program loads, the font objects they make, GetObject of one, what a
//! DC's font answers, and the enumeration of the faces loaded, each over its win32k service
//! ([`imports`]); the kernel's fonts module (kernel/src/win32k/fonts) does the work. The narrow
//! forms convert their strings in the ANSI code page, as the text calls do.
//!
//! The group: [`load`] (AddFontResource and RemoveFontResource, the file looked for in the Fonts
//! directory first), [`create`] (CreateFont and CreateFontIndirect), [`object`] (GetObjectW and
//! GetObjectA), [`query`] (what a DC's font answers: its face name, outline metrics, widths, data
//! and glyphs) and [`enumerate`] (EnumFontFamiliesEx and EnumFontFamilies). A font file's name is
//! resolved here, before the kernel sees it, through kernel32's SearchPathW as Windows 2000's
//! gdi32 imports it: a bare file name is looked for in the system's Fonts directory first, then
//! along the search path (the current directory on it); a name with a path along the search path
//! alone. The file found is opened for reading through ntdll and its handle handed to the kernel,
//! which reads the file and keeps its bytes; the handle is closed before the call returns. The
//! capture of Windows 2000 shows the look in the Fonts directory: every load and removal of the
//! fixture's file, which is not there, leaves ERROR_FILE_NOT_FOUND as the last error, whether it
//! succeeds or not (an assumption: the look is how the capture's last error comes about).

use rtl::edge::{In, InStr, InWStr, OutBuf};
use rtl::gdi::*;
use rtl::pod::Pod;

use crate::imports::{self, Caller, OpenFile};
use crate::{answered, failed, stub, ERROR_INVALID_PARAMETER};

/// NtGdiEnumFontChunk's flag for EnumFontFamilies' enumeration: each face once.
const ENUM_FAMILIES: u32 = 1;

/// An enumeration's callback, as EnumFontFamilies and EnumFontFamiliesEx take it: the face's
/// ENUMLOGFONT(EX), its NEWTEXTMETRIC(EX), its FontType, and the caller's value.
pub type EnumProc = unsafe extern "system" fn(*const u8, *const u8, u32, isize) -> i32;

/// The character of a font call's A or W form, and how it reads a face name: the W form's units
/// as they are, the A form's bytes converted through the ANSI code page.
trait FaceChar: Copy {
    /// The caller's face name at `at`, none for null.
    ///
    /// # Safety
    ///
    /// `at` is null or a NUL-terminated string of the form's characters.
    unsafe fn face<'a>(at: *const Self) -> Option<Face<'a>>;
}

impl FaceChar for u8 {
    unsafe fn face<'a>(at: *const u8) -> Option<Face<'a>> {
        // SAFETY: the caller's contract.
        unsafe { InStr::optional(at) }.map(Face::Ansi)
    }
}

impl FaceChar for u16 {
    unsafe fn face<'a>(at: *const u16) -> Option<Face<'a>> {
        // SAFETY: the caller's contract.
        unsafe { InWStr::optional(at) }.map(Face::Wide)
    }
}

/// A caller's face name, of an A call or a W call.
enum Face<'a> {
    Ansi(InStr<'a>),
    Wide(InWStr<'a>),
}

/// A caller's face name as CreateFont and EnumFontFamilies take one, cut to LF_FACESIZE - 1
/// characters: its units, zero-padded, and their number (none for no name). Here the pair
/// differs: a W name's first units are copied as they are; an A name's first bytes are converted
/// through the ANSI code page (one byte a character in code page 1252, so the two count alike).
fn face_from(name: Option<Face<'_>>) -> ([u16; LF_FACESIZE], usize) {
    let mut units = [0u16; LF_FACESIZE];
    let length = match name {
        None => 0,
        Some(Face::Wide(name)) => {
            let length = name.len().min(LF_FACESIZE - 1);
            for (slot, unit) in units.iter_mut().zip(name.units().iter().take(length)) {
                *slot = unit;
            }
            length
        }
        Some(Face::Ansi(name)) => {
            let bytes = name.bytes();
            let bytes = &bytes[..bytes.len().min(LF_FACESIZE - 1)];
            imports::multi_byte_to_unicode(&mut units[..LF_FACESIZE - 1], bytes)
        }
    };
    (units, length)
}

mod create;
mod enumerate;
mod load;
mod object;
mod query;

pub use create::*;
pub use load::*;
pub use object::*;
pub use query::*;

/// The host stand-ins' shared state for the group's tests: the font file and the font objects
/// made, the last error.
#[cfg(test)]
mod tests {
    use crate::imports::host::{HostFonts, FONTS, LAST_ERROR};

    pub(super) fn reset() {
        FONTS.with(|fonts| *fonts.borrow_mut() = HostFonts::default());
        LAST_ERROR.with(|error| error.set(0xF2F2));
    }

    pub(super) fn last_error() -> u32 {
        LAST_ERROR.with(|error| error.get())
    }

    pub(super) fn fonts<R>(f: impl FnOnce(&HostFonts) -> R) -> R {
        FONTS.with(|fonts| f(&fonts.borrow()))
    }
}
