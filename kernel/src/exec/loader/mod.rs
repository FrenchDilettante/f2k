//! Kernel-side image loader: run a PE32 file from the boot volume as the user process, or build a
//! process another process creates.
//!
//! [`load_path`] reads the program's file off the boot volume by its path into a raw-file staging
//! buffer; [`load_image`] then parses it, checks that its preferred base places it clear of the
//! system's fixed user regions, stages the in-memory image, maps ntdll ([`map_ntdll`]), maps the
//! image's pages at the preferred base with their final protections, and returns the entry point:
//! the caller enters the process as its main thread, which the scheduler starts at kernel32's
//! BaseProcessStartThunk ([`locate_process_start`] finds it at boot).
//!
//! [`load_section`] builds a process from an image section instead (NtCreateProcess, behind
//! kernel32's CreateProcess): the same address space a boot's program starts with — ntdll, the
//! shared data page, the TEB region, the PEB — with the image an image section's view (its file's
//! one image segment, as every other process's view of it), and no thread. What a boot's program
//! gets from the kernel besides — its process parameters, its environment block, its main
//! thread's stack, its TEB — a created process gets from its creator, as on Windows 2000: kernel32
//! allocates and writes the first three in it (the lowest free addresses, Windows 2000's
//! 0x00010000, 0x00020000 and 0x00030000, which the address space leaves free), and its first
//! thread's creation (NtCreateThread) maps its TEB.
//!
//! The kernel maps the image and ntdll alone, as Windows 2000's does, and snaps no import: ntdll's
//! process initialization, the main thread's first user-mode work, loads every DLL the image
//! imports from the volume, kernel32 included, and snaps them (an image section's view per DLL,
//! `nt::section`, page by page: [`Image::map_page`], through the same parse and page protections).
//! Images are never relocated: an image maps at its preferred base or is refused.
//!
//! Quirk: the file and the image are built in staging buffers — borrowed statics, not stack frames
//! — because the loader runs on the small boot stack. The stagings are one set, so loads take
//! turns: the loader lock ([`LOADER`]) holds them for a load's whole use, a lock a thread waits on
//! (a load reads the disk under it). The boot's loads run on the idle thread, which cannot wait: it
//! is the only loader while it loads, so the lock is always free for it.
//!
//! A refusal is a [`LoadError`]: what went wrong, for the boot's COM1 line, and the status a
//! service answers with ([`LoadError::status`]). A refused load leaves nothing behind.

use core::fmt;

use crate::exec::pe::{Image, Protection, Reject};
use crate::fs::fat32::lookup::{lookup, LookupError};
use crate::fs::fat32::read::read;
use crate::fs::fat32::volume::Volume;
use crate::status::*;

/// The raw-file staging size: the largest file the loader reads. Room for the era's system binaries
/// (a few hundred KiB each); the corpus's biggest fixture file is 0x7000 bytes.
const FILE_STAGING_SIZE: usize = 0x8_0000;

/// Why a program's file could not be read off the volume.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileError {
    /// The path did not resolve; `on_the_way` when it failed before the file itself (a directory
    /// the path goes through is missing, or is a file).
    Lookup {
        error: LookupError,
        on_the_way: bool,
    },
    /// The path names a directory.
    Directory,
    /// The file (its size in bytes) is larger than the raw staging buffer.
    TooLarge(u32),
    /// The chain read failed: corruption, or the device.
    Read(NtStatus),
}

impl FileError {
    /// The status an open of the program's file fails with, as Windows' open reports it: a missing
    /// file STATUS_OBJECT_NAME_NOT_FOUND, a missing directory on the way (or a file there)
    /// STATUS_OBJECT_PATH_NOT_FOUND, a malformed name STATUS_OBJECT_NAME_INVALID, a directory
    /// STATUS_FILE_IS_A_DIRECTORY, a file larger than the staging STATUS_SECTION_TOO_BIG (see
    /// [`LoadError::status`]), and a failed read its own status.
    pub fn status(&self) -> NtStatus {
        match *self {
            FileError::Lookup {
                error: LookupError::NotFound | LookupError::NotADirectory,
                on_the_way: true,
            } => STATUS_OBJECT_PATH_NOT_FOUND,
            FileError::Lookup {
                error: LookupError::NotFound | LookupError::NotADirectory,
                on_the_way: false,
            } => STATUS_OBJECT_NAME_NOT_FOUND,
            FileError::Lookup { error, .. } => error.status(),
            FileError::Directory => STATUS_FILE_IS_A_DIRECTORY,
            FileError::TooLarge(_) => STATUS_SECTION_TOO_BIG,
            FileError::Read(status) => status,
        }
    }
}

impl fmt::Display for FileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            FileError::Lookup { error, .. } => write!(
                f,
                "lookup failed ({:?}, status {:#010x})",
                error,
                error.status().0
            ),
            FileError::Directory => write!(f, "a directory, not a file"),
            FileError::TooLarge(size) => write!(
                f,
                "{} bytes exceed the file staging ({} bytes)",
                size, FILE_STAGING_SIZE
            ),
            FileError::Read(status) => write!(f, "read failed (status {:#010x})", status.0),
        }
    }
}

/// Read the file at `path` (root-relative, see the FAT path layer) into the start of `buffer`,
/// which bounds the size accepted. Returns the file's length.
pub fn read_image_file(
    volume: &mut Volume,
    path: &[u8],
    buffer: &mut [u8],
) -> Result<usize, FileError> {
    let file = match lookup(volume, path) {
        Ok(file) => file,
        Err(error) => {
            let on_the_way = failed_on_the_way(volume, path, error);
            return Err(FileError::Lookup { error, on_the_way });
        }
    };
    if file.directory {
        return Err(FileError::Directory);
    }
    if file.size as usize > buffer.len() {
        return Err(FileError::TooLarge(file.size));
    }
    let status = read(volume, &file, buffer);
    if !status.is_success() {
        return Err(FileError::Read(status));
    }
    Ok(file.size as usize)
}

/// Whether a lookup of `path` that failed with `error` failed on the way to the file rather than at
/// the file: a path continuing past a file always does, and a missing component does unless the
/// directory the file would be in exists (looked up again, on this failure path alone).
fn failed_on_the_way(volume: &mut Volume, path: &[u8], error: LookupError) -> bool {
    match error {
        LookupError::NotADirectory => true,
        LookupError::NotFound => match path.iter().rposition(|&byte| byte == b'\\') {
            None => false,
            Some(separator) => {
                !matches!(lookup(volume, &path[..separator]), Ok(parent) if parent.directory)
            }
        },
        _ => false,
    }
}

/// Why a program did not load. A refusal leaves nothing behind: the checks that refuse an image run
/// before its process is created, and a process whose creation is refused is undone.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LoadError {
    /// The program's file could not be read off the boot volume.
    File(FileError),
    /// No volume is mounted.
    NoVolume,
    /// The bytes are no program this loader accepts.
    Rejected(Reject),
    /// The image (its size) is larger than the image staging.
    TooBig(u32),
    /// The image's range at its preferred base covers a system region (named).
    Conflict {
        base: u32,
        size: u32,
        region: &'static str,
    },
    /// The process could not be created (see [`crate::process::Process::start`]).
    Process(NtStatus),
}

impl LoadError {
    /// The status the refusal answers with: the file's (see [`FileError::status`]); a missing
    /// volume STATUS_OBJECT_PATH_NOT_FOUND (a path through a drive that is not there); a rejected
    /// image STATUS_INVALID_IMAGE_FORMAT, as an image section's create answers it; an image (or a
    /// file) larger than the staging STATUS_SECTION_TOO_BIG, the loader's own limit answered as an
    /// image section answers one larger than its frame tables; an image whose preferred base
    /// conflicts with a system region STATUS_CONFLICTING_ADDRESSES, as an image view's map answers
    /// a base another region holds (images are never relocated); and a refused process creation
    /// its own.
    pub fn status(&self) -> NtStatus {
        match *self {
            LoadError::File(error) => error.status(),
            LoadError::NoVolume => STATUS_OBJECT_PATH_NOT_FOUND,
            LoadError::Rejected(_) => STATUS_INVALID_IMAGE_FORMAT,
            LoadError::TooBig(_) => STATUS_SECTION_TOO_BIG,
            LoadError::Conflict { .. } => STATUS_CONFLICTING_ADDRESSES,
            LoadError::Process(status) => status,
        }
    }

    /// The refusal as the boot reports it on COM1 (after the `F2K: ` prefix), the program's file
    /// named by its volume `path`.
    pub fn report<'a>(&'a self, path: &'a [u8]) -> impl fmt::Display + 'a {
        Report { error: self, path }
    }
}

/// A service answers a refused load with its status.
impl From<LoadError> for NtStatus {
    fn from(error: LoadError) -> NtStatus {
        error.status()
    }
}

/// A refusal's COM1 report (see [`LoadError::report`]).
struct Report<'a> {
    error: &'a LoadError,
    path: &'a [u8],
}

impl fmt::Display for Report<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let shown = core::str::from_utf8(self.path).unwrap_or("(not ASCII)");
        match *self.error {
            LoadError::File(error) => write!(f, "image file {} not loaded: {}", shown, error),
            LoadError::NoVolume => write!(f, "image file {} not loaded: no boot volume", shown),
            LoadError::Rejected(reject) => {
                write!(f, "image rejected by the loader: {:?}", reject)
            }
            LoadError::TooBig(size) => write!(
                f,
                "image rejected by the loader: image {:#x} exceeds the staging {:#x}",
                size, STAGING_SIZE
            ),
            LoadError::Conflict { base, size, region } => write!(
                f,
                "image rejected by the loader: [{:#010x}, {:#010x}) covers the {}",
                base,
                base as u64 + size as u64,
                region
            ),
            LoadError::Process(NtStatus(status)) => {
                write!(f, "process not created (status {:#010x})", status)
            }
        }
    }
}

/// The image staging size: the largest in-memory image the loader accepts. Twice the file
/// staging: an image's uninitialized data takes room in memory, none in its file (the toolhelp
/// fixture's static entry arrays make its image 0x8D000 bytes, from a 0x9000-byte file).
const STAGING_SIZE: usize = 0x10_0000;

/// The largest ntdll image the staging holds.
#[cfg(target_arch = "x86")]
const DLL_STAGING_SIZE: usize = 0x4_0000;

/// The pages ntdll's image may span: what the staging holds.
#[cfg(target_arch = "x86")]
const DLL_PAGES: usize = DLL_STAGING_SIZE / crate::mem::paging::PAGE_SIZE as usize;

/// The loader's stagings (see the module doc): reached only through the loader lock
/// ([`with_stagings`]).
#[cfg(target_arch = "x86")]
struct Stagings {
    /// The program's file as read off the volume.
    file: crate::mem::paging::Aligned<[u8; FILE_STAGING_SIZE]>,
    /// The program's in-memory image.
    image: crate::mem::paging::Aligned<[u8; STAGING_SIZE]>,
    /// ntdll's image while its pages are made (the program's image is staged separately).
    dll: crate::mem::paging::Aligned<[u8; DLL_STAGING_SIZE]>,
}

/// ntdll's pages, made once at boot ([`prepare_system_dlls`]): its frames, page by page — the
/// kernel's, every process mapping them as one more holder. Read, never changed, after the boot.
#[cfg(target_arch = "x86")]
static NTDLL_FRAMES: crate::sync::InitOnce<[crate::mem::phys::PhysAddr; DLL_PAGES]> =
    crate::sync::InitOnce::new();

/// The loader lock and the stagings it holds: one load at a time uses the stagings. A wait lock
/// (see [`crate::block::lock`]): a load waits on the disk while it holds it.
#[cfg(target_arch = "x86")]
static LOADER: crate::block::lock::DeviceLock<Stagings> =
    crate::block::lock::DeviceLock::new(Stagings {
        file: crate::mem::paging::Aligned([0; FILE_STAGING_SIZE]),
        image: crate::mem::paging::Aligned([0; STAGING_SIZE]),
        dll: crate::mem::paging::Aligned([0; DLL_STAGING_SIZE]),
    });

/// Run `body` on the stagings, holding the loader lock: a thread waits while another load holds
/// it, inside a critical region (a load blocks on the disk under the lock, and a termination waits
/// for the lock's release). The idle thread never waits: it loads only when no other load can be
/// under way — the boot's loads, before any process thread runs, and the reap step's, the only
/// loader there is today — so the lock is free for it.
///
/// # Panics
///
/// The idle thread finds the lock held, or `body` loads again (the lock it holds).
#[cfg(target_arch = "x86")]
fn with_stagings<R>(body: impl FnOnce(&mut Stagings) -> R) -> R {
    assert!(
        !crate::sched::idle::on_idle_thread() || LOADER.is_free(),
        "the idle thread loads only while no other load holds the loader lock"
    );
    crate::process::threads::critical_region(|| LOADER.with(body))
}

/// Read the program file at `path` into the start of `buffer` through the general volume
/// ([`crate::fs::volume`]): the loaded driver's mounted volume once the boot wiring handed one
/// over, else the bootstrap volume's — the one current copy of the file the file services see.
/// None when no volume is mounted. The seam the host tests drive (fs::volume's host side): a
/// read reverted to `with_boot_volume` would not compile there.
#[cfg(any(target_arch = "x86", test))]
fn read_program_file(path: &[u8], buffer: &mut [u8]) -> Option<Result<usize, FileError>> {
    crate::fs::volume::with_volume(|volume| read_image_file(volume, path, buffer))
}

/// Load the program at `path` on the general volume as a new process (see [`load_image`]), with
/// `command_line` as what its GetCommandLineA reports and `leg` the boot's program it runs as (none
/// for a child), and return the process and its entry point; a file that cannot be read is
/// refused, as a rejected image is. The read blocks on the disk, under the loader lock: a thread
/// waits for its completion, the idle thread halts between interrupts until it completes.
#[cfg(target_arch = "x86")]
pub fn load_path(
    path: &[u8],
    name: &'static str,
    command_line: &[u8],
    leg: Option<u32>,
) -> Result<(&'static crate::process::Process, u32), LoadError> {
    with_stagings(|stagings| {
        let read = read_program_file(path, &mut stagings.file.0[..]);
        let length = read.ok_or(LoadError::NoVolume)?.map_err(LoadError::File)?;
        load_image(
            &stagings.file.0[..length],
            &mut stagings.image.0,
            path,
            name,
            command_line,
            leg,
        )
    })
}

/// A fixed user region: its name, its start, its end.
type SystemRegion = (&'static str, u32, u32);

/// The fixed user regions the kernel makes for a boot's program alone, in address order: its
/// environment block, its process parameters and its main thread's stack, the whole reservation
/// (1 MiB, committed on demand below its two top pages, see `user::stack`). A process another
/// process creates gets these from its creator (see the module notes): its address space leaves
/// them free.
const BOOT_REGIONS: [SystemRegion; 3] = {
    use crate::user::{PARAMS_PAGE, USER_STACK_BASE, USER_STACK_TOP};
    const PAGE: u32 = crate::mem::paging::PAGE_SIZE;
    [
        (
            "environment block",
            crate::user::params::ENVIRONMENT_BLOCK,
            crate::user::params::ENVIRONMENT_BLOCK
                + crate::user::params::ENVIRONMENT_BLOCK_PAGES * PAGE,
        ),
        (
            "process parameters",
            PARAMS_PAGE,
            PARAMS_PAGE + crate::user::params::PAGES * PAGE,
        ),
        ("main thread stack", USER_STACK_BASE, USER_STACK_TOP),
    ]
};

/// The fixed user regions every process's address space holds from its creation, in address
/// order: ntdll's image, the main thread's TEB, the PEB, the shared data page. A created thread's
/// TEB is a region of its own, placed below them at its creation (`user::reserve_teb`).
const PROCESS_REGIONS: [SystemRegion; 4] = {
    use crate::exec::modules::{NTDLL_BASE, NTDLL_SIZE};
    use crate::user::{PEB_PAGE, TEB_PAGE};
    const PAGE: u32 = crate::mem::paging::PAGE_SIZE;
    [
        ("ntdll.dll image", NTDLL_BASE, NTDLL_BASE + NTDLL_SIZE),
        ("main thread TEB", TEB_PAGE, TEB_PAGE + PAGE),
        ("process environment block", PEB_PAGE, PEB_PAGE + PAGE),
        (
            SHARED_DATA_REGION,
            crate::user::shared::USER_ADDRESS,
            crate::user::shared::USER_ADDRESS + PAGE,
        ),
    ]
};

/// A boot's program's fixed user regions, in address order, as (name, start, end): its image may
/// cover none of them. Images map at their preferred base (nothing is relocated), so one that
/// would land on a region is refused, not moved.
fn system_regions() -> impl Iterator<Item = &'static SystemRegion> {
    BOOT_REGIONS.iter().chain(PROCESS_REGIONS.iter())
}

/// The shared data page's name among the system regions (KUSER_SHARED_DATA, read-only).
const SHARED_DATA_REGION: &str = "shared data";

/// The first system region that an image of `size` bytes at `base` would cover, if any.
pub fn system_region_overlapping(base: u32, size: u32) -> Option<&'static str> {
    let (start, end) = (base as u64, base as u64 + size as u64);
    system_regions()
        .find(|&&(_, region_start, region_end)| {
            start < region_end as u64 && (region_start as u64) < end
        })
        .map(|&(name, ..)| name)
}

/// A page's protection, as a query reports it: the combined access of the sections in it (an
/// image's writable pages are copy-on-write, PAGE_WRITECOPY until written, as Windows 2000 maps
/// them); uncovered pages (the header page) are read-only.
pub(crate) fn page_protect(image: &Image<'_>, page_rva: u32) -> u32 {
    use crate::mem::vm::{
        PAGE_EXECUTE,
        PAGE_EXECUTE_READ,
        PAGE_EXECUTE_WRITECOPY,
        PAGE_READONLY,
        PAGE_WRITECOPY,
    };
    let end = page_rva + crate::mem::paging::PAGE_SIZE;
    let mut access = Protection::default();
    for s in image.sections() {
        if s.virtual_address < end && page_rva < s.virtual_address + image.extent(&s) {
            access |= s.protection();
        }
    }
    match (access.read, access.write, access.execute) {
        (_, true, true) => PAGE_EXECUTE_WRITECOPY,
        (true, false, true) => PAGE_EXECUTE_READ,
        (false, false, true) => PAGE_EXECUTE,
        (_, true, false) => PAGE_WRITECOPY,
        // A section granting nothing still reads: no-access image pages are not served.
        (_, false, false) => PAGE_READONLY,
    }
}

/// Record a boot's program's address space as a query reports it: the image of `image_size` bytes
/// at `image_base` (one allocation, its pages carrying their sections' protections), and the areas
/// the kernel maps itself, ntdll's image among them (a MEM_IMAGE allocation, as the program's
/// own). Every user page the kernel maps lies in one of these regions; the DLLs ntdll loads are
/// views it maps itself.
pub fn seed_regions(space: &mut crate::mem::vm::AddressSpace, image_base: u32, image_size: u32) {
    use crate::mem::vm::{Kind, Region, PAGE_EXECUTE_WRITECOPY};
    space
        .insert(Region {
            base: image_base,
            size: image_size.next_multiple_of(crate::mem::paging::PAGE_SIZE),
            alloc_protect: PAGE_EXECUTE_WRITECOPY,
            kind: Kind::Image,
        })
        .expect("a fresh address space takes the image");
    seed_system_regions(space, system_regions());
}

/// Record the areas every process's address space holds from its creation (see
/// [`PROCESS_REGIONS`]): a process another process creates, whose image is a view and whose
/// parameters, environment and stack its creator allocates.
pub fn seed_process_regions(space: &mut crate::mem::vm::AddressSpace) {
    seed_system_regions(space, PROCESS_REGIONS.iter());
}

/// Record `regions` in `space`, each its own allocation: ntdll's a MEM_IMAGE one, the shared data
/// page read-only, the rest read-write. The process's own regions (see [`PROCESS_REGIONS`]) but
/// ntdll's are [`Kind::System`](crate::mem::vm::Kind::System): the kernel maps their pages (a new
/// thread's TEB among them), and no program changes them; a boot's program's other regions are
/// its own private memory.
fn seed_system_regions<'a>(
    space: &mut crate::mem::vm::AddressSpace,
    regions: impl Iterator<Item = &'a SystemRegion>,
) {
    use crate::mem::vm::{Kind, Region, PAGE_EXECUTE_WRITECOPY, PAGE_READWRITE};
    for &(name, start, end) in regions {
        let image = name.ends_with(".dll image");
        let alloc_protect = match name {
            _ if image => PAGE_EXECUTE_WRITECOPY,
            SHARED_DATA_REGION => crate::mem::vm::PAGE_READONLY,
            _ => PAGE_READWRITE,
        };
        space
            .insert(Region {
                base: start,
                size: end - start,
                alloc_protect,
                kind: match name {
                    _ if image => Kind::Image,
                    _ if PROCESS_REGIONS.iter().any(|&(own, ..)| own == name) => Kind::System,
                    _ => Kind::Private,
                },
            })
            .expect("the system regions are disjoint from each other and the image");
    }
}

/// Make ntdll's pages (`exec::modules`), once, before the first process: the image staged from its
/// embedded file (it imports nothing: nothing to snap), then copied into frames of the kernel's,
/// one per page. Readies the loader lock first: this is the loader's first use.
#[cfg(target_arch = "x86")]
pub fn prepare_system_dlls() {
    use crate::mem::paging::{self, PAGE_SIZE};
    LOADER.init();
    let dll = &crate::exec::modules::NTDLL;
    let image = dll.image();
    assert!(
        image.size_of_image() as usize <= DLL_STAGING_SIZE,
        "{} exceeds the DLL staging",
        dll.file_name
    );
    with_stagings(|stagings| {
        let staging = &mut stagings.dll.0[..image.size_of_image() as usize];
        staging.fill(0);
        image
            .map_into(dll.file, staging)
            .unwrap_or_else(|reject| panic!("{} does not map: {reject:?}", dll.file_name));
        // The pages are made with interrupts masked throughout: no interrupt's work allocates a
        // frame between two of ntdll's.
        let _masked = crate::pcr::pcr().mask_guard();
        let mut frames = [crate::mem::phys::PhysAddr::ZERO; DLL_PAGES];
        for page in 0..image.size_of_image().div_ceil(PAGE_SIZE) {
            let offset = (page * PAGE_SIZE) as usize;
            let end = (offset + PAGE_SIZE as usize).min(staging.len());
            let frame = paging::allocate_frame_phys();
            paging::init_frame(frame, 0, &staging[offset..end]);
            frames[page as usize] = frame;
        }
        NTDLL_FRAMES.set(frames);
    });
}

/// Find kernel32's BaseProcessStartThunk, once, before the first process: kernel32.dll read off
/// the general volume (`<system root>\system32\kernel32.dll`,
/// `exec::modules::kernel32_volume_path`) into the file staging, its image staged, its export
/// directory read (`exec::modules`); then every entry point the kernel sends user code to is looked
/// up with it (`exec::modules::lookup_entry_points`). A kernel32 that cannot be read, or exports no
/// start thunk, is reported on COM1 and halts: no program could start.
#[cfg(target_arch = "x86")]
pub fn locate_process_start() {
    let mut path = [0u8; 64];
    let length = crate::exec::modules::kernel32_volume_path(&mut path);
    let shown = core::str::from_utf8(&path[..length]).unwrap_or("kernel32.dll");
    let found = with_stagings(|stagings| {
        let (file, image) = (&mut stagings.file.0, &mut stagings.image.0);
        let read = read_program_file(&path[..length], &mut file[..]);
        let length = match read {
            Some(Ok(length)) => length,
            Some(Err(error)) => crate::bugcheck::process1_failed(
                error.status().0,
                format_args!("{shown} not read: {error}"),
            ),
            None => crate::bugcheck::inaccessible_boot_device(format_args!(
                "{shown} not read: no boot volume"
            )),
        };
        crate::exec::modules::process_start_in(&file[..length], &mut image[..])
    });
    match found {
        Ok(address) => crate::exec::modules::lookup_entry_points(address),
        Err(error) => crate::bugcheck::process1_failed(
            rtl::status::STATUS_ENTRYPOINT_NOT_FOUND,
            format_args!("{shown} has no start thunk: {error:?}"),
        ),
    }
}

/// Map what every process's address space starts with into `space`, the live one, its regions
/// seeded: ntdll ([`map_ntdll`]) and KUSER_SHARED_DATA (read-only, the kernel's page).
#[cfg(target_arch = "x86")]
fn map_system_pages(space: &mut crate::mem::vm::AddressSpace) {
    // ntdll, the one DLL the kernel maps: the rest are its to load.
    map_ntdll(space);
    crate::user::shared::map_into(space);
}

/// Map ntdll into the current process at its base, each page with its sections' protections
/// inside its MEM_IMAGE region (seeded with the system areas): the kernel's frames
/// ([`prepare_system_dlls`]), shared — a page the process makes writable is copy-on-write, its
/// writes its own (`mem::vm`).
#[cfg(target_arch = "x86")]
fn map_ntdll(space: &mut crate::mem::vm::AddressSpace) {
    use crate::mem::paging::PAGE_SIZE;
    use crate::mem::vm::CurrentPages;
    let frames = NTDLL_FRAMES.get();
    let image = crate::exec::modules::NTDLL.image();
    for page in 0..image.size_of_image().div_ceil(PAGE_SIZE) {
        let frame = frames[page as usize];
        assert_ne!(
            frame,
            crate::mem::phys::PhysAddr::ZERO,
            "ntdll's pages are made at boot"
        );
        let va = image.image_base() + page * PAGE_SIZE;
        space
            .map_shared(
                &mut CurrentPages,
                va,
                frame,
                page_protect(&image, page * PAGE_SIZE),
            )
            .expect("ntdll maps once, inside its region");
    }
}

/// A page's write permission: writable when any section in it is writable (shared pages combine
/// protections); uncovered pages (the header page) are read-only. The mapping takes it from
/// [`page_protect`]; the tests pin the two together.
#[cfg(test)]
fn page_writable(image: &Image<'_>, page_rva: u32) -> bool {
    let start = page_rva;
    let end = page_rva + crate::mem::paging::PAGE_SIZE;
    image.sections().any(|s| {
        s.virtual_address < end
            && start < s.virtual_address + image.extent(&s)
            && s.protection().write
    })
}

/// Load `file` as a new process — parse, stage into `staging`, create the process, map ntdll, the
/// image, stack, TEB, parameters and PEB pages — and return the process and
/// its entry point for the main thread's ladder (its imports are ntdll's to load and snap, in user
/// mode). The load runs attached to the new process ([`crate::process::Process::attach`]) and ends
/// detached: the ladder goes onto the main thread's kernel stack, mapped in every address space
/// (see [`crate::process::threads::start_main_thread`]). `name` names the process, and `leg` is the
/// boot's program it runs as (none for a child); `command_line` is the process parameters' command
/// line, and `path`, the file's volume path, their image path (in its Win32 form, `C:\...`). The
/// caller holds the loader lock (the stagings are its).
#[cfg(target_arch = "x86")]
fn load_image(
    file: &[u8],
    staging: &mut [u8; STAGING_SIZE],
    path: &[u8],
    name: &'static str,
    command_line: &[u8],
    leg: Option<u32>,
) -> Result<(&'static crate::process::Process, u32), LoadError> {
    use crate::mem::paging::{self, PAGE_SIZE};
    use crate::mem::vm;
    use crate::user::{
        TEB_PAGE,
        USER_STACK_BASE,
        USER_STACK_LOW_PAGE,
        USER_STACK_PAGE,
        USER_STACK_TOP,
    };

    // Identity questions, before anything is taken: bytes this loader does not accept, an image it
    // cannot stage, and a preferred base it cannot honor are refused, not panicked on.
    let image = Image::parse_program(file).map_err(LoadError::Rejected)?;
    if image.size_of_image() as usize > STAGING_SIZE {
        return Err(LoadError::TooBig(image.size_of_image()));
    }
    if let Some(region) = system_region_overlapping(image.image_base(), image.size_of_image()) {
        return Err(LoadError::Conflict {
            base: image.image_base(),
            size: image.size_of_image(),
            region,
        });
    }

    // Zero the staging explicitly: gaps the image does not describe must read as zero, not stale
    // staging bytes.
    let staging = &mut staging[..image.size_of_image() as usize];
    staging.fill(0);
    image.map_into(file, staging).map_err(LoadError::Rejected)?;

    // The process is named by the image's stem, and listed by its file name (the path's last
    // component, its extension included).
    let file_name = &path[path
        .iter()
        .rposition(|&byte| byte == b'\\')
        .map_or(0, |at| at + 1)..];
    let name = crate::process::ProcessName::new(name.as_bytes()).with_image(file_name);

    // The process's own state, all in one place: a fresh address space (kernel half inherited) and
    // the main thread's ring-0 gate stack (mapped supervisor-only with its guard page; the switch
    // into the thread installs it as the TSS esp0). A refused creation is undone by the start
    // itself. The running thread attaches to the process for the rest of the load: every mapping
    // below (ntdll, image, stack, TEB, params) lands in its directory, the live one.
    let process = crate::process::Process::start(name, leg).map_err(LoadError::Process)?;
    let _attached = process.attach();
    let main_thread = process
        .main_thread()
        .expect("a started process has its main thread");
    let thread_id = crate::level::raised::<crate::level::Dispatch, _>(|dispatch| {
        crate::sched::DISPATCHER
            .get(dispatch)
            .thread(main_thread)
            .thread_id()
    });
    let process_id = process.id();
    let pages = image.size_of_image().div_ceil(PAGE_SIZE);
    // The mappings, in one hold of the address space (nothing below waits or copies user memory:
    // the pages are written through their frames).
    process.with_space(|space| {
        // The regions first: every user page the kernel maps lies in one.
        seed_regions(space, image.image_base(), image.size_of_image());
        // ntdll and the shared data page, as every process has them.
        map_system_pages(space);

        // Map the staged image at its preferred base, one frame per page, each with its sections'
        // protection (writable exactly where a mapped section is writable).
        for page in 0..pages {
            let offset = (page * PAGE_SIZE) as usize;
            let end = (offset + PAGE_SIZE as usize).min(staging.len());
            let frame = paging::allocate_frame_phys();
            paging::init_frame(frame, 0, &staging[offset..end]);
            let va = image.image_base() + page * PAGE_SIZE;
            vm::map_prepared(space, va, frame, page_protect(&image, page * PAGE_SIZE));
        }

        // The user stack: two zeroed, writable pages committed at the top of the main thread's
        // reservation, below the entry ESP (the rest commits on demand).
        for stack_page in [USER_STACK_PAGE, USER_STACK_LOW_PAGE] {
            vm::map_zeroed(space, stack_page, vm::PAGE_READWRITE);
        }
        // The guard page below them: the stack's first touch past its committed pages grows it.
        crate::user::stack::plant_guard(space, USER_STACK_LOW_PAGE - PAGE_SIZE);

        // The main thread's TEB, reached through the TEB segment: its stack, its client id and its
        // process's, the PEB.
        crate::user::teb::map_teb(
            space,
            &crate::user::teb::TebInit {
                teb: TEB_PAGE,
                stack_base: USER_STACK_TOP,
                stack_limit: USER_STACK_LOW_PAGE,
                deallocation_stack: USER_STACK_BASE,
                process_id,
                thread_id,
                peb: crate::user::PEB_PAGE,
            },
        );
    });

    // The process parameters (the command line, the image's path, the standard handles, the empty
    // environment block), and the PEB pointing at them: the system's version and the image's
    // subsystem (its loader data is ntdll's to make).
    crate::user::params::map(process, command_line, path);
    process.with_space(|space| {
        crate::user::teb::map_peb(
            space,
            &crate::user::teb::PebInit {
                image_base: image.image_base(),
                parameters: crate::user::PARAMS_PAGE,
                subsystem: image.subsystem(),
                subsystem_version: image.subsystem_version(),
            },
        )
    });

    let (base, entry) = (image.image_base(), image.entry_va());
    crate::klog!(
        Debug,
        "loader",
        "image loaded (base {base:#010x}, entry {entry:#010x}, {pages} pages)"
    );
    crate::klog!(
        Debug,
        "loader",
        "entering ring 3 (entry {entry:#010x}, stack {USER_STACK_TOP:#010x})"
    );
    Ok((process, image.entry_va()))
}

/// Build a process from the image segment `segment` names (NtCreateProcess's section; see the
/// module notes): a new process named `name`, of no leg, with no thread, created by the process
/// whose client id is `parent_id`, its address space built attached to it — every process's
/// regions, ntdll and the shared data page, the image's view at its base, the PEB (no process
/// parameters yet: its creator writes them). Returns the process, detached. A refusal leaves
/// nothing behind: a process that cannot be created is the creation's refusal, and an image that
/// cannot be mapped (its base taken by a system region: STATUS_CONFLICTING_ADDRESSES; its file
/// unreadable: STATUS_IO_DEVICE_ERROR) takes its process back with it. The caller holds the segment
/// (through its section) for the call.
#[cfg(target_arch = "x86")]
pub fn load_section(
    segment: crate::ob::SegmentId,
    name: crate::process::ProcessName,
    parent_id: u32,
) -> Result<&'static crate::process::Process, NtStatus> {
    let process = crate::process::Process::create(name, None, parent_id)?;
    let built = {
        let _attached = process.attach();
        build_from_section(process, segment)
    };
    match built {
        Ok(()) => Ok(process),
        Err(status) => {
            process.delete();
            Err(status)
        }
    }
}

/// The address space of a process made from the image segment `segment` names, into `process`'s,
/// the live one (see [`load_section`]): the image's view is mapped a step at a time, its file read
/// between the address space's holds.
#[cfg(target_arch = "x86")]
fn build_from_section(
    process: &crate::process::Process,
    segment: crate::ob::SegmentId,
) -> Result<(), NtStatus> {
    process.with_space(|space| {
        seed_process_regions(space);
        map_system_pages(space);
    });
    let image = crate::nt::section::map_image(process, &mut crate::mem::vm::CurrentPages, segment)?;
    process.with_space(|space| {
        crate::user::teb::map_peb(
            space,
            &crate::user::teb::PebInit {
                image_base: image.base,
                parameters: 0,
                subsystem: image.subsystem,
                subsystem_version: image.subsystem_version,
            },
        )
    });
    Ok(())
}

#[cfg(test)]
mod tests;
