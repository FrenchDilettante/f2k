//! A process's virtual memory: allocated, freed, protected, queried, read and written.

use super::seam::{checked, out_pointer, written, Destination, NtStatus, Source};
use crate::edge::Out;
use crate::nt;

/// NtAllocateVirtualMemory in a process: `size` bytes at `base` (anywhere for zero) of the type and
/// protection; the base and size settled on.
pub fn allocate_virtual_memory(
    process: u32,
    base: usize,
    size: usize,
    kind: u32,
    protect: u32,
) -> Result<(usize, usize), NtStatus> {
    let (mut base, mut size) = (base, size);
    // SAFETY: ntdll's export, over the locals above.
    checked(unsafe {
        nt::NtAllocateVirtualMemory(process, &raw mut base, 0, &raw mut size, kind, protect)
    })?;
    Ok((base, size))
}

/// MEM_RELEASE: a whole reservation given back.
const MEM_RELEASE: u32 = 0x8000;

/// NtFreeVirtualMemory in a process: the reservation at `base` released whole (a release that
/// fails leaves it, as nothing more can be done for it).
pub fn free_virtual_memory(process: u32, base: usize) {
    let (mut base, mut size) = (base, 0usize);
    // SAFETY: ntdll's export, over the locals above.
    unsafe { nt::NtFreeVirtualMemory(process, &raw mut base, &raw mut size, MEM_RELEASE) };
}

/// NtFreeVirtualMemory in a process, of either kind (MEM_RELEASE, MEM_DECOMMIT): the pages of
/// `[base, base + size)`, or a whole reservation for a release of size zero.
pub fn free_virtual_memory_range(
    process: u32,
    base: usize,
    size: usize,
    kind: u32,
) -> Result<(), NtStatus> {
    let (mut base, mut size) = (base, size);
    // SAFETY: ntdll's export, over the locals above.
    checked(unsafe { nt::NtFreeVirtualMemory(process, &raw mut base, &raw mut size, kind) })
}

/// NtProtectVirtualMemory in a process, the old protection written where the caller asked: the
/// service probes `old` before anything changes (a missing one is its access violation).
pub fn protect_virtual_memory_reporting(
    process: u32,
    base: usize,
    size: usize,
    protect: u32,
    old: Option<&mut Out<'_, u32>>,
) -> Result<(), NtStatus> {
    let (mut base, mut size) = (base, size);
    // SAFETY: ntdll's export, over the locals above and the caller's old protection (which the
    // service probes) or null.
    checked(unsafe {
        nt::NtProtectVirtualMemory(
            process,
            &raw mut base,
            &raw mut size,
            protect,
            out_pointer(old),
        )
    })
}

/// MemoryBasicInformation, NtQueryVirtualMemory's class 0.
const MEMORY_BASIC_INFORMATION: u32 = 0;

/// NtQueryVirtualMemory: the MEMORY_BASIC_INFORMATION of a process's pages from `address` into
/// the destination (the service probes it); the structure's size.
pub fn query_virtual_memory(
    process: u32,
    address: usize,
    destination: Destination,
) -> Result<usize, NtStatus> {
    // SAFETY: ntdll's export: the service probes the destination (kernel32's own bytes, or its
    // caller's under the export's contract).
    written(|returned| unsafe {
        nt::NtQueryVirtualMemory(
            process,
            address,
            MEMORY_BASIC_INFORMATION,
            destination.address as *mut u8,
            destination.length,
            returned,
        )
    })
}

/// NtProtectVirtualMemory in a process: the pages of `[base, base + size)` given the protection;
/// the protection they had.
pub fn protect_virtual_memory(
    process: u32,
    base: usize,
    size: usize,
    protect: u32,
) -> Result<u32, NtStatus> {
    let (mut base, mut size, mut old) = (base, size, 0);
    // SAFETY: ntdll's export, over the locals above.
    checked(unsafe {
        nt::NtProtectVirtualMemory(process, &raw mut base, &raw mut size, protect, &raw mut old)
    })?;
    Ok(old)
}

/// NtReadVirtualMemory: a process's bytes at `address` into the destination, the count written
/// where asked (the service writes it, or leaves it, as it does).
pub fn read_virtual_memory(
    process: u32,
    address: usize,
    destination: Destination,
    count: Option<&mut Out<'_, u32>>,
) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export: the service probes the destination (kernel32's own bytes, or its
    // caller's under the export's contract) and the count.
    checked(unsafe {
        nt::NtReadVirtualMemory(
            process,
            address,
            destination.address as *mut u8,
            destination.length as u32,
            out_pointer(count),
        )
    })
}

/// NtWriteVirtualMemory: the source's bytes into a process at `address`, the count written where
/// asked.
pub fn write_virtual_memory(
    process: u32,
    address: usize,
    source: Source,
    count: Option<&mut Out<'_, u32>>,
) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export: the service probes the source (kernel32's own bytes, or its caller's
    // under the export's contract) and the count.
    checked(unsafe {
        nt::NtWriteVirtualMemory(
            process,
            address,
            source.address as *const u8,
            source.length as u32,
            out_pointer(count),
        )
    })
}

/// NtFlushInstructionCache: a process's instruction cache over `[address, address + length)` made
/// to see the writes to its memory.
pub fn flush_instruction_cache(
    process: u32,
    address: usize,
    length: usize,
) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export, over plain values: the service reads no memory.
    checked(unsafe { nt::NtFlushInstructionCache(process, address, length as u32) })
}
