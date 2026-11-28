//! The global atom table.

use rtl::pod::Pod;

use super::seam::{checked, written, NtStatus};
use crate::nt;

/// NtAddAtom: the atom of a name (its string atom's reference counted), the name `units`, which
/// ntdll's service reads where they are.
pub fn add_atom(units: &[u16]) -> Result<u16, NtStatus> {
    // SAFETY: ntdll's export, over the units of their length in bytes and into the local atom.
    written(|atom| unsafe { nt::NtAddAtom(units.as_ptr(), (2 * units.len()) as u32, atom) })
}

/// NtFindAtom: the atom a name has, its reference count untouched.
pub fn find_atom(units: &[u16]) -> Result<u16, NtStatus> {
    // SAFETY: as in `add_atom`.
    written(|atom| unsafe { nt::NtFindAtom(units.as_ptr(), (2 * units.len()) as u32, atom) })
}

/// NtDeleteAtom: a string atom's reference given back.
pub fn delete_atom(atom: u16) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export, a value alone.
    checked(unsafe { nt::NtDeleteAtom(atom) })
}

/// The longest atom name, in units.
pub const MAX_ATOM_NAME: usize = 255;

/// ATOM_BASIC_INFORMATION with room for the longest name and its terminator: the atom's usage
/// count and flags, its name's length in bytes, and the name.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct AtomBasicInformation {
    pub usage_count: u16,
    pub flags: u16,
    pub name_length: u16,
    pub name: [u16; MAX_ATOM_NAME + 1],
}

// SAFETY: integers and an array of them, every field 2-aligned: no padding.
unsafe impl Pod for AtomBasicInformation {}

impl AtomBasicInformation {
    /// The name's units.
    pub fn name(&self) -> &[u16] {
        let units = (usize::from(self.name_length) / 2).min(MAX_ATOM_NAME);
        &self.name[..units]
    }
}

/// AtomBasicInformation, NtQueryInformationAtom's class 0.
const ATOM_BASIC_INFORMATION: u32 = 0;

/// NtQueryInformationAtom, AtomBasicInformation: an atom's facts and its whole name.
pub fn query_atom(atom: u16) -> Result<AtomBasicInformation, NtStatus> {
    let mut information = AtomBasicInformation::zeroed();
    let bytes = information.as_bytes_mut();
    // SAFETY: ntdll's export, into the local structure of its length.
    checked(unsafe {
        nt::NtQueryInformationAtom(
            atom,
            ATOM_BASIC_INFORMATION,
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            core::ptr::null_mut(),
        )
    })?;
    Ok(information)
}
