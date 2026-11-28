//! What the registry's tests share: a registry of their own, staged data, and the kernel's
//! `storing` over it.

use super::kernel::{supplied, Reach};
use super::registry::{Made, Registry, Supply};
use super::storage::{allocate, Pages};
use crate::status::*;

pub(super) fn registry() -> &'static mut Registry {
    let registry = Box::leak(Box::new(Registry::empty()));
    registry.start(Made::first().unwrap());
    registry
}

/// `bytes` on fresh pages, as a service stages a value's data (none for none).
pub(super) fn data(bytes: &[u8]) -> Option<Pages> {
    (!bytes.is_empty()).then(|| {
        let mut pages = allocate(bytes.len()).unwrap();
        pages.as_mut().copy_from_slice(bytes);
        pages
    })
}

/// The tests' registry, reached directly.
impl Reach for &mut Registry {
    fn reach<R>(&mut self, step: impl FnOnce(&mut Registry) -> R) -> R {
        step(self)
    }
}

/// `step` as the kernel's `storing` runs it: again with what it found missing; the pages let
/// go taken back after.
pub(super) fn storing<R>(
    mut r: &mut Registry,
    step: impl FnMut(&mut Registry) -> Result<R, NtStatus>,
) -> Result<R, NtStatus> {
    let result = supplied(&mut r, step);
    while r.take_released().is_some() {}
    result
}

impl Made {
    pub(super) fn is_keys(&self) -> bool {
        matches!(self.0, Supply::Keys(_))
    }
}

impl Registry {
    /// Whether every chunk's heap holds together.
    pub(super) fn audit(&self) -> bool {
        self.chunks
            .iter()
            .flatten()
            .all(|heap| heap.audit().is_ok())
    }
}

/// A reported name's text, from its little-endian bytes.
pub(super) fn text(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    String::from_utf16(&units).unwrap()
}
