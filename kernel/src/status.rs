// Catalogued export surface, consumed as the exports land.
#![allow(dead_code)]
//! NT status codes: the documented NTSTATUS values the kernel reports, through its system services
//! and its internal APIs alike. The `ddk` crate carries them (as `ddk::status`), so the kernel and
//! its driver images compile the same typed constants; re-exported here as `status`.

pub use ddk::status::*;
