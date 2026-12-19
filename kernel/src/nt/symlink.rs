//! The symbolic link services: NtCreateSymbolicLinkObject, NtOpenSymbolicLinkObject and
//! NtQuerySymbolicLinkObject.
//!
//! A link is made and opened as every named kind is (the shared create and open of `named`),
//! its name compared without regard to case (the SymbolicLink type is a case-insensitive one on
//! Windows 2000) and the link itself, not its target, looked up (see [`crate::ob::links`]). Its
//! target is kept as the creator's UNICODE_STRING gave it, terminated: the length the link reports
//! is the target's and its terminator's ([`answer`]).

use rtl::nt::UnicodeString;

use super::call::{Handle, NtCall, NtResult, UserAddr, UserPtr};
use crate::status::*;

/// A LinkTarget's checks (NtCreateSymbolicLinkObject's): an even Length within an even
/// MaximumLength, else STATUS_INVALID_PARAMETER; past [`crate::ob::links::MAX_TARGET`] units
/// STATUS_NAME_TOO_LONG. The target's units.
pub fn target_units(target: &UnicodeString<u32>) -> Result<usize, NtStatus> {
    if !target.length.is_multiple_of(2)
        || !target.maximum_length.is_multiple_of(2)
        || target.length > target.maximum_length
    {
        return Err(STATUS_INVALID_PARAMETER);
    }
    let units = usize::from(target.length / 2);
    if units > crate::ob::links::MAX_TARGET {
        return Err(STATUS_NAME_TOO_LONG);
    }
    Ok(units)
}

/// What a query answers for a target of `units` units, into a buffer of `capacity` bytes (the
/// caller's MaximumLength), ReturnedLength asked for or not (NtQuerySymbolicLinkObject's rule):
/// with ReturnedLength the target and its terminator are copied when the whole fits, and
/// ReturnedLength is their size whatever happens; without it the target alone is copied when it
/// fits. The bytes copied, or STATUS_BUFFER_TOO_SMALL.
pub fn answer(units: usize, capacity: u16, returned: bool) -> Result<u32, NtStatus> {
    let copied = 2 * units as u32 + if returned { 2 } else { 0 };
    if copied > u32::from(capacity) {
        return Err(STATUS_BUFFER_TOO_SMALL);
    }
    Ok(copied)
}

#[cfg(target_arch = "x86")]
mod services {
    use super::super::sync;
    use super::*;
    use crate::ob::access::SYMBOLIC_LINK_QUERY;
    use crate::ob::links::MAX_TARGET;
    use crate::ob::{self, ObjectType};

    /// NtCreateSymbolicLinkObject(LinkHandle, DesiredAccess, ObjectAttributes, LinkTarget): a new
    /// link to the target (checked and captured first: [`target_units`]), named by its attributes
    /// or not, or under OBJ_OPENIF the link of the name already there (see `named`'s create).
    pub fn create_symbolic_link_object(
        call: &mut NtCall,
        slot: UserPtr<u32>,
        access: u32,
        attributes: UserAddr,
        target: UserAddr,
    ) -> NtResult {
        let string = target.cast::<UnicodeString<u32>>().read()?;
        let count = target_units(&string)?;
        let mut units = [0u16; MAX_TARGET];
        UserAddr(string.buffer).read_units(&mut units[..count])?;
        sync::create(
            call.passive(),
            slot,
            access,
            attributes,
            ObjectType::SymbolicLink,
            |directory| directory.create_symbolic_link(&units[..count]),
        )
    }

    /// NtOpenSymbolicLinkObject(LinkHandle, DesiredAccess, ObjectAttributes): a handle to the link
    /// the attributes name, the link itself (see `named`'s open).
    pub fn open_symbolic_link_object(
        _: &mut NtCall,
        slot: UserPtr<u32>,
        access: u32,
        attributes: UserAddr,
    ) -> NtResult {
        sync::open(slot, access, attributes, ObjectType::SymbolicLink)
    }

    /// NtQuerySymbolicLinkObject(LinkHandle, LinkTarget, ReturnedLength): the target into the
    /// caller's UNICODE_STRING's buffer, its Length set (MaximumLength left as it is), as
    /// [`answer`] decides; ReturnedLength, when given, the target's size with its terminator. The
    /// string and ReturnedLength are probed first, then the handle (SYMBOLIC_LINK_QUERY).
    pub fn query_symbolic_link_object(
        _: &mut NtCall,
        handle: Handle,
        target: UserAddr,
        returned: UserPtr<u32>,
    ) -> NtResult {
        target.probe(8)?;
        let string = target.cast::<UnicodeString<u32>>().read()?;
        UserAddr(string.buffer).probe(u32::from(string.maximum_length))?;
        returned.addr().probe(4)?;
        let link =
            sync::object_needing(handle.raw(), ObjectType::SymbolicLink, SYMBOLIC_LINK_QUERY)?;
        let mut units = [0u16; MAX_TARGET + 1];
        let count = ob::locked(|directory| {
            let target = directory.link_target(link.id()).unwrap_or_default();
            units[..target.len()].copy_from_slice(target);
            target.len()
        });
        drop(link);
        let answered = answer(count, string.maximum_length, !returned.is_null());
        returned.write_optional(2 * count as u32 + 2)?;
        let copied = answered?;
        UserAddr(string.buffer).write(&rtl::pod::Pod::as_bytes(&units)[..copied as usize])?;
        target.cast::<u16>().write(2 * count as u16)?;
        Ok(STATUS_SUCCESS)
    }
}

#[cfg(target_arch = "x86")]
pub use self::services::*;

/// The host builds' stand-ins (see [`unserved`]).
#[cfg(not(target_arch = "x86"))]
mod services {
    use super::*;

    unserved! {
        create_symbolic_link_object(UserPtr<u32>, u32, UserAddr, UserAddr);
        open_symbolic_link_object(UserPtr<u32>, u32, UserAddr);
        query_symbolic_link_object(Handle, UserAddr, UserPtr<u32>);
    }
}

#[cfg(not(target_arch = "x86"))]
pub use self::services::*;

#[cfg(test)]
mod tests {
    use super::*;

    fn string(length: u16, maximum_length: u16) -> UnicodeString<u32> {
        UnicodeString {
            length,
            maximum_length,
            buffer: 0x1000,
        }
    }

    /// A target's Length and MaximumLength: even, the one within the other, the target no longer
    /// than a link holds.
    #[test]
    fn a_target_is_checked_before_the_link_is_made() {
        assert_eq!(target_units(&string(46, 48)), Ok(23));
        assert_eq!(target_units(&string(0, 0)), Ok(0));
        for bad in [string(3, 8), string(4, 3), string(8, 4)] {
            assert_eq!(target_units(&bad), Err(STATUS_INVALID_PARAMETER));
        }
        let long = (2 * (crate::ob::links::MAX_TARGET + 1)) as u16;
        assert_eq!(target_units(&string(long, long)), Err(STATUS_NAME_TOO_LONG));
    }

    /// With ReturnedLength the terminator must fit too; without it, the target alone.
    #[test]
    fn a_query_copies_what_fits() {
        // `\Device\Null`: 12 units.
        assert_eq!(answer(12, 26, true), Ok(26));
        assert_eq!(answer(12, 24, true), Err(STATUS_BUFFER_TOO_SMALL));
        assert_eq!(answer(12, 24, false), Ok(24));
        assert_eq!(answer(12, 22, false), Err(STATUS_BUFFER_TOO_SMALL));
        assert_eq!(answer(0, 0, false), Ok(0));
    }
}
