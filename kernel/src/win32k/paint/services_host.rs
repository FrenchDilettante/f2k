//! The host builds have no processes and no user memory: the services answer nothing (the host
//! tests drive the update regions themselves).

use crate::nt::call::{Handle, NtCall, NtResult, UserAddr, UserPtr};
use crate::status::*;

pub fn invalidate_rect(_: &mut NtCall, _: Handle, _: UserAddr, _: bool) -> NtResult {
    Err(STATUS_NOT_IMPLEMENTED)
}

pub fn validate_rect(_: &mut NtCall, _: Handle, _: UserAddr) -> NtResult {
    Err(STATUS_NOT_IMPLEMENTED)
}

pub fn invalidate_rgn(_: &mut NtCall, _: Handle, _: Handle, _: bool) -> NtResult {
    Err(STATUS_NOT_IMPLEMENTED)
}

pub fn get_update_rgn(_: &mut NtCall, _: Handle, _: Handle, _: bool, _: UserPtr<u32>) -> NtResult {
    Err(STATUS_NOT_IMPLEMENTED)
}

pub fn get_update_rect(
    _: &mut NtCall,
    _: Handle,
    _: UserAddr,
    _: bool,
    _: UserPtr<u32>,
) -> NtResult {
    Err(STATUS_NOT_IMPLEMENTED)
}

pub fn begin_paint(_: &mut NtCall, _: Handle, _: UserAddr) -> NtResult {
    Err(STATUS_NOT_IMPLEMENTED)
}

pub fn end_paint(_: &mut NtCall, _: Handle, _: UserAddr) -> NtResult {
    Err(STATUS_NOT_IMPLEMENTED)
}

pub fn call_hwnd_lock(_: &mut NtCall, _: Handle, _: u32) -> NtResult {
    Err(STATUS_NOT_IMPLEMENTED)
}

pub fn redraw_window(_: &mut NtCall, _: Handle, _: UserAddr, _: Handle, _: u32) -> NtResult {
    Err(STATUS_NOT_IMPLEMENTED)
}
