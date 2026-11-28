//! The process heap, the heaps kernel32 makes, and the handle tables.

use core::ptr::NonNull;

use crate::nt;

/// RtlAllocateHeap on the process heap: a block of `bytes` (8-byte aligned), none when the heap has
/// no room.
pub fn allocate_heap(bytes: usize) -> Option<NonNull<u8>> {
    allocate_heap_with(0, bytes)
}

/// RtlAllocateHeap on the process heap with the flags (HEAP_ZERO_MEMORY: the block zeroed;
/// LocalAlloc's and GlobalAlloc's own): a block of `bytes`, none when the heap has no room.
pub fn allocate_heap_with(flags: u32, bytes: usize) -> Option<NonNull<u8>> {
    // SAFETY: ntdll's export, on the process heap (the PEB's, live for the process's life): the
    // block it answers is new, held by nothing else.
    NonNull::new(unsafe { nt::RtlAllocateHeap(rtl::sys::process_heap_handle(), flags, bytes) })
}

/// RtlFreeHeap on the process heap: the block given back; whether the heap took it (FALSE for an
/// address that is no block of the heap, which ntdll refuses without following it).
///
/// # Safety
///
/// `block` is a block of the process heap nothing uses again, or no block at all (null, or an
/// address the heap does not hold).
pub unsafe fn free_heap(block: *mut u8) -> bool {
    // SAFETY: the caller's contract.
    unsafe { free_heap_with(0, block) }
}

/// RtlFreeHeap on the process heap with the flags: the block given back; whether the heap took it.
///
/// # Safety
///
/// As [`free_heap`].
pub unsafe fn free_heap_with(flags: u32, block: *mut u8) -> bool {
    // SAFETY: ntdll's export, on the process heap: the block is the caller's to give back (its
    // contract); the heap checks it is one of its blocks before it frees it.
    unsafe { nt::RtlFreeHeap(rtl::sys::process_heap_handle(), flags, block) != 0 }
}

// Reached from the DLL's heap and Local/Global calls (src/main.rs) alone: no host stand-ins.

/// RtlCreateHeap: a heap of `maximum` bytes (growable when zero), `initial` committed, without a
/// caller-supplied base, lock or parameters; none when there is no room.
#[cfg(not(test))]
pub fn create_heap(flags: u32, initial: usize, maximum: usize) -> Option<usize> {
    // SAFETY: ntdll's export, without a base, lock or parameters of the caller's.
    Some(unsafe { nt::RtlCreateHeap(flags, 0, maximum, initial, 0, 0) }).filter(|&heap| heap != 0)
}

/// RtlDestroyHeap: every page of the heap given back; whether it was (ntdll hands back the
/// process heap, and a handle naming no heap, untouched).
#[cfg(not(test))]
pub fn destroy_heap(heap: usize) -> bool {
    // SAFETY: ntdll's export; a handle naming no heap is handed back, not followed.
    unsafe { nt::RtlDestroyHeap(heap) == 0 }
}

/// RtlValidateHeap: whether the heap's headers (a null block) or one block are sound.
#[cfg(not(test))]
pub fn validate_heap(heap: usize, flags: u32, block: usize) -> bool {
    // SAFETY: ntdll's export; a pointer that is no block of the heap is refused, not followed.
    unsafe { nt::RtlValidateHeap(heap, flags, block as *const u8) != 0 }
}

/// RtlCompactHeap: the size of the heap's largest free block (0 for none).
#[cfg(not(test))]
pub fn compact_heap(heap: usize, flags: u32) -> usize {
    // SAFETY: ntdll's export; a handle naming no heap answers 0, not followed.
    unsafe { nt::RtlCompactHeap(heap, flags) }
}

/// RtlSizeHeap: the size of the heap's block; none for what is not a block.
#[cfg(not(test))]
pub fn size_heap(heap: usize, flags: u32, block: usize) -> Option<usize> {
    // SAFETY: ntdll's export; a pointer that is no block of the heap is refused (-1), not followed.
    Some(unsafe { nt::RtlSizeHeap(heap, flags, block as *const u8) })
        .filter(|&size| size != usize::MAX)
}

/// RtlReAllocateHeap: the heap's block resized (moved, unless HEAP_REALLOC_IN_PLACE_ONLY); the
/// block, none when it could not be.
///
/// # Safety
///
/// `block` is a block of the heap its caller gives up to the resize (its old address is not used
/// again once it moved), or no block at all.
#[cfg(not(test))]
pub unsafe fn reallocate_heap(heap: usize, flags: u32, block: usize, size: usize) -> Option<usize> {
    // SAFETY: ntdll's export: the block is the caller's to resize (the contract); a pointer that
    // is no block of the heap is refused, not followed.
    Some(unsafe { nt::RtlReAllocateHeap(heap, flags, block as *mut u8, size) } as usize)
        .filter(|&block| block != 0)
}

/// RtlLockHeap: the heap's lock taken (a critical section: the thread holding it may take it
/// again).
#[cfg(not(test))]
pub fn lock_heap(heap: usize) {
    // SAFETY: ntdll's export; a handle naming no heap is refused, not followed.
    unsafe { nt::RtlLockHeap(heap) };
}

/// RtlUnlockHeap: the heap's lock released.
///
/// # Safety
///
/// The calling thread holds the heap's lock ([`lock_heap`]).
#[cfg(not(test))]
pub unsafe fn unlock_heap(heap: usize) {
    // SAFETY: ntdll's export: the calling thread took the lock (the contract).
    unsafe { nt::RtlUnlockHeap(heap) };
}

/// RtlInitializeHandleTable: the table's shape recorded, its entries not yet committed.
#[cfg(not(test))]
pub fn initialize_handle_table(maximum: u32, size: u32, table: &mut nt::HandleTable) {
    // SAFETY: ntdll's export, over a table of kernel32's own.
    unsafe { nt::RtlInitializeHandleTable(maximum, size, table) };
}

/// RtlAllocateHandle: a free entry of the table; none when it has none.
#[cfg(not(test))]
pub fn allocate_handle(table: &mut nt::HandleTable) -> Option<usize> {
    // SAFETY: ntdll's export, over an initialized table of kernel32's own; no index asked.
    Some(unsafe { nt::RtlAllocateHandle(table, core::ptr::null_mut()) }).filter(|&entry| entry != 0)
}

/// RtlFreeHandle: the table's entry in use at `entry` freed; whether it was one.
#[cfg(not(test))]
pub fn free_handle(table: &mut nt::HandleTable, entry: usize) -> bool {
    // SAFETY: ntdll's export, over an initialized table of kernel32's own; an address that is no
    // entry in use is refused, not followed.
    unsafe { nt::RtlFreeHandle(table, entry) != 0 }
}

/// RtlIsValidHandle: whether `entry` is an entry of the table in use.
#[cfg(not(test))]
pub fn is_valid_handle(table: &nt::HandleTable, entry: usize) -> bool {
    // SAFETY: as in `free_handle`.
    unsafe { nt::RtlIsValidHandle(table, entry) != 0 }
}
