//! Whole-file reads for the kernel's own use (a driver's image).

use super::name::{self, Absolute};
use super::target::{walk, Found};
use crate::status::*;

/// The whole of the boot volume's file `units` names (an absolute NT path), read into a pool
/// block: a driver's image, for NtLoadDriver. The open's statuses (a missing file is
/// STATUS_OBJECT_NAME_NOT_FOUND), STATUS_FILE_IS_A_DIRECTORY for a directory,
/// STATUS_INSUFFICIENT_RESOURCES when the pool has no room for it.
pub fn read_whole_file(units: &[u16]) -> Result<crate::mem::pool::Block, NtStatus> {
    let mut path = crate::nt::attributes::Name::new();
    path.try_extend_from_slice(units)
        .map_err(|_| STATUS_NAME_TOO_LONG)?;
    let name = match name::absolute(None, &mut path)? {
        Absolute::Disk(name) => name,
        Absolute::Pipe(_) | Absolute::Null | Absolute::Driver => {
            return Err(STATUS_OBJECT_NAME_NOT_FOUND)
        }
    };
    let file = crate::fs::io::with_volume(|volume| match walk(volume, None, &name)? {
        Found::Existing(file) => Ok(file),
        Found::Missing { .. } => Err(STATUS_OBJECT_NAME_NOT_FOUND),
    })?;
    if file.directory {
        return Err(STATUS_FILE_IS_A_DIRECTORY);
    }
    let mut block =
        crate::mem::pool::allocate(file.size as usize).ok_or(STATUS_INSUFFICIENT_RESOURCES)?;
    let bytes = &mut block.as_mut()[..file.size as usize];
    crate::fs::io::read_file_at(&file, 0, bytes).ok_or(STATUS_IO_DEVICE_ERROR)?;
    Ok(block)
}
