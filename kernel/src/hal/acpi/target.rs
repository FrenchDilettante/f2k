//! On target: the tables read at boot through the MMIO region, reported on COM1, and the copies
//! kept for the HAL (the APIC personality and the timer, keyboard and reset slices read them).
//!
//! Every read maps its range into the MMIO region (MmMapIoSpace's path, cached: the tables are
//! memory), runs over the bytes, and unmaps them again before it returns: no reference into table
//! memory outlives a read, so the ACPI reclaimable memory may be released once the walk is done.

use super::report::{report, Missing};
use super::rsdp;
use super::sdt::TableError;
use super::tables::{walk, Acpi, PhysicalMemory, PointerSource};
use crate::boot::handoff::{self, Firmware};
use crate::mem::dma;

/// Physical memory through the MMIO region, one mapping per read.
struct MmioWindow;

impl PhysicalMemory for MmioWindow {
    fn read<R>(
        &mut self,
        address: u64,
        len: usize,
        read: impl FnOnce(&[u8]) -> R,
    ) -> Result<R, TableError> {
        // Without PAE nothing above 4 GiB can be mapped, nor a range that crosses it.
        let end = address
            .checked_add(len as u64)
            .ok_or(TableError::Unreachable)?;
        if end > 1 << 32 {
            return Err(TableError::Unreachable);
        }
        if len == 0 {
            return Ok(read(&[]));
        }
        let bytes = u32::try_from(len).map_err(|_| TableError::TooLong)?;
        let va = dma::map_io_space(address, bytes, true).ok_or(TableError::Unreachable)?;
        // SAFETY: `map_io_space` just mapped the `len` bytes from `address` at `va`, in a run of
        // the MMIO region reserved to this mapping alone, so nothing else maps or unmaps those
        // pages while it lives, on any processor. The bytes are firmware memory (the tables, the
        // BIOS area), which no kernel or device code writes, so they hold still while borrowed. The
        // borrow cannot outlive the call: `R` is chosen before the slice's lifetime exists, so the
        // result cannot hold it, and the mapping is released only after `read` has returned.
        let result = read(unsafe { core::slice::from_raw_parts(va as usize as *const u8, len) });
        dma::unmap_io_space(va);
        Ok(result)
    }
}

/// The walk's result, set once by [`init`]: none when the machine has no usable tables.
static ACPI: crate::sync::InitOnce<Option<Acpi>> = crate::sync::InitOnce::new();

/// Read the tables (halmacpi's HalpSetupAcpiPhase0, before the interrupt controller is chosen): the
/// root pointer from the boot record, or on a BIOS boot without one the BIOS search; then the walk,
/// reported on COM1. Tables only: no AML is read and nothing is written to SMI_CMD, so the firmware
/// keeps the machine in legacy mode.
pub fn init() {
    let record = handoff::record();
    let mut memory = MmioWindow;
    let bad = |source| move |error| Missing::BadPointer(source, error);
    let result = match (record.rsdp, record.firmware) {
        (Some(pointer), _) => walk(&mut memory, PointerSource::Handoff, pointer.bytes())
            .map_err(bad(PointerSource::Handoff)),
        (None, Firmware::Bios) => match rsdp::find(&mut memory) {
            Some((at, bytes)) => {
                let source = PointerSource::BiosSearch(at);
                walk(&mut memory, source, &bytes).map_err(bad(source))
            }
            None => Err(Missing::NoPointer { searched: true }),
        },
        (None, Firmware::Uefi) => Err(Missing::NoPointer { searched: false }),
    };
    report(&result, |line| crate::klog!(Debug, "acpi", "acpi: {line}"));
    #[cfg(feature = "test-hooks")]
    if let Some(madt) = result
        .as_ref()
        .ok()
        .and_then(|acpi| acpi.madt.as_ref())
        .filter(|_| crate::boot::testhook::is(crate::boot::testhook::Hook::ApicSmoke))
    {
        crate::hw::lapic::smoke(madt.local_apic_address);
        crate::hw::ioapic::smoke(madt);
    }
    ACPI.set(result.ok());
}

/// The tables' copies; none before [`init`] or on a machine without ACPI tables.
pub fn found() -> Option<&'static Acpi> {
    if ACPI.is_set() {
        ACPI.get().as_ref()
    } else {
        None
    }
}
