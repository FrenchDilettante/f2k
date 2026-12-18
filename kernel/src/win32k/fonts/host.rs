//! The host builds' side: no table, no objects and no files — the services' helpers
//! answer none (the host tests drive the table, the mapper and the text runs directly).

use super::*;

/// The host's storage: none to be had.
pub struct Store;

impl AsRef<[u8]> for Store {
    fn as_ref(&self) -> &[u8] {
        &[]
    }
}

impl AsMut<[u8]> for Store {
    fn as_mut(&mut self) -> &mut [u8] {
        &mut []
    }
}

impl Storage for Store {
    fn allocate(_: usize) -> Option<Self> {
        None
    }
}

pub fn with_table<R>(_: impl FnOnce(&mut FontTable<Store>) -> R) -> Option<R> {
    None
}

pub fn allocate(_: usize) -> Option<Store> {
    None
}

pub fn process_index(_: &mut NtCall) -> u16 {
    0
}

pub fn selected(_: &Dc) -> Selected {
    Selected::BuiltIn
}

pub fn dc_state(_: &mut NtCall, _: Handle) -> Result<Dc, NtStatus> {
    Err(STATUS_INVALID_HANDLE)
}

pub fn font_of(_: Handle) -> Option<LogFontW> {
    None
}

pub fn font_id(_: Handle) -> Option<crate::ob::ObjectId> {
    None
}

pub fn publish_font(_: &mut NtCall, _: FontObject) -> Result<u32, NtStatus> {
    Err(STATUS_NOT_IMPLEMENTED)
}

pub fn close_font(_: &mut NtCall, _: Handle) -> Result<(), NtStatus> {
    Err(STATUS_INVALID_HANDLE)
}

pub fn file_identity(_: Handle) -> Result<FileIdentity, NtStatus> {
    Err(STATUS_INVALID_HANDLE)
}

pub fn load_file(_: Handle, _: Owner) -> Result<u32, NtStatus> {
    Err(STATUS_INVALID_HANDLE)
}
