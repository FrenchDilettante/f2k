//! What the services' wrappers share: statuses as `Result`s, the services' optional pointers, the
//! bytes a service reads or writes for kernel32's caller ([`Source`], [`Destination`]), a named
//! object's create ([`Created`]) and an unnamed object's attributes.

use core::marker::PhantomData;
use core::mem::size_of;

use rtl::status::nt_success;
use rtl::status::STATUS_OBJECT_NAME_EXISTS;

use crate::edge::{InBuf, Out, OutBuf};
use crate::nt::ObjectAttributes;

/// An NTSTATUS, as kernel32 handles them.
pub type NtStatus = u32;

/// A status as a `Result`: a success or informational status is `Ok`.
pub(super) fn checked(status: NtStatus) -> Result<(), NtStatus> {
    if nt_success(status) {
        Ok(())
    } else {
        Err(status)
    }
}

/// A status as a `Result` that keeps the success: for the services whose successes differ (a
/// wait's object, STATUS_ALERTED, STATUS_USER_APC, STATUS_TIMER_RESUME_IGNORED).
pub(super) fn answered(status: NtStatus) -> Result<NtStatus, NtStatus> {
    checked(status).map(|()| status)
}

/// A service that writes one value (a handle, a count, an address): `call` handed the place of a
/// local, zeroed first, as the service's out-parameter; what it wrote, or the service's failure.
pub(super) fn written<T: Default>(call: impl FnOnce(*mut T) -> NtStatus) -> Result<T, NtStatus> {
    let mut value = T::default();
    checked(call(&raw mut value))?;
    Ok(value)
}

/// Bytes a service reads: an address and a length (kernel32 never reads them itself).
#[derive(Clone, Copy)]
pub struct Source<'a> {
    pub(super) address: usize,
    pub(super) length: usize,
    _bytes: PhantomData<&'a [u8]>,
}

impl<'a> Source<'a> {
    /// The bytes' length.
    pub fn len(&self) -> usize {
        self.length
    }

    /// Whether there are no bytes.
    pub fn is_empty(&self) -> bool {
        self.length == 0
    }

    /// Kernel32's own bytes.
    pub fn of(bytes: &'a [u8]) -> Source<'a> {
        Source {
            address: bytes.as_ptr() as usize,
            length: bytes.len(),
            _bytes: PhantomData,
        }
    }

    /// Kernel32's own UTF-16 units, as bytes.
    pub fn of_units(units: &'a [u16]) -> Source<'a> {
        Source {
            address: units.as_ptr() as usize,
            length: 2 * units.len(),
            _bytes: PhantomData,
        }
    }

    /// The caller's bytes at `address`, as the export received them (the service probes them).
    ///
    /// # Safety
    ///
    /// The export's caller gave the address and length; nothing of kernel32's lives there.
    pub unsafe fn caller(address: usize, length: usize) -> Source<'static> {
        Source {
            address,
            length,
            _bytes: PhantomData,
        }
    }
}

/// Bytes a service writes: an address and a length (kernel32 never touches them itself).
pub struct Destination<'a> {
    pub(super) address: usize,
    pub(super) length: usize,
    _bytes: PhantomData<&'a mut [u8]>,
}

impl<'a> Destination<'a> {
    /// Kernel32's own bytes.
    pub fn of(bytes: &'a mut [u8]) -> Destination<'a> {
        Destination {
            address: bytes.as_mut_ptr() as usize,
            length: bytes.len(),
            _bytes: PhantomData,
        }
    }

    /// The caller's bytes at `address`, as the export received them (the service probes them).
    ///
    /// # Safety
    ///
    /// The export's caller gave the address and length; nothing of kernel32's lives there.
    pub unsafe fn caller(address: usize, length: usize) -> Destination<'static> {
        Destination {
            address,
            length,
            _bytes: PhantomData,
        }
    }
}

impl<'a> From<InBuf<'a, u8>> for Source<'a> {
    /// A caller's buffer the service reads (its edge value's contract: `len` readable bytes).
    fn from(buffer: InBuf<'a, u8>) -> Source<'a> {
        Source {
            address: buffer.as_ptr() as usize,
            length: buffer.len(),
            _bytes: PhantomData,
        }
    }
}

impl<'a> From<OutBuf<'a, u8>> for Destination<'a> {
    /// A caller's buffer the service writes (its edge value's contract: `len` writable bytes).
    fn from(mut buffer: OutBuf<'a, u8>) -> Destination<'a> {
        Destination {
            address: buffer.as_mut_ptr() as usize,
            length: buffer.len(),
            _bytes: PhantomData,
        }
    }
}

/// The OBJECT_ATTRIBUTES of an unnamed object: inheritable when asked, its security descriptor
/// the caller's (as BaseFormatObjectAttributes makes them from a SECURITY_ATTRIBUTES).
pub fn unnamed_attributes(inherit: bool, security_descriptor: *const u8) -> ObjectAttributes {
    ObjectAttributes {
        length: size_of::<ObjectAttributes>() as u32,
        root_directory: 0,
        object_name: core::ptr::null(),
        attributes: if inherit { crate::base::OBJ_INHERIT } else { 0 },
        security_descriptor,
        security_quality_of_service: core::ptr::null(),
    }
}

/// An optional reference as the services take it: a pointer, null for none.
pub(super) fn pointer<T>(value: Option<&T>) -> *const T {
    value.map_or(core::ptr::null(), |value| value as *const T)
}

/// An optional caller's place the service writes (it probes it, and writes it unaligned): its
/// address, null for none.
pub(super) fn out_pointer<T: Copy>(value: Option<&mut Out<'_, T>>) -> *mut T {
    value.map_or(core::ptr::null_mut(), Out::as_ptr)
}

/// A named kind's create: the handle, and whether the name bound an object that already existed
/// (STATUS_OBJECT_NAME_EXISTS, a success).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Created {
    pub handle: u32,
    pub existed: bool,
}

/// A create (`call` handed the handle's place, as [`written`]) as a [`Created`].
pub(super) fn created(call: impl FnOnce(*mut u32) -> NtStatus) -> Result<Created, NtStatus> {
    let mut handle = 0;
    let status = call(&raw mut handle);
    checked(status)?;
    Ok(Created {
        handle,
        existed: status == STATUS_OBJECT_NAME_EXISTS,
    })
}
