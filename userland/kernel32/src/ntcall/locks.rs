//! The PEB lock, the TLS bitmaps under it, the loader lock and critical sections.

use core::marker::PhantomData;
use core::mem::size_of;

use rtl::critsec::CriticalSection;

use super::seam::{checked, NtStatus};
use crate::edge::OutBuf;
use crate::nt::{self, RtlBitmap};

/// The PEB lock held (RtlAcquirePebLock): what serializes the process-wide state the PEB and
/// kernel32's slots past it keep, as Windows 2000's kernel32 serializes it. Released
/// (RtlReleasePebLock) when dropped, by the thread that took it.
pub struct PebLock {
    _thread: PhantomData<*const ()>,
}

impl PebLock {
    /// The PEB lock taken (a critical section: the thread holding it may take it again).
    pub fn acquire() -> PebLock {
        // SAFETY: ntdll's export, without arguments: the PEB's lock, initialized at the process's
        // creation, live for its life.
        unsafe { nt::RtlAcquirePebLock() };
        PebLock {
            _thread: PhantomData,
        }
    }
}

impl Drop for PebLock {
    fn drop(&mut self) {
        // SAFETY: ntdll's export: this thread took the lock (the guard is not `Send`).
        unsafe { nt::RtlReleasePebLock() };
    }
}

/// The PEB lock as a lock of kernel32's own data ([`rtl::sync::Locked`], [`rtl::sync::OnceWord`]):
/// RtlAcquirePebLock and RtlReleasePebLock.
pub struct FastPebLock;

// SAFETY: the PEB lock is a critical section: RtlAcquirePebLock returns once the calling thread
// holds it, no other thread holds it until the matching RtlReleasePebLock, and its entry and leave
// order the holders' accesses.
unsafe impl rtl::sync::RawLock for FastPebLock {
    fn lock(&self) {
        // SAFETY: ntdll's export, without arguments: the PEB's lock, initialized at the process's
        // creation, live for its life.
        unsafe { nt::RtlAcquirePebLock() };
    }

    fn unlock(&self) {
        // SAFETY: ntdll's export: the calling thread took the lock (`RawLock`'s pairing).
        unsafe { nt::RtlReleasePebLock() };
    }
}

/// One of the PEB's TLS bitmaps: the TEB's 64 slots' (TlsBitmap) or the 1024 expansion slots'
/// (TlsExpansionBitmap). The loader makes both at the process's start; they change under the PEB
/// lock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TlsBitmap {
    Slots,
    Expansion,
}

impl TlsBitmap {
    /// The bitmap's RTL_BITMAP header, by the PEB's pointer to it.
    fn header(self) -> *mut RtlBitmap {
        let (slots, expansion) = rtl::sys::tls_bitmaps();
        match self {
            TlsBitmap::Slots => slots as *mut RtlBitmap,
            TlsBitmap::Expansion => expansion as *mut RtlBitmap,
        }
    }
}

/// RtlFindClearBitsAndSet: the bitmap's lowest clear bit, set (one bit, from the start); none when
/// every bit is.
pub fn find_clear_bit_and_set(_lock: &PebLock, bitmap: TlsBitmap) -> Option<u32> {
    // SAFETY: ntdll's export, over one of the PEB's TLS bitmaps (live for the process's life),
    // changed only under the PEB lock, which the caller holds; the call keeps within the bitmap's
    // size.
    let index = unsafe { nt::RtlFindClearBitsAndSet(bitmap.header(), 1, 0) };
    (index != rtl::bitmap::NOT_FOUND).then_some(index)
}

/// RtlAreBitsSet: whether the bitmap's bit `index` is set (false past its end).
pub fn is_bit_set(_lock: &PebLock, bitmap: TlsBitmap, index: u32) -> bool {
    // SAFETY: as above; the call reads within the bitmap's size.
    unsafe { nt::RtlAreBitsSet(bitmap.header(), index, 1) != 0 }
}

/// RtlClearBits: the bitmap's bit `index` cleared (nothing past its end).
pub fn clear_bit(_lock: &PebLock, bitmap: TlsBitmap, index: u32) {
    // SAFETY: as above; the call stops at the bitmap's size.
    unsafe { nt::RtlClearBits(bitmap.header(), index, 1) };
}

/// The loader lock held (RtlEnterCriticalSection on the PEB's LoaderLock): the module lists and
/// the loader's other state stay as they are while it is. Left (RtlLeaveCriticalSection) when
/// dropped, by the thread that entered it.
pub struct LoaderLock {
    section: *mut u8,
}

impl LoaderLock {
    /// The loader lock entered (a critical section: the thread holding it may enter it again).
    pub fn enter() -> LoaderLock {
        let section = rtl::sys::loader_lock() as *mut u8;
        // SAFETY: ntdll's export, over the loader's critical section, initialized before any of
        // the process's code runs and live for its life.
        unsafe { nt::RtlEnterCriticalSection(section) };
        LoaderLock { section }
    }
}

impl Drop for LoaderLock {
    fn drop(&mut self) {
        // SAFETY: ntdll's export: this thread entered the section (the guard holds a raw pointer,
        // so it is not `Send`).
        unsafe { nt::RtlLeaveCriticalSection(self.section) };
    }
}

/// RtlInitializeCriticalSection: the section made free, no event until its first contention.
pub fn initialize_critical_section(section: &CriticalSection) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export, over the section's 24 bytes (a live reference to atomics: ntdll's
    // writes are the section's own to make).
    checked(unsafe {
        nt::RtlInitializeCriticalSection((section as *const CriticalSection).cast_mut().cast())
    })
}

/// RtlInitializeCriticalSection over a caller's CRITICAL_SECTION, at whatever address it gave (x86
/// takes a locked operation's misaligned operand, and Windows 2000 initializes and uses a section
/// anywhere): ntdll writes the section in place; kernel32 forms no reference to it.
///
/// # Panics
///
/// When the buffer is shorter than a section: the export lends one of the section's size.
pub fn initialize_caller_critical_section(section: &mut OutBuf<'_, u8>) -> Result<(), NtStatus> {
    assert!(
        section.len() >= size_of::<CriticalSection>(),
        "a section's room past the caller's buffer"
    );
    // SAFETY: ntdll's export, over the caller's section's bytes (the edge value's contract: as
    // many as a section holds, the call's to write), written in place.
    checked(unsafe { nt::RtlInitializeCriticalSection(section.as_mut_ptr()) })
}

/// A critical section entered (RtlEnterCriticalSection), left (RtlLeaveCriticalSection) when
/// dropped, by the thread that entered it.
pub struct Entered<'a> {
    section: &'a CriticalSection,
    _thread: PhantomData<*const ()>,
}

impl<'a> Entered<'a> {
    /// The section entered: waiting while another thread holds it, at once for its holder.
    pub fn enter(section: &'a CriticalSection) -> Entered<'a> {
        // SAFETY: ntdll's export, over an initialized section (a live reference to its atomics:
        // ntdll's updates are the section's own to make).
        unsafe { nt::RtlEnterCriticalSection(section_address(section)) };
        Entered {
            section,
            _thread: PhantomData,
        }
    }
}

impl Drop for Entered<'_> {
    fn drop(&mut self) {
        // SAFETY: ntdll's export: this thread entered the section (the guard holds a raw pointer's
        // marker, so it is not `Send`).
        unsafe { nt::RtlLeaveCriticalSection(section_address(self.section)) };
    }
}

/// RtlDeleteCriticalSection: the section's event, if it ever got one, closed; the section is not
/// entered again.
pub fn delete_critical_section(section: &CriticalSection) {
    // SAFETY: ntdll's export, over an initialized section that no thread holds.
    unsafe { nt::RtlDeleteCriticalSection(section_address(section)) };
}

/// A section's address as ntdll's critical-section calls take it.
fn section_address(section: &CriticalSection) -> *mut u8 {
    (section as *const CriticalSection).cast_mut().cast()
}
