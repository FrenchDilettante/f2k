//! The caller's buffers handed to win32k's services, and the process heap.

use core::marker::PhantomData;

use rtl::heap::HEAP_ZERO_MEMORY;

use super::raw;

/// A caller's buffer handed to a win32k service unread: its address and length, which the kernel
/// probes and writes through its fault-tolerant copies (a bad address fails the service). Nothing
/// in this DLL reads or writes it.
pub struct UserBuffer<'a> {
    pub(super) at: *mut u8,
    pub(super) length: u32,
    memory: PhantomData<&'a mut [u8]>,
}

impl<'a> UserBuffer<'a> {
    /// The caller's `length` bytes at `at`, as given (null or not, reachable or not).
    ///
    /// # Safety
    ///
    /// `at` is the caller's memory, or an address the kernel refuses: never memory this DLL holds
    /// a reference into, which the service would write behind it.
    pub unsafe fn new(at: *mut u8, length: u32) -> Self {
        UserBuffer {
            at,
            length,
            memory: PhantomData,
        }
    }

    /// No buffer: a null address and no length.
    pub fn none() -> Self {
        UserBuffer {
            at: core::ptr::null_mut(),
            length: 0,
            memory: PhantomData,
        }
    }

    /// The buffer's address, as given.
    pub fn address(&self) -> usize {
        self.at as usize
    }

    /// The buffer's length, as given.
    pub fn length(&self) -> u32 {
        self.length
    }
}

impl<'a> From<&'a mut [u8]> for UserBuffer<'a> {
    /// A buffer of this DLL's own, lent to the service.
    fn from(bytes: &'a mut [u8]) -> Self {
        UserBuffer {
            at: bytes.as_mut_ptr(),
            length: bytes.len() as u32,
            memory: PhantomData,
        }
    }
}

impl<'a> From<&'a mut [u16]> for UserBuffer<'a> {
    /// A buffer of UTF-16 units of this DLL's own, lent to the service (its length in bytes).
    fn from(units: &'a mut [u16]) -> Self {
        UserBuffer {
            at: units.as_mut_ptr().cast(),
            length: 2 * units.len() as u32,
            memory: PhantomData,
        }
    }
} // jscpd:ignore-start: the process heap through this DLL's own imports, as gdi32's, by design

/// The process heap, through this DLL's imports (RtlAllocateHeap and RtlFreeHeap on the PEB's
/// ProcessHeap).
pub struct ProcessHeap;

impl rtl::heap::ProcessHeap for ProcessHeap {
    fn allocate(size: usize) -> *mut u8 {
        // SAFETY: a plain allocation.
        unsafe { raw::RtlAllocateHeap(raw::process_heap(), HEAP_ZERO_MEMORY, size) }
    }

    unsafe fn free(block: *mut u8) {
        // SAFETY: the caller's contract: a block of the process heap this DLL took, freed once.
        unsafe { raw::RtlFreeHeap(raw::process_heap(), 0, block) };
    }
} // jscpd:ignore-end

/// A zeroed block of the process heap, freed when dropped.
pub type HeapBlock = rtl::heap::Block<ProcessHeap>;
