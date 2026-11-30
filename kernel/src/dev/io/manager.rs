//! The I/O manager's state (its names, drivers, opens and stacks), its load lock, and its arena:
//! the blocks every driver, device, file object and IRP lives in.

use core::alloc::Layout;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicU32, Ordering};

use super::*;
use crate::block::lock::DeviceLock;
use crate::dev::loader::MappedImage;
use crate::dev::ntddk::*;
use crate::level::{self, High, LevelCell};
use crate::mem::heap::KernelHeap;
use crate::slots::{per_page, KernelId, Record, Slots};
use crate::sync::StaticBuf;

/// The arena's size: every driver's, device's, file object's and IRP's block.
const ARENA: usize = 256 * 1024;
/// How many drivers can be loaded at once.
const DRIVERS: usize = 16;

/// A loaded driver: its block (the DRIVER_OBJECT at its start), its image, and its name.
#[derive(Clone, Copy)]
pub(super) struct DriverSlot {
    pub(super) object: u32,
    pub(super) image: MappedImage,
    pub(super) name: ObName,
}

/// An open of a device: its FILE_OBJECT and the device, how many of its requests are in
/// their driver's hands, and whether its close waits for them.
#[derive(Clone, Copy)]
pub(super) struct FileSlot {
    pub(super) file_object: u32,
    pub(super) device: u32,
    pub(super) in_flight: u16,
    pub(super) closing: bool,
}

impl FileSlot {
    const FRESH: FileSlot = FileSlot {
        file_object: 0,
        device: 0,
        in_flight: 0,
        closing: false,
    };
}

// SAFETY: `write_fresh` writes a whole record.
unsafe impl Record for FileSlot {
    unsafe fn write_fresh(at: *mut Self, _: u32) {
        // SAFETY: the caller's contract.
        unsafe { at.write(Self::FRESH) };
    }
}

/// Device opens to a chunk: one page's worth.
const FILES_PER_CHUNK: usize = per_page::<FileSlot>();

type Files = Slots<FileSlot, KernelId<DeviceFileTag>, FILES_PER_CHUNK>;

// Measured: 12-byte records, 20-byte slots, 204 to a page.
const _: () = assert!(FILES_PER_CHUNK == 204 && Files::CHUNK_PAGES == 1);

pub(super) struct IoManager {
    heap: Option<KernelHeap>,
    pub(super) names: Namespace,
    pub(super) drivers: [Option<DriverSlot>; DRIVERS],
    /// The device opens: no cap but the u16 index (65,535) and memory, a chunk made outside
    /// the I/O manager's state as the opens need it (`record_open`, [`super::opens`]).
    pub(super) files: Files,
    pub(super) stacks: Stacks,
}

/// The I/O manager's state, at the high level as the registry's is: each use is a short
/// table operation, never a driver's call.
static IO: LevelCell<High, IoManager> = LevelCell::new(IoManager {
    heap: None,
    names: Namespace::new(),
    drivers: [None; DRIVERS],
    files: Slots::new(),
    stacks: Stacks::new(),
});

pub(super) fn with_io<R>(step: impl FnOnce(&mut IoManager) -> R) -> R {
    level::raised::<High, _>(|high| {
        let mut io = IO.get(high);
        let result = step(&mut io);
        NAMED.store(io.names.len() as u32, Ordering::Release);
        result
    })
}

/// How many names the I/O manager's directories bind, as its last use left them: read with no
/// lock by every file open, which asks the I/O manager only when a driver named something.
pub(super) static NAMED: AtomicU32 = AtomicU32::new(0);

#[repr(C, align(8))]
struct ArenaPool([u8; ARENA]);
static ARENA_POOL: StaticBuf<ArenaPool> = StaticBuf::new(ArenaPool([0; ARENA]));

/// The load lock: one load or unload at a time (its DriverEntry or its DriverUnload run as the
/// System process's worker), as Windows 2000 runs them in its worker. Neither a request nor an
/// open takes it; a driver's code holds no other lock of the I/O manager's.
static LOAD_LOCK: DeviceLock<()> = DeviceLock::new(());

/// The thread holding the load lock: its thread record's index plus one, 0 for none.
static LOADER: AtomicU32 = AtomicU32::new(0);

/// Run `body` holding the load lock (inside a critical region); at once when the running
/// thread holds it already (an unload a load's own call would lead to).
pub(super) fn serialized<R>(body: impl FnOnce() -> R) -> R {
    let me = u32::from(crate::sched::current_thread().index()) + 1;
    if LOADER.load(Ordering::Acquire) == me {
        return body();
    }
    crate::process::threads::critical_region(|| {
        LOAD_LOCK.with(|_| {
            LOADER.store(me, Ordering::Release);
            let result = body();
            LOADER.store(0, Ordering::Release);
            result
        })
    })
}

/// Start the I/O manager: its stacks' event, its load lock and its arena. Once, at boot.
///
/// The event is named first: the load lock's `init` and the arena's borrow of the I/O manager's
/// cell then publish it (their release), and every caller on any processor reaches the event only
/// after taking one of the two (a load takes the lock, a driver's stack is claimed in the cell).
pub fn init() {
    FREED.init();
    LOAD_LOCK.init();
    let pool = &mut ARENA_POOL.take().0;
    with_io(|io| io.heap = Some(KernelHeap::new(pool)));
}

/// A zeroed block of the arena: its address.
pub(super) fn allocate(bytes: usize) -> Option<u32> {
    let layout = Layout::from_size_align(bytes.max(8), 8).ok()?;
    let at = with_io(|io| {
        io.heap
            .as_mut()
            .expect("the I/O manager is started")
            .alloc(layout)
    })?;
    // SAFETY: the block is the arena's, `bytes` long, and no one else holds it yet.
    unsafe { core::ptr::write_bytes(at.as_ptr(), 0, bytes) };
    Some(at.as_ptr() as u32)
}

/// A block of the arena given back.
///
/// # Safety
///
/// `address` is a block [`allocate`] handed out, not given back since, which nothing uses again.
pub(super) unsafe fn release(address: u32) {
    let at = NonNull::new(address as usize as *mut u8).expect("a block's address");
    with_io(|io| {
        let heap = io.heap.as_mut().expect("the I/O manager is started");
        // SAFETY: the caller's contract.
        unsafe { heap.dealloc(at) }
    });
}

/// The structure at `address`: one of the I/O manager's blocks, or memory a driver handed it.
///
/// # Safety
///
/// `address` holds a `T` the caller may change: a block of the arena or a driver's own memory,
/// kernel memory every address space maps, which no program's pointer reaches.
pub(super) unsafe fn at<T>(address: u32) -> &'static mut T {
    // SAFETY: the caller's contract.
    unsafe { &mut *(address as usize as *mut T) }
}

/// The units at `address`, `count` of them: a driver's string or one of the I/O manager's.
///
/// # Safety
///
/// Unless null or empty, `address` holds `count` units of kernel memory (see [`at`]) that stay
/// unchanged while the slice is used.
unsafe fn units_at(address: u32, count: usize) -> &'static [u16] {
    if address == 0 || count == 0 {
        return &[];
    }
    // SAFETY: the caller's contract.
    unsafe { core::slice::from_raw_parts(address as usize as *const u16, count) }
}

/// A driver's UNICODE_STRING at `address`: its units.
///
/// # Safety
///
/// Unless null, `address` holds a UNICODE_STRING of kernel memory (see [`at`]) whose Buffer
/// holds its Length's bytes, both unchanged while the slice is used. An address from a driver is
/// unchecked, as on Windows: a bad one faults the kernel on the driver's behalf.
pub unsafe fn counted(address: u32) -> &'static [u16] {
    if address == 0 {
        return &[];
    }
    // SAFETY: the caller's contract: a UNICODE_STRING.
    let string = *unsafe { at::<UnicodeString>(address) };
    // SAFETY: the caller's contract: its Buffer holds Length bytes.
    unsafe { units_at(string.buffer, usize::from(string.length) / 2) }
}

/// A driver's NUL-terminated wide string at `address` (a PCWSTR): its units, at most 32767.
///
/// # Safety
///
/// Unless null, `address` holds units of kernel memory (see [`at`]) up to a NUL or 32767 of
/// them, unchanged while the slice is used. As [`counted`]'s, an address from a driver is
/// unchecked, as on Windows.
pub unsafe fn terminated(address: u32) -> &'static [u16] {
    if address == 0 {
        return &[];
    }
    let mut count = 0;
    let units = address as usize as *const u16;
    // SAFETY: the caller's contract: the string's units, read up to its NUL.
    while count < 0x7FFF && unsafe { units.wrapping_add(count).read() } != 0 {
        count += 1;
    }
    // SAFETY: the caller's contract: the units just read.
    unsafe { units_at(address, count) }
}

/// A driver's NUL-terminated byte string at `address`: its bytes, at most 4095.
///
/// # Safety
///
/// Unless null, `address` holds bytes of kernel memory (see [`at`]) up to a NUL or 4095 of
/// them, unchanged while the slice is used. As [`counted`]'s, an address from a driver is
/// unchecked, as on Windows.
pub unsafe fn bytes_terminated(address: u32) -> &'static [u8] {
    if address == 0 {
        return &[];
    }
    let mut count = 0;
    let bytes = address as usize as *const u8;
    // SAFETY: the caller's contract: the string's bytes, read up to its NUL.
    while count < 0xFFF && unsafe { bytes.wrapping_add(count).read() } != 0 {
        count += 1;
    }
    // SAFETY: the bytes just read.
    unsafe { core::slice::from_raw_parts(bytes, count) }
}

/// Copy `units` to `address`, and make the UNICODE_STRING at `string` count them (`room`
/// bytes of room).
///
/// # Safety
///
/// `string` holds a UNICODE_STRING and `address` room for `units`, both in a block of the
/// arena the caller may change (see [`at`]).
pub(super) unsafe fn place_string(string: u32, address: u32, units: &[u16], room: usize) {
    // SAFETY: the caller's contract: the units' room in the caller's block.
    unsafe {
        core::ptr::copy_nonoverlapping(units.as_ptr(), address as usize as *mut u16, units.len())
    };
    // SAFETY: the caller's contract: the string in the caller's block.
    *unsafe { at::<UnicodeString>(string) } = UnicodeString {
        length: (units.len() * 2) as u16,
        maximum_length: room as u16,
        buffer: address,
    };
}
