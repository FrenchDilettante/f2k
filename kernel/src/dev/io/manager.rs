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

/// Start the I/O manager: its arena, its load lock and its stacks' event. Once, at boot.
pub fn init() {
    let pool = &mut ARENA_POOL.take().0;
    with_io(|io| io.heap = Some(KernelHeap::new(pool)));
    LOAD_LOCK.init();
    {
        let _masked = crate::pcr::pcr().mask_guard();
        // SAFETY: the one direct reach into the event (see the `Sync` impl): nothing waits on
        // it or sets it yet, and interrupts are masked for the reference's life.
        unsafe { (*FREED.0.get()).init() };
    }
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
pub(super) fn release(address: u32) {
    let at = NonNull::new(address as usize as *mut u8).expect("a block's address");
    with_io(|io| {
        io.heap
            .as_mut()
            .expect("the I/O manager is started")
            .dealloc(at)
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
fn units_at(address: u32, count: usize) -> &'static [u16] {
    if address == 0 || count == 0 {
        return &[];
    }
    // SAFETY: kernel memory a driver or the arena holds (see `at`), `count` units long.
    unsafe { core::slice::from_raw_parts(address as usize as *const u16, count) }
}

/// A driver's UNICODE_STRING at `address`: its units.
pub fn counted(address: u32) -> &'static [u16] {
    if address == 0 {
        return &[];
    }
    // SAFETY: a driver's UNICODE_STRING (see `at`).
    let string = unsafe { *at::<UnicodeString>(address) };
    units_at(string.buffer, usize::from(string.length) / 2)
}

/// A driver's NUL-terminated wide string at `address` (a PCWSTR): its units, at most 32767.
pub fn terminated(address: u32) -> &'static [u16] {
    if address == 0 {
        return &[];
    }
    let mut count = 0;
    // SAFETY: a driver's string (see `at`), read up to its NUL.
    while count < 0x7FFF && unsafe { *(address as usize as *const u16).add(count) } != 0 {
        count += 1;
    }
    units_at(address, count)
}

/// A driver's NUL-terminated byte string at `address`: its bytes, at most 4095.
pub fn bytes_terminated(address: u32) -> &'static [u8] {
    if address == 0 {
        return &[];
    }
    let mut count = 0;
    // SAFETY: a driver's string (see `at`), read up to its NUL.
    while count < 0xFFF && unsafe { *(address as usize as *const u8).add(count) } != 0 {
        count += 1;
    }
    // SAFETY: the bytes just read.
    unsafe { core::slice::from_raw_parts(address as usize as *const u8, count) }
}

/// Copy `units` to `address`, and make the UNICODE_STRING at `string` count them (`room`
/// bytes of room).
pub(super) fn place_string(string: u32, address: u32, units: &[u16], room: usize) {
    // SAFETY: both are the caller's block (see `at`), the units' room inside it.
    unsafe {
        core::ptr::copy_nonoverlapping(units.as_ptr(), address as usize as *mut u16, units.len());
        *at::<UnicodeString>(string) = UnicodeString {
            length: (units.len() * 2) as u16,
            maximum_length: room as u16,
            buffer: address,
        };
    }
}
