//! Message tables, resources and RtlFormatMessage.

use super::seam::{checked, written, NtStatus};
use crate::edge::{InStr, InWStr};
use crate::nt;

/// MESSAGE_RESOURCE_UNICODE: a table entry's text is UTF-16.
const MESSAGE_RESOURCE_UNICODE: u16 = 0x0001;

/// A message table entry's text, NUL-terminated (as the message compiler ends every entry), in
/// the module's mapped image: UTF-16 or ANSI.
pub enum MessageText {
    Wide(InWStr<'static>),
    Ansi(InStr<'static>),
}

/// RtlFindMessage: message `id` of the module's message table (the resource of the type given),
/// in `language`; its text, or the lookup's status.
pub fn find_message(
    module: usize,
    table: u32,
    language: u32,
    id: u32,
) -> Result<MessageText, NtStatus> {
    let mut entry = core::ptr::null();
    // SAFETY: ntdll's export, over the module's mapped image, into the local pointer.
    checked(unsafe { nt::RtlFindMessage(module, table, language, id, &raw mut entry) })?;
    // The MESSAGE_RESOURCE_ENTRY RtlFindMessage found in the module's mapped image (which stays
    // mapped while the module is loaded): its length and flags (two words), then its
    // NUL-terminated text, 4 bytes in.
    let (flags, text) = (entry.wrapping_add(2).cast::<u16>(), entry.wrapping_add(4));
    // SAFETY: the entry's flags word, inside the entry, read unaligned.
    let wide = unsafe { flags.read_unaligned() } & MESSAGE_RESOURCE_UNICODE != 0;
    Ok(if wide {
        // SAFETY: the entry's text, NUL-terminated (the message compiler ends every entry).
        MessageText::Wide(unsafe { InWStr::new(text.cast()) })
    } else {
        // SAFETY: as above.
        MessageText::Ansi(unsafe { InStr::new(text) })
    })
}

/// A resource's type or name as LdrFindResource_U takes it: a number, or a name, NUL-terminated
/// (`ResourceId::name`).
#[derive(Clone, Copy)]
pub enum ResourceId<'a> {
    Number(u16),
    Name(TerminatedName<'a>),
}

/// A name's UTF-16 units, a terminator among them: ntdll reads to the first NUL, inside the slice.
#[derive(Clone, Copy)]
pub struct TerminatedName<'a>(&'a [u16]);

impl<'a> TerminatedName<'a> {
    /// The units, when they hold a terminator.
    pub fn new(units: &'a [u16]) -> Option<Self> {
        units.contains(&0).then_some(TerminatedName(units))
    }
}

impl ResourceId<'_> {
    /// The path element: the number, or the name's address. A name's address is never below 64
    /// KiB (no allocation lies there), so its high word tells it from a number, as IS_INTRESOURCE
    /// does.
    fn element(&self) -> usize {
        match self {
            ResourceId::Number(number) => usize::from(*number),
            ResourceId::Name(name) => name.0.as_ptr() as usize,
        }
    }
}

/// LdrFindResource_U: the IMAGE_RESOURCE_DATA_ENTRY that the type, the name and the language lead
/// to in the module's resource directory, by its address; the walk's status for an element not
/// found (STATUS_RESOURCE_TYPE_NOT_FOUND, _NAME_, _LANG_), STATUS_RESOURCE_DATA_NOT_FOUND for a
/// module without resources.
pub fn find_resource(
    module: usize,
    kind: ResourceId<'_>,
    name: ResourceId<'_>,
    language: u16,
) -> Result<usize, NtStatus> {
    let path = [kind.element(), name.element(), usize::from(language)];
    // SAFETY: ntdll's export, over the module's mapped image (a module handle that is not one
    // faults the caller, as on the platform), the path's names terminated inside their slices,
    // into the local.
    written(|entry| unsafe { nt::LdrFindResource_U(module, path.as_ptr(), 3, entry) })
}

/// LdrAccessResource: the data of the module's resource whose IMAGE_RESOURCE_DATA_ENTRY is at
/// `entry` (an address LdrFindResource_U answered), its address and its size;
/// STATUS_RESOURCE_DATA_NOT_FOUND for data that does not lie inside the image.
pub fn access_resource(module: usize, entry: usize) -> Result<(usize, u32), NtStatus> {
    let (mut address, mut size) = (0, 0);
    // SAFETY: ntdll's export, reading the data entry at the caller's address in the module's
    // mapped image (one that is not a data entry faults the caller, as on the platform), into the
    // locals.
    checked(unsafe { nt::LdrAccessResource(module, entry, &raw mut address, &raw mut size) })?;
    Ok((address, size))
}

/// The arguments a message's inserts take, as FormatMessage's caller passes them: the address of
/// a va_list, or of an array (FORMAT_MESSAGE_ARGUMENT_ARRAY). kernel32 never reads them itself:
/// ntdll's RtlFormatMessage takes each value an insert names.
#[derive(Clone, Copy)]
pub struct MessageArguments(*const u8);

impl MessageArguments {
    /// The caller's arguments at `address`.
    ///
    /// # Safety
    ///
    /// `address` holds every value the inserts of the message it lays out name (anything, for a
    /// message whose inserts are ignored); a bad one faults the caller where ntdll reads it.
    pub unsafe fn caller(address: *const u8) -> MessageArguments {
        MessageArguments(address)
    }
}

/// How RtlFormatMessage lays a message out.
pub struct MessageLayout {
    /// The line width (`rtl::message::NO_LINE_BREAKS` for none).
    pub width: u32,
    pub ignore_inserts: bool,
    /// The inserts' strings are ANSI.
    pub ansi: bool,
    /// The arguments are an array, not a va_list.
    pub array: bool,
}

/// RtlFormatMessage: the NUL-terminated text laid out into `out`; the bytes written (the
/// terminator's included), or the service's status (STATUS_BUFFER_OVERFLOW when `out` is too
/// small).
pub fn format_message(
    text: &InWStr<'_>,
    layout: &MessageLayout,
    arguments: MessageArguments,
    out: &mut [u16],
) -> Result<usize, NtStatus> {
    // SAFETY: ntdll's export, over the NUL-terminated text (the edge's contract) and the arguments
    // (theirs), into the buffer, of its length in bytes.
    written(|returned: *mut u32| unsafe {
        nt::RtlFormatMessage(
            text.as_ptr(),
            layout.width,
            u32::from(layout.ignore_inserts),
            u32::from(layout.ansi),
            u32::from(layout.array),
            arguments.0,
            out.as_mut_ptr(),
            (2 * out.len()) as u32,
            returned,
        )
    })
    .map(|returned| returned as usize)
}
