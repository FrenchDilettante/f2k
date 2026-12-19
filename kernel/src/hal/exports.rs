//! The hal.dll-named entry points over the internal [`Hal`] interface: the export surface a
//! Windows 2000 driver imports from hal.dll, catalogued in `kernel/hal_exports.toml`, each record
//! implemented (`native`) or a stub whose reason names the slice that lands it (the APIC/MP slice).
//!
//! On target each record's body is the stdcall `f2k_export_<name>` symbol in [`symbols`], kept in
//! the link by the generated `HAL_EXPORTS` table (`.rodata.hal_exports`), where the `.sys` loader
//! resolves hal.dll imports by the spec's names. Off target the bodies are the plain functions,
//! generic over the port-I/O seam ([`super::Io`]) or the [`Hal`] trait, so the host tests run them
//! against simulated registers and a fake platform:
//!
//! - **Port and register access** ([`io`]): READ_PORT_*/WRITE_PORT_* and READ_REGISTER_*/
//!   WRITE_REGISTER_*, single and buffer forms.
//! - **Interrupts:** [`get_interrupt_vector`] (over the routing table, [`crate::dev::routing`]) and
//!   the enable/disable over the [`Hal`] trait.
//! - **Clock/RTC:** [`query_real_time_clock`], [`set_time_increment`], [`query_time_increment`].
//! - **Bus data:** HalGetBusData/HalSetBusData over the PCI config seam ([`crate::hw::pci`]).
//! - **IRQL:** `KeGetCurrentIrql`, the processor's level as its PCR keeps it.
//! - **DMA and MMIO:** HalAllocateCommonBuffer/HalFreeCommonBuffer and `MmMapIoSpace` over
//!   [`crate::mem::dma`] (contiguous common buffers from the pool, MMIO mapped into the reserved
//!   region).
//! - The stubs: `HalRequestIpi`, `HalStartNextProcessor`, each failing the way the export fails.

// The symbol wrappers call these on target; the host tests call them directly.
#![cfg_attr(not(test), allow(dead_code))]

use core::ffi::c_void;

use super::{Hal, INPUT_FREQUENCY_HZ};
use crate::dev::routing;
#[cfg(target_arch = "x86")]
use crate::hw::pci;
use crate::interrupt::irql::Irql;
use crate::interrupt::VectorTable;
use crate::mem::dma;

mod io;
// Reached only from the target's code (the export entries below, the on-target drivers);
// host builds name nothing through it.
#[cfg_attr(not(target_arch = "x86"), allow(unused_imports))]
pub use io::*;

// --- The public contract's types and constants --------------------------------------------------

/// The documented `INTERFACE_TYPE` values the vector query takes.
pub const INTERFACE_INTERNAL: i32 = 0;
pub const INTERFACE_ISA: i32 = 1;
pub const INTERFACE_PCI_BUS: i32 = 5;

/// The documented `KINTERRUPT_MODE` values.
pub const LEVEL_SENSITIVE: i32 = 0;
pub const LATCHED: i32 = 1;

/// The documented `TIME_FIELDS`: eight CSHORTs (signed), rtl's one definition.
pub use rtl::time::TimeFields;

// --- Interrupts ---------------------------------------------------------------------------------

/// HalGetInterruptVector's core, over a personality's line query: the system vector, the IRQL and
/// the affinity of bus interrupt level `level` (the standard PC's [`routing::line_vector`], the
/// ACPI PC's allocation, `crate::hal::query_line` choosing on target). Every interface type
/// translates the same way, on any bus number: the level is the ISA line, and the vector argument
/// is not consulted — a PCI driver passes its function's InterruptLine as both (halvec's capture,
/// tests/hal/halvec/output.txt: `isa`, `internal` and `pci` map levels 0-15 alike, "the same
/// vector and IRQL as Isa's for the line"; `absent`: PCIBus bus 255, Isa bus 1, Eisa and
/// MicroChannel level 5 all answer vector 0x35 at IRQL 22). A level past the band fails: vector
/// 0, IRQL 0, affinity 0.
pub fn get_interrupt_vector(
    query: impl Fn(u8) -> Option<routing::LineVector>,
    _interface_type: i32,
    _bus: u32,
    level: u32,
    _vector: u32,
) -> (u8, Irql, u32) {
    match u8::try_from(level).ok().and_then(query) {
        Some(line) => (line.vector, line.irql, line.affinity),
        None => (0, Irql(0), 0),
    }
}

/// HalEnableSystemInterrupt's core: unmask the vector's line, when an interrupt object is
/// connected to it in `table` — an unconnected line stays masked (the interrupt core's
/// invariant: its stub must never be reached), so the enable is refused (false). False too when
/// the platform cannot unmask it. Windows 2000's own caller is the interrupt connect, after the
/// object is in place.
pub fn enable_system_interrupt<H: Hal>(hal: &H, table: &VectorTable, vector: u8) -> bool {
    table.has_object(vector) && hal.enable_system_interrupt(vector)
}

/// HalDisableSystemInterrupt's core: mask the vector's line. The IRQL the caller names is the
/// level the line was connected at; masking the line needs nothing of it.
pub fn disable_system_interrupt<H: Hal>(hal: &H, vector: u8, _irql: Irql) {
    hal.disable_system_interrupt(vector)
}

// --- Interval clock and real-time clock ---------------------------------------------------------

/// HalQueryRealTimeClock's core: the clock's date and time as `TIME_FIELDS`; `None` when the
/// clock reads no valid date.
pub fn query_real_time_clock<H: Hal>(hal: &H) -> Option<TimeFields> {
    hal.query_real_time_clock().map(|time| TimeFields {
        year: time.year as i16,
        month: time.month as i16,
        day: time.day as i16,
        hour: time.hour as i16,
        minute: time.minute as i16,
        second: time.second as i16,
        milliseconds: 0,
        weekday: 0,
    })
}

/// KeQueryTimeIncrement's core, beside HalSetTimeIncrement's: the clock time increment in 100 ns
/// units — the interval timer's period in effect ([`crate::interrupt::clock`] owns the rate, set
/// from the timer period programmed at boot), the same value HalSetTimeIncrement returns.
pub fn query_time_increment<H: Hal>(hal: &H) -> u32 {
    let clocks = hal.interval_timer_period() as u64;
    ((clocks * 10_000_000 + INPUT_FREQUENCY_HZ as u64 / 2) / INPUT_FREQUENCY_HZ as u64) as u32
}

/// HalSetTimeIncrement's core: the contract returns the increment actually set, which the caller
/// (KeSetTimeIncrement's) takes as the clock's new rate. F2K's interval clock
/// ([`crate::interrupt::clock`]) owns the rate — its tick math and the performance counter's
/// within-tick scale are set from the timer period it programmed at boot — so the request is
/// declined: the timer is left as programmed, and the increment returned is that period in 100
/// ns units (the captured 100 144 on this platform), the one actually in effect.
pub fn set_time_increment<H: Hal>(hal: &H, _desired: u32) -> u32 {
    query_time_increment(hal)
}

/// HalSetRealTimeClock's stub: false. The CMOS write path lands with the clock slice that
/// needs it (hw::rtc today only reads).
pub fn set_real_time_clock(_time_fields: &TimeFields) -> bool {
    false
}

// --- DMA and MMIO mapping -----------------------------------------------------------------------

/// HalAllocateCommonBuffer's core, over the DMA seams ([`crate::mem::dma`]): a physically
/// contiguous common buffer of `length` bytes, with its bus address written to
/// `logical_address`. Returns the buffer's virtual pointer, or null (with a zero logical
/// address) when none could be made.
pub fn allocate_common_buffer(
    store: &mut impl dma::CommonBufferStore,
    bus: &impl dma::DmaBus,
    registry: &mut impl dma::CommonBufferTable,
    length: u32,
    logical_address: *mut u64,
) -> *mut c_void {
    write_common_buffer(
        dma::allocate_common_buffer(store, bus, registry, length),
        logical_address,
    )
}

/// The allocation's answer as the export hands it out: the virtual pointer returned, the bus
/// address written to `logical_address` (null and zero for none).
fn write_common_buffer(
    record: Option<dma::CommonBuffer>,
    logical_address: *mut u64,
) -> *mut c_void {
    match record {
        Some(record) => {
            if !logical_address.is_null() {
                // SAFETY: the caller names the out-parameter.
                unsafe { *logical_address = record.bus };
            }
            record.va as *mut c_void
        }
        None => {
            if !logical_address.is_null() {
                // SAFETY: as above.
                unsafe { *logical_address = 0 };
            }
            core::ptr::null_mut()
        }
    }
}

/// HalFreeCommonBuffer's core: free the common buffer named by `length`, `logical_address` (the
/// bus address the allocation wrote out) and `virtual_address` (the pointer it returned); an
/// unknown name frees nothing.
pub fn free_common_buffer(
    store: &mut impl dma::CommonBufferStore,
    registry: &mut impl dma::CommonBufferTable,
    length: u32,
    logical_address: u64,
    virtual_address: *mut c_void,
) {
    dma::free_common_buffer(
        store,
        registry,
        length,
        logical_address,
        virtual_address as usize as u32,
    );
}

/// HalGetDmaAlignmentRequirement: 1 on x86 — no alignment requirement past the natural one.
pub fn get_dma_alignment_requirement() -> u32 {
    1
}

/// MmMapIoSpace's core over the MMIO allocator: map `number_of_bytes` of physical memory from
/// `physical_address` into the reserved MMIO region, page by page through `map_page` (virtual
/// page, physical page, the cache flag). Returns the virtual address naming the exact first byte,
/// or null when the range does not fit.
pub fn mm_map_io_space(
    mmio: &mut dma::MmioMappings,
    physical_address: u64,
    number_of_bytes: u32,
    cache_enable: bool,
    map_page: impl FnMut(u32, crate::mem::phys::PhysAddr, bool),
) -> *mut c_void {
    mmio.map(physical_address, number_of_bytes, cache_enable, map_page)
        .map_or(core::ptr::null_mut(), |va| va as *mut c_void)
}

// --- Multi-processor: the stubs -----------------------------------------------------------------

/// HalRequestIpi's stub: nothing. The APIC slice lands it: the IPI through the local APIC's
/// interrupt command register, to the processors in `mask`.
pub fn request_ipi(_mask: u32) {}

/// HalStartNextProcessor's stub: false. The APIC/MP slice lands it: starting the next processor
/// through its local APIC.
pub fn start_next_processor(_loader_block: *mut c_void, _processor_state: *mut c_void) -> bool {
    false
}

// --- The target's bodies ------------------------------------------------------------------------

/// The hal.dll-named entry points as symbols: each spec record's `f2k_export_<name>`, stdcall,
/// over the real port space and the kernel's platform. The generated `HAL_EXPORTS` table below
/// keeps every one of them in the link.
#[cfg(target_arch = "x86")]
mod symbols {
    use super::*;
    use crate::hal::{Ports, PLATFORM};

    /// One entry point: the symbol the spec's record names, calling the body above. A body over a
    /// driver's buffer (`with view = buffer(buf, count) =>`) has the buffer as a slice first.
    macro_rules! entry {
        ($name:ident($($arg:ident: $ty:ty),* $(,)?) -> $ret:ty = unsafe $body:expr) => {
            #[no_mangle]
            pub extern "stdcall" fn $name($($arg: $ty),*) -> $ret {
                // SAFETY: the export's contract: the driver names its own mapped registers.
                unsafe { $body }
            }
        };
        ($name:ident($($arg:ident: $ty:ty),* $(,)?) -> $ret:ty =
            with $view:ident = $make:ident($buf:ident, $count:ident) => unsafe $body:expr) => {
            #[no_mangle]
            pub extern "stdcall" fn $name($($arg: $ty),*) -> $ret {
                // SAFETY: the export's contract: the driver names its own buffer.
                let $view = unsafe { $make($buf, $count) };
                // SAFETY: the export's contract: the driver names its own mapped registers.
                unsafe { $body }
            }
        };
        ($name:ident($($arg:ident: $ty:ty),* $(,)?) -> $ret:ty =
            with $view:ident = $make:ident($buf:ident, $count:ident) => $body:expr) => {
            #[no_mangle]
            pub extern "stdcall" fn $name($($arg: $ty),*) -> $ret {
                // SAFETY: the export's contract: the driver names its own buffer.
                let $view = unsafe { $make($buf, $count) };
                $body
            }
        };
        ($name:ident($($arg:ident: $ty:ty),* $(,)?) -> $ret:ty = $body:expr) => {
            #[no_mangle]
            pub extern "stdcall" fn $name($($arg: $ty),*) -> $ret {
                $body
            }
        };
    }

    /// A driver's buffer as a slice, empty when the pointer is null; unchecked, as Windows takes
    /// it.
    ///
    /// # Safety
    ///
    /// A non-null `pointer` names `count` writable elements of the driver's own, aligned, that
    /// nothing else reaches until the export returns.
    unsafe fn buffer<'a, T>(pointer: *mut T, count: u32) -> &'a mut [T] {
        if pointer.is_null() {
            &mut []
        } else {
            // SAFETY: the caller's contract.
            unsafe { core::slice::from_raw_parts_mut(pointer, count as usize) }
        }
    }

    /// A driver's const buffer as a slice, empty when the pointer is null.
    ///
    /// # Safety
    ///
    /// A non-null `pointer` names `count` readable elements of the driver's own, aligned, that
    /// nothing writes until the export returns.
    unsafe fn const_buffer<'a, T>(pointer: *const T, count: u32) -> &'a [T] {
        if pointer.is_null() {
            &[]
        } else {
            // SAFETY: the caller's contract.
            unsafe { core::slice::from_raw_parts(pointer, count as usize) }
        }
    }

    entry!(f2k_export_READ_PORT_UCHAR(port: *const u8) -> u8 =
        read_port_uchar(&mut Ports, port as u16));
    entry!(f2k_export_READ_PORT_USHORT(port: *const u16) -> u16 =
        read_port_ushort(&mut Ports, port as u16));
    entry!(f2k_export_READ_PORT_ULONG(port: *const u32) -> u32 =
        read_port_ulong(&mut Ports, port as u16));
    entry!(f2k_export_WRITE_PORT_UCHAR(port: *mut u8, value: u8) -> () =
        write_port_uchar(&mut Ports, port as u16, value));
    entry!(f2k_export_WRITE_PORT_USHORT(port: *mut u16, value: u16) -> () =
        write_port_ushort(&mut Ports, port as u16, value));
    entry!(f2k_export_WRITE_PORT_ULONG(port: *mut u32, value: u32) -> () =
        write_port_ulong(&mut Ports, port as u16, value));
    entry!(f2k_export_READ_PORT_BUFFER_UCHAR(port: *const u8, buf: *mut u8, count: u32) -> () =
        with view = buffer(buf, count) => read_port_buffer_uchar(&mut Ports, port as u16, view));
    entry!(f2k_export_READ_PORT_BUFFER_USHORT(port: *const u16, buf: *mut u16, count: u32) -> () =
        with view = buffer(buf, count) => read_port_buffer_ushort(&mut Ports, port as u16, view));
    entry!(f2k_export_READ_PORT_BUFFER_ULONG(port: *const u32, buf: *mut u32, count: u32) -> () =
        with view = buffer(buf, count) => read_port_buffer_ulong(&mut Ports, port as u16, view));
    entry!(f2k_export_WRITE_PORT_BUFFER_UCHAR(port: *mut u8, buf: *const u8, count: u32) -> () =
        with view = const_buffer(buf, count) => write_port_buffer_uchar(&mut Ports, port as u16, view));
    entry!(f2k_export_WRITE_PORT_BUFFER_USHORT(port: *mut u16, buf: *const u16, count: u32) -> () =
        with view = const_buffer(buf, count) => write_port_buffer_ushort(&mut Ports, port as u16, view));
    entry!(f2k_export_WRITE_PORT_BUFFER_ULONG(port: *mut u32, buf: *const u32, count: u32) -> () =
        with view = const_buffer(buf, count) => write_port_buffer_ulong(&mut Ports, port as u16, view));

    entry!(f2k_export_READ_REGISTER_UCHAR(register: *const u8) -> u8 =
        unsafe read_register_uchar(register));
    entry!(f2k_export_READ_REGISTER_USHORT(register: *const u16) -> u16 =
        unsafe read_register_ushort(register));
    entry!(f2k_export_READ_REGISTER_ULONG(register: *const u32) -> u32 =
        unsafe read_register_ulong(register));
    entry!(f2k_export_WRITE_REGISTER_UCHAR(register: *mut u8, value: u8) -> () =
        unsafe write_register_uchar(register, value));
    entry!(f2k_export_WRITE_REGISTER_USHORT(register: *mut u16, value: u16) -> () =
        unsafe write_register_ushort(register, value));
    entry!(f2k_export_WRITE_REGISTER_ULONG(register: *mut u32, value: u32) -> () =
        unsafe write_register_ulong(register, value));
    entry!(f2k_export_READ_REGISTER_BUFFER_UCHAR(register: *const u8, buf: *mut u8, count: u32) -> () =
        with view = buffer(buf, count) => unsafe read_register_buffer_uchar(register, view));
    entry!(f2k_export_READ_REGISTER_BUFFER_USHORT(register: *const u16, buf: *mut u16, count: u32) -> () =
        with view = buffer(buf, count) => unsafe read_register_buffer_ushort(register, view));
    entry!(f2k_export_READ_REGISTER_BUFFER_ULONG(register: *const u32, buf: *mut u32, count: u32) -> () =
        with view = buffer(buf, count) => unsafe read_register_buffer_ulong(register, view));
    entry!(f2k_export_WRITE_REGISTER_BUFFER_UCHAR(register: *mut u8, buf: *const u8, count: u32) -> () =
        with view = const_buffer(buf, count) => unsafe write_register_buffer_uchar(register, view));
    entry!(f2k_export_WRITE_REGISTER_BUFFER_USHORT(register: *mut u16, buf: *const u16, count: u32) -> () =
        with view = const_buffer(buf, count) => unsafe write_register_buffer_ushort(register, view));
    entry!(f2k_export_WRITE_REGISTER_BUFFER_ULONG(register: *mut u32, buf: *const u32, count: u32) -> () =
        with view = const_buffer(buf, count) => unsafe write_register_buffer_ulong(register, view));

    entry!(f2k_export_HalGetInterruptVector(
        interface_type: i32, bus: u32, level: u32, vector: u32,
        irql: *mut u8, affinity: *mut u32,
    ) -> u32 = {
        let (vector, line_irql, affinity_out) = get_interrupt_vector(
            crate::hal::query_line, interface_type, bus, level, vector);
        if !irql.is_null() {
            // SAFETY: the caller names the out-parameter.
            unsafe { *irql = line_irql.0 };
        }
        if !affinity.is_null() {
            // SAFETY: as above.
            unsafe { *affinity = affinity_out };
        }
        vector as u32
    });
    // The level and the trigger mode are the kernel's to honor at connect; the export enables
    // the line of a connected object.
    entry!(f2k_export_HalEnableSystemInterrupt(vector: u32, _irql: u8, _mode: i32) -> bool =
        enable_system_interrupt(&*PLATFORM, crate::interrupt::table(), vector as u8));
    // VOID HalDisableSystemInterrupt(ULONG Vector, KIRQL Irql): the level by value.
    entry!(f2k_export_HalDisableSystemInterrupt(vector: u32, irql: u8) -> () =
        disable_system_interrupt(&*PLATFORM, vector as u8, Irql(irql)));

    entry!(f2k_export_HalQueryRealTimeClock(time_fields: *mut TimeFields) -> bool = {
        match query_real_time_clock(&*PLATFORM) {
            Some(fields) => {
                if !time_fields.is_null() {
                    // SAFETY: the caller names the out-parameter.
                    unsafe { *time_fields = fields };
                }
                true
            }
            None => false,
        }
    });
    entry!(f2k_export_HalSetRealTimeClock(time_fields: *const TimeFields) -> bool = {
        if time_fields.is_null() {
            return false;
        }
        // SAFETY: the caller names its fields.
        set_real_time_clock(unsafe { &*time_fields })
    });
    entry!(f2k_export_HalSetTimeIncrement(desired_increment: u32) -> u32 =
        set_time_increment(&*PLATFORM, desired_increment));

    // One bus (the PCI bus), so the adapter names nothing; x86 bus-master DMA is coherent with
    // the caches, so the buffer stays cached and the cache flag changes nothing here.
    entry!(f2k_export_HalAllocateCommonBuffer(
        _adapter: *mut c_void, length: u32, logical_address: *mut u64, _cache_enabled: bool,
    ) -> *mut c_void = write_common_buffer(dma::allocate(length), logical_address));
    // VOID HalFreeCommonBuffer(PADAPTER_OBJECT, ULONG Length, PHYSICAL_ADDRESS LogicalAddress,
    // PVOID VirtualAddress, BOOLEAN CacheEnabled): the logical address by value (8 bytes), so
    // the callee pops 24 bytes.
    entry!(f2k_export_HalFreeCommonBuffer(
        _adapter: *mut c_void, length: u32, logical_address: u64, virtual_address: *mut c_void,
        _cache_enabled: bool,
    ) -> () = dma::free(length, logical_address, virtual_address as u32));
    entry!(f2k_export_HalGetDmaAlignmentRequirement() -> u32 = get_dma_alignment_requirement());

    entry!(f2k_export_HalGetBusData(
        bus_data_type: i32, bus: u32, slot: u32, buf: *mut u8, length: u32,
    ) -> u32 = with data = buffer(buf, length) => {
        let mut cfg = pci::PortsConfig::new(Ports);
        pci::get_bus_data(&mut cfg, pci::devices(), bus_data_type, bus, slot, data)
    });
    entry!(f2k_export_HalSetBusData(
        bus_data_type: i32, bus: u32, slot: u32, buf: *const u8, length: u32,
    ) -> u32 = with data = const_buffer(buf, length) => {
        let mut cfg = pci::PortsConfig::new(Ports);
        pci::set_bus_data(&mut cfg, pci::devices(), bus_data_type, bus, slot, data)
    });
    entry!(f2k_export_HalGetBusDataByOffset(
        bus_data_type: i32, bus: u32, slot: u32, buf: *mut u8, offset: u32, length: u32,
    ) -> u32 = with data = buffer(buf, length) => {
        let mut cfg = pci::PortsConfig::new(Ports);
        pci::get_bus_data_by_offset(&mut cfg, pci::devices(), bus_data_type, bus, slot, data, offset)
    });
    entry!(f2k_export_HalSetBusDataByOffset(
        bus_data_type: i32, bus: u32, slot: u32, buf: *const u8, offset: u32, length: u32,
    ) -> u32 = with data = const_buffer(buf, length) => {
        let mut cfg = pci::PortsConfig::new(Ports);
        pci::set_bus_data_by_offset(&mut cfg, pci::devices(), bus_data_type, bus, slot, data, offset)
    });

    entry!(f2k_export_MmMapIoSpace(
        physical_address: u64, number_of_bytes: u32, cache_enable: bool,
    ) -> *mut c_void = dma::map_io_space(physical_address, number_of_bytes, cache_enable)
        .map_or(core::ptr::null_mut(), |va| va as *mut c_void));

    entry!(f2k_export_KeGetCurrentIrql() -> u8 = crate::pcr::pcr().current().0);

    entry!(f2k_export_HalRequestIpi(mask: u32) -> () = request_ipi(mask));
    entry!(f2k_export_HalStartNextProcessor(
        loader_block: *mut c_void, processor_state: *mut c_void,
    ) -> bool = start_next_processor(loader_block, processor_state));
}

// The generated table keeping every spec body in the link and pairing it with its export name
// (kernel/hal_exports.toml → OUT_DIR/hal_exports.rs), on target.
#[cfg(target_arch = "x86")]
include!(concat!(env!("OUT_DIR"), "/hal_exports.rs"));

/// A hal.dll import's resolution: the entry point `name` imports from hal.dll, as the generated
/// table holds it — the spec's name with the body's address. None when the name is not on the
/// surface. Export names compare exactly (they are case-sensitive).
#[cfg(target_arch = "x86")]
pub fn export_address(name: &str) -> Option<*const ()> {
    HAL_EXPORTS
        .0
        .iter()
        .find(|(export_name, _)| *export_name == name)
        .map(|(_, address)| *address)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::vec::Vec;

    use super::*;
    use crate::hal::CivilTime;
    use crate::interrupt::irql::Irql;

    /// A fake platform: the interrupt steps logged, a fixed clock reading and timer period.
    struct FakePlatform {
        log: RefCell<Vec<(&'static str, u8)>>,
        time: Option<CivilTime>,
        period: u16,
        set_increment: RefCell<Option<u32>>,
    }

    impl FakePlatform {
        fn new() -> Self {
            FakePlatform {
                log: RefCell::new(Vec::new()),
                time: Some(CivilTime {
                    year: 2026,
                    month: 11,
                    day: 12,
                    hour: 9,
                    minute: 41,
                    second: 7,
                }),
                period: 11_949,
                set_increment: RefCell::new(None),
            }
        }
    }

    impl Hal for FakePlatform {
        fn level_irqls(&self) -> crate::level::LevelIrqls {
            crate::level::LevelIrqls::STANDARD_PC
        }

        fn initialize_interrupts(&self) {}

        fn begin_system_interrupt(&self, _vector: u8) -> bool {
            true
        }

        fn end_system_interrupt(&self, _vector: u8) {}

        fn enable_system_interrupt(&self, vector: u8) -> bool {
            self.log.borrow_mut().push(("enable", vector));
            true
        }

        fn disable_system_interrupt(&self, vector: u8) {
            self.log.borrow_mut().push(("disable", vector));
        }

        fn system_interrupt_enabled(&self, _vector: u8) -> bool {
            true
        }

        fn system_interrupt_requested(&self, _vector: u8) -> bool {
            false
        }

        fn interrupts_in_service_clear(&self) -> bool {
            true
        }

        fn with_lines_masked<R>(&self, f: impl FnOnce() -> R) -> R {
            f()
        }

        fn set_time_increment(&self, increment: u32) {
            *self.set_increment.borrow_mut() = Some(increment);
        }

        fn interval_timer_count(&self) -> u16 {
            0
        }

        fn interval_timer_period(&self) -> u16 {
            self.period
        }

        fn query_real_time_clock(&self) -> Option<CivilTime> {
            self.time
        }

        fn graphics_mode_set(&self) -> bool {
            false
        }
    }

    /// The vector query, as halvec's capture (tests/hal/halvec/output.txt) answers it: on
    /// `isa`, `internal` and `pci`, level n (passed as both level and vector, as the fixture and
    /// PCI drivers pass the InterruptLine) is vector 0x30 + n at IRQL 27 - n with the active
    /// processors' affinity, the cascade level 2 vector 0x00 at IRQL 25; on `absent`, PCIBus bus
    /// 255, Isa bus 1, Eisa and MicroChannel level 5 are vector 0x35 at IRQL 22. A level past
    /// the band fails with a zero affinity.
    #[test]
    fn the_vector_query_matches_the_halvec_capture() {
        const EISA: i32 = 2;
        const MICRO_CHANNEL: i32 = 3;
        for interface in [INTERFACE_ISA, INTERFACE_INTERNAL, INTERFACE_PCI_BUS] {
            for level in 0..16u32 {
                let expected_vector = if level == 2 { 0x00 } else { 0x30 + level as u8 };
                assert_eq!(
                    get_interrupt_vector(routing::line_vector, interface, 0, level, level),
                    (
                        expected_vector,
                        Irql(27 - level as u8),
                        crate::processors::active()
                    ),
                    "interface {interface} level {level}"
                );
            }
        }
        for (interface, bus) in [
            (INTERFACE_PCI_BUS, 255),
            (INTERFACE_ISA, 1),
            (EISA, 0),
            (MICRO_CHANNEL, 0),
        ] {
            assert_eq!(
                get_interrupt_vector(routing::line_vector, interface, bus, 5, 5),
                (0x35, Irql(22), crate::processors::active()),
                "interface {interface} bus {bus}"
            );
        }
        // The vector argument is not a slot: a PCI query by line answers for the line alone.
        assert_eq!(
            get_interrupt_vector(routing::line_vector, INTERFACE_PCI_BUS, 0, 11, 0x0B),
            get_interrupt_vector(routing::line_vector, INTERFACE_ISA, 0, 11, 11)
        );
        // The boot-set active processors, as KeQueryActiveProcessors reports them: halvec's bit 0.
        assert_eq!(crate::processors::active(), 1);

        let (vector, irql, affinity) =
            get_interrupt_vector(routing::line_vector, INTERFACE_ISA, 0, 16, 16);
        assert_eq!((vector, affinity), (0, 0), "a line past the band fails");
        assert_eq!(irql, Irql(0));
        assert_eq!(
            get_interrupt_vector(routing::line_vector, INTERFACE_ISA, 0, 0x100 + 5, 5).2,
            0,
            "a level past a byte is past the band, not wrapped"
        );
    }

    /// An object that serves nothing, for the enable's connected vector.
    fn idle_service(_object: &crate::interrupt::InterruptObject, _context: usize) -> bool {
        false
    }

    /// The enable unmasks only a line an interrupt object is connected to (an unconnected line
    /// stays masked: the enable is refused, the platform never asked); the disable takes the
    /// IRQL by value and masks the line.
    #[test]
    fn enable_refuses_an_unconnected_line_and_disable_reaches_the_platform() {
        use crate::interrupt::{self as core_interrupts, InterruptObject};
        let platform = FakePlatform::new();
        let table = VectorTable::zeroed();
        assert!(
            !enable_system_interrupt(&platform, &table, 0x3A),
            "no object on the line"
        );
        assert!(platform.log.borrow().is_empty(), "the line stays masked");

        let mut object = InterruptObject::zeroed();
        core_interrupts::initialize(
            &mut object,
            idle_service,
            0,
            0x3A,
            Irql(17),
            Irql(17),
            true,
            false,
        );
        let object: &'static InterruptObject = Box::leak(Box::new(object));
        let mut controller = crate::hal::SystemInterrupts(&platform);
        assert!(table.connect(object, &mut controller));
        platform.log.borrow_mut().clear();

        assert!(enable_system_interrupt(&platform, &table, 0x3A));
        assert!(
            !enable_system_interrupt(&platform, &table, 0x3B),
            "the neighbour has none"
        );
        disable_system_interrupt(&platform, 0x3A, Irql(17));
        assert_eq!(
            *platform.log.borrow(),
            [("enable", 0x3A), ("disable", 0x3A)]
        );
    }

    /// TIME_FIELDS is eight CSHORTs: 16 bytes of signed fields, as ntdll's conversions read it.
    #[test]
    fn time_fields_are_eight_signed_shorts() {
        assert_eq!(core::mem::size_of::<TimeFields>(), 16);
        let fields = TimeFields {
            weekday: -1,
            ..TimeFields::default()
        };
        assert!(fields.weekday < 0, "CSHORT is signed");
    }

    /// The clock: the RTC reading maps to TIME_FIELDS, and the time increment is declined — the
    /// timer left as the clock programmed it — and reports the period in effect in 100 ns units
    /// (irql's capture, tests/hal/irql/output.txt `ticks`: "the time increment: 100144").
    #[test]
    fn the_clock_and_rtc_queries_run_over_the_platform() {
        let platform = FakePlatform::new();
        let fields = query_real_time_clock(&platform).expect("the fake clock reads a date");
        assert_eq!(
            fields,
            TimeFields {
                year: 2026,
                month: 11,
                day: 12,
                hour: 9,
                minute: 41,
                second: 7,
                milliseconds: 0,
                weekday: 0,
            }
        );

        // The fake's period is the captured divisor 11_949: its period is the captured 100_144
        // in 100 ns units, whatever was asked, and the timer is not reprogrammed.
        for desired in [10_000, 100_000, 100_144, 200_000] {
            assert_eq!(set_time_increment(&platform, desired), 100_144);
        }
        assert_eq!(
            *platform.set_increment.borrow(),
            None,
            "the timer left alone"
        );

        let mut no_clock = FakePlatform::new();
        no_clock.time = None;
        assert_eq!(query_real_time_clock(&no_clock), None);
        assert!(!set_real_time_clock(&fields), "the stub fails");
        assert_eq!(get_dma_alignment_requirement(), 1);
    }

    /// KeQueryTimeIncrement answers the period in effect in 100 ns units — the same value
    /// HalSetTimeIncrement returns, whatever rate was asked, and unchanged across the calls
    /// (halclock's capture, tests/hal/halclock/output.txt `increment`: the relations between the
    /// calls, not absolute rates).
    #[test]
    fn the_time_increment_query_answers_the_period_in_effect() {
        let platform = FakePlatform::new();
        // The fake's period is the captured divisor 11_949: 100_144 in 100 ns units.
        assert_eq!(query_time_increment(&platform), 100_144);
        for desired in [10_000, 100_144, 200_000] {
            assert_eq!(
                set_time_increment(&platform, desired),
                query_time_increment(&platform),
                "asked {desired}"
            );
        }
        assert_eq!(
            *platform.set_increment.borrow(),
            None,
            "the timer left alone"
        );
        // Another period answers its own conversion, still the same value both calls return.
        let mut other = FakePlatform::new();
        other.period = 4_777;
        assert_eq!(
            query_time_increment(&other),
            set_time_increment(&other, 15_625)
        );
        assert_ne!(
            query_time_increment(&other),
            query_time_increment(&platform)
        );
    }

    /// A fake DMA bus: every page of the fake pool translates to the frame of the same number.
    struct FakeBus;

    impl dma::DmaBus for FakeBus {
        fn translate(&self, va: u32) -> Option<u64> {
            let page = va & !(crate::mem::paging::PAGE_SIZE - 1);
            (page >= 0xFEC0_0000 && page < 0xFF00_0000).then(|| va as u64)
        }
    }

    /// A fake common-buffer store: one block at a time from the fake pool, recorded on release.
    struct FakeStore {
        released: Vec<dma::CommonBuffer>,
    }

    impl dma::CommonBufferStore for FakeStore {
        fn allocate(&mut self, bytes: usize) -> Option<u32> {
            if bytes > 0x4000 {
                return None;
            }
            Some(0xFEC0_0000)
        }

        fn release(&mut self, buffer: &dma::CommonBuffer) {
            self.released.push(*buffer);
        }
    }

    /// The DMA and MMIO bodies run over the seams: a common buffer comes back with its bus address
    /// in the out-parameter and frees by its length, logical address and virtual address (all
    /// three of HalFreeCommonBuffer's names), an MMIO range maps into the reserved region page by
    /// page, and the failures return the exports' failure values. The remaining stubs fail the
    /// way their exports fail.
    #[test]
    fn the_dma_and_mmio_bodies_run_over_their_seams() {
        let bus = FakeBus;
        let mut store = FakeStore {
            released: Vec::new(),
        };
        let mut registry = dma::CommonBufferRegistry::new();

        let mut logical = 0xFFFF_FFFF_FFFF_FFFFu64;
        let buffer = allocate_common_buffer(&mut store, &bus, &mut registry, 0x2000, &mut logical);
        assert_eq!(buffer as u32, 0xFEC0_0000);
        assert_eq!(logical, 0xFEC0_0000, "the bus address of the first byte");

        // A failed allocation returns null with a zero logical address.
        let mut logical = 0xFFFFu64;
        let failed = allocate_common_buffer(&mut store, &bus, &mut registry, 0x8000, &mut logical);
        assert!(failed.is_null());
        assert_eq!(logical, 0);

        // The wrong virtual address names no buffer; the right one frees it.
        free_common_buffer(
            &mut store,
            &mut registry,
            0x2000,
            0xFEC0_0000,
            0xFEC0_1000 as *mut c_void,
        );
        assert!(store.released.is_empty());
        free_common_buffer(&mut store, &mut registry, 0x2000, 0xFEC0_0000, buffer);
        assert_eq!(store.released.len(), 1);
        assert_eq!(registry.len(), 0);

        // MmMapIoSpace maps the range page by page and hands out the exact byte's address.
        let region = crate::mem::layout::Region {
            start: 0xC280_0000,
            entries: 2,
        };
        let mut mmio = dma::MmioMappings::new(region);
        let mut pages = Vec::new();
        let va = mm_map_io_space(&mut mmio, 0xE000_0800, 0x1000, false, |va, phys, cache| {
            pages.push((va, phys.get(), cache))
        });
        assert_eq!(va as u32, 0xC280_0800);
        assert_eq!(
            pages,
            [
                (0xC280_0000, 0xE000_0000, false),
                (0xC280_1000, 0xE000_1000, false)
            ]
        );
        assert!(mm_map_io_space(&mut mmio, 0x1_0000_0000, 0x1000, false, |_, _, _| ()).is_null());

        // The multi-processor stubs fail the way their exports fail.
        request_ipi(0xFFFF_FFFF);
        assert!(!start_next_processor(
            core::ptr::null_mut(),
            core::ptr::null_mut()
        ));
    }

    /// The target bodies' signatures are the documented prototypes', argument for argument (the
    /// stdcall callee pops what the caller pushed): HalDisableSystemInterrupt takes the IRQL by
    /// value (8 bytes popped), and HalFreeCommonBuffer the logical address by value and the
    /// virtual address (4 + 4 + 8 + 4 + 4 = 24 bytes popped). The spec's records agree.
    #[test]
    fn the_interrupt_and_dma_prototypes_are_the_documented_ones() {
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let source = std::fs::read_to_string(manifest.join("src/hal/exports.rs")).unwrap();
        let spec = std::fs::read_to_string(manifest.join("hal_exports.toml")).unwrap();
        let squeezed = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        let source = squeezed(&source);
        assert!(
            source.contains("f2k_export_HalDisableSystemInterrupt(vector: u32, irql: u8) -> ()")
        );
        assert!(source.contains(
            "f2k_export_HalFreeCommonBuffer( _adapter: *mut c_void, length: u32, \
             logical_address: u64, virtual_address: *mut c_void, _cache_enabled: bool, ) -> ()"
        ));
        assert!(spec.contains(r#"args = ["u32 Vector", "u32 Irql"]"#));
        assert!(spec.contains(
            r#"args = ["ptr Adapter", "u32 Length", "u64 LogicalAddress", "ptr VirtualAddress", "boolean CacheEnabled"]"#
        ));
    }

    /// The catalog and the bodies agree: every record in kernel/hal_exports.toml with an impl has
    /// a name, a group, and exactly one of a native body or a stub with a nonempty reason naming
    /// its work, and its `f2k_export_<body>` symbol is defined in this file. A record without an
    /// impl is catalogued from the platform's table: no body, no group, nothing to check.
    #[test]
    fn every_implemented_entry_point_has_its_body_here() {
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let spec_text =
            std::fs::read_to_string(manifest.join("hal_exports.toml")).expect("the spec reads");
        let source_text =
            std::fs::read_to_string(manifest.join("src/hal/exports.rs")).expect("this file reads");

        let quoted = |line: &str, key: &str| -> Option<String> {
            let at = line.find(key)? + key.len();
            let rest = line[at..].trim_start();
            let rest = rest.strip_prefix('"')?;
            let end = rest.find('"')?;
            Some(rest[..end].to_string())
        };

        let mut groups = Vec::new();
        let mut records: Vec<(String, String, Option<String>, Option<String>)> = Vec::new();
        // (name, group, native body, stub reason)
        let mut current: Option<(String, String, Option<String>, Option<String>)> = None;
        for line in spec_text.lines() {
            let line = line.trim();
            if line.starts_with("[[group]]") {
                current = None;
            } else if line.starts_with("[[export]]") {
                if let Some(record) = current.take() {
                    records.push(record);
                }
                current = Some((String::new(), String::new(), None, None));
            } else if let Some(record) = current.as_mut() {
                if let Some(name) = quoted(line, "name = ") {
                    record.0 = name;
                } else if let Some(group) = quoted(line, "group = ") {
                    record.1 = group;
                } else if let Some(body) = quoted(line, "native = ") {
                    record.2 = Some(body);
                } else if let Some(reason) = quoted(line, "stub = ") {
                    record.3 = Some(reason);
                }
            } else if let Some(key) = quoted(line, "key = ") {
                groups.push(key);
            }
        }
        if let Some(record) = current.take() {
            records.push(record);
        }

        assert!(
            records.len() >= 30,
            "the surface carries its families: {}",
            records.len()
        );
        let mut names = Vec::new();
        for (name, group, native, stub) in &records {
            assert!(!name.is_empty(), "every record names its export");
            if native.is_none() && stub.is_none() {
                continue; // catalogued: no impl, so no group and no body
            }
            assert!(groups.contains(group), "{name}: unknown group {group:?}");
            assert!(
                native.is_some() ^ stub.is_some(),
                "{name}: exactly one of implemented (native) or stub-with-named-work"
            );
            if let Some(reason) = stub {
                assert!(!reason.is_empty(), "{name}: the stub names its work");
            }
            let body = native.clone().unwrap_or_else(|| name.clone());
            let symbol = format!("f2k_export_{body}");
            assert!(
                source_text.contains(&symbol),
                "{name}: its body {symbol} is defined in hal/exports.rs"
            );
            names.push(name.clone());
        }
        let mut deduped = names.clone();
        deduped.sort();
        deduped.dedup();
        assert_eq!(names.len(), deduped.len(), "the export names are unique");
    }
}
