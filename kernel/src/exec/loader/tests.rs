//! The loader's host tests (mod.rs's notes): the file read, the image parse and map,
//! the regions, and the program read through the general volume.

use super::*;
use crate::fs::fat32::fixtures::{record, Crafted};
use crate::mem::paging::PAGE_SIZE;
// Page tables with no entries, for a query of a freshly seeded space.
use crate::nt::memory::NoPages;

const EXIT0: &[u8] = include_bytes!("../../../../tests/core/exit0/exit0.exe");
const RET0: &[u8] = include_bytes!("../../../../tests/core/ret0/ret0.exe");

/// The corpus the disk carries (see the Makefile's disk target), by fixture name.
const CORPUS: [(&str, &[u8]); 4] = [
    (
        "hello",
        include_bytes!("../../../../tests/core/hello/hello.exe"),
    ),
    ("exit0", EXIT0),
    ("ret0", RET0),
    (
        "toolhelp",
        include_bytes!("../../../../tests/kernel32/toolhelp/toolhelp.exe"),
    ),
];

/// Every corpus file fits the file staging, and every image it describes fits the image
/// staging, page-aligned.
#[test]
fn fixtures_fit_staging() {
    for (name, file) in CORPUS {
        assert!(file.len() <= FILE_STAGING_SIZE, "{name}'s file");
        let image = Image::parse(file).expect("fixture parses");
        assert_eq!(image.size_of_image() % PAGE_SIZE, 0, "{name}");
        assert!(
            image.size_of_image() as usize <= STAGING_SIZE,
            "{name}'s image"
        );
    }
}

/// exit0 maps entirely read-only; the entry is one page in.
#[test]
fn exit0_pages_are_all_read_only() {
    let image = Image::parse(EXIT0).expect("exit0 parses");
    assert_eq!(image.size_of_image(), 0x3000);
    assert_eq!(image.entry_va(), 0x0040_1000);
    for page in 0..image.size_of_image() / PAGE_SIZE {
        assert!(!page_writable(&image, page * PAGE_SIZE));
    }
}

/// ret0: only the .data page is writable.
#[test]
fn ret0_marks_its_data_pages_writable() {
    let image = Image::parse(RET0).expect("ret0 parses");
    assert_eq!(image.size_of_image(), 0x6000);
    let writable: Vec<u32> = (0..image.size_of_image() / PAGE_SIZE)
        .filter(|&page| page_writable(&image, page * PAGE_SIZE))
        .collect();
    assert_eq!(writable, vec![0x5000 / PAGE_SIZE]);
}

/// Uncovered pages (the header) are read-only; each section's page carries its section's
/// access, the writable one copy-on-write (memory/image's `.data: protect 0x8`).
#[test]
fn image_pages_carry_their_sections_protections() {
    use crate::mem::vm::{PAGE_EXECUTE_READ, PAGE_READONLY, PAGE_WRITECOPY};
    let image = Image::parse(RET0).unwrap();
    assert_eq!(page_protect(&image, 0), PAGE_READONLY, "the header page");
    let rva = |i| image.section(i).virtual_address;
    assert_eq!(page_protect(&image, rva(0)), PAGE_EXECUTE_READ);
    assert_eq!(page_protect(&image, rva(1)), PAGE_READONLY);
    assert_eq!(page_protect(&image, rva(2)), PAGE_WRITECOPY);
}

/// Every corpus image seeds its address space: the image one allocation, each system area its
/// own region.
#[test]
fn the_corpus_seeds_its_regions() {
    use crate::mem::vm::{AddressSpace, Kind, MEM_IMAGE, MEM_PRIVATE};
    for (name, file) in CORPUS {
        let image = Image::parse_program(file).expect("fixture parses as a program");
        let mut space = Box::new(AddressSpace::new());
        seed_regions(&mut space, image.image_base(), image.size_of_image());
        let region = space
            .region_at(image.entry_va())
            .expect("the image's region");
        assert_eq!(
            (region.base, region.kind),
            (image.image_base(), Kind::Image),
            "{name}"
        );
        for &(area, start, end) in system_regions() {
            let region = space.region_at(start).expect(area);
            assert_eq!((region.base, region.size), (start, end - start), "{area}");
        }
        let fake = NoPages;
        assert_eq!(space.query(&fake, image.image_base()).mem_type, MEM_IMAGE);
        assert_eq!(
            space.query(&fake, crate::user::TEB_PAGE).mem_type,
            MEM_PRIVATE
        );
    }
}

/// The mapping's protection and the write permission agree on every page of the corpus: a page
/// is copy-on-write exactly where a section is writable, and the hardware writes none of them
/// until the first write makes the page the process's own.
#[test]
fn page_protections_are_writable_where_their_sections_are() {
    use crate::mem::vm::{decode, encode};
    for (name, file) in CORPUS {
        let image = Image::parse(file).expect("fixture parses");
        for page in 0..image.size_of_image().div_ceil(PAGE_SIZE) {
            let protect = page_protect(&image, page * PAGE_SIZE);
            let frame = crate::mem::phys::PhysAddr::new(0x0050_0000);
            let entry = encode(frame, protect);
            assert_eq!(decode(entry), Some((frame, protect)), "{name}");
            assert_eq!(
                matches!(
                    protect,
                    crate::mem::vm::PAGE_WRITECOPY | crate::mem::vm::PAGE_EXECUTE_WRITECOPY
                ),
                page_writable(&image, page * PAGE_SIZE),
                "{name} page {page}"
            );
            assert_eq!(entry & crate::mem::pte::WRITE, 0, "{name} page {page}");
        }
    }
}

/// Uncovered pages (the header) are read-only; only .data's own page is writable.
#[test]
fn page_protection_rules() {
    let ret0 = Image::parse(RET0).expect("ret0 parses");
    assert!(!page_writable(&ret0, 0));
    assert!(page_writable(&ret0, 0x5000));
    assert!(!page_writable(&ret0, 0x4000));
}

/// The system regions are ordered, disjoint, page-aligned and in user space: a boot's
/// program's own below every process's.
#[test]
fn system_regions_are_ordered_and_disjoint() {
    let regions: Vec<_> = system_regions().copied().collect();
    assert_eq!(regions.len(), BOOT_REGIONS.len() + PROCESS_REGIONS.len());
    for (index, &(name, start, end)) in regions.iter().enumerate() {
        assert!(start < end, "{name}");
        assert_eq!(start % PAGE_SIZE, 0, "{name}");
        assert_eq!(end % PAGE_SIZE, 0, "{name}");
        assert!(end <= crate::exec::pe::USER_SPACE_END, "{name}");
        if let Some(&(next, next_start, _)) = regions.get(index + 1) {
            assert!(end <= next_start, "{name} runs into {next}");
        }
    }
}

/// A process another process creates starts with every process's regions alone: the lowest
/// addresses are free, so its creator's first allocations land where Windows 2000's do — the
/// environment block at 0x00010000, the parameters at 0x00020000 (each under 64 KiB, one
/// allocation-granularity unit), then the main thread's 1 MiB stack from 0x00030000 (its base
/// 0x00130000), and the process heap, ntdll's first reservation, at 0x00130000 — the spawn
/// fixture's child layout. Its image is a view, reserved at its base past them.
#[test]
fn a_created_process_leaves_the_low_addresses_to_its_creator() {
    use crate::mem::vm::{AddressSpace, Kind, MEM_FREE, PAGE_READWRITE};
    let mut space = Box::new(AddressSpace::new());
    seed_process_regions(&mut space);
    let fake = NoPages;
    for (area, address) in [
        ("environment block", crate::user::params::ENVIRONMENT_BLOCK),
        ("process parameters", crate::user::PARAMS_PAGE),
        ("main thread stack", crate::user::USER_STACK_BASE),
        ("image", 0x0040_0000),
    ] {
        assert_eq!(space.query(&fake, address).state, MEM_FREE, "{area}");
    }
    for &(area, start, end) in PROCESS_REGIONS.iter() {
        let region = space.region_at(start).expect(area);
        assert_eq!((region.base, region.size), (start, end - start), "{area}");
    }
    let mut reserve = |size| {
        space
            .reserve(None, size, PAGE_READWRITE, Kind::Private)
            .unwrap()
    };
    assert_eq!(reserve(0x1000), 0x0001_0000, "the environment");
    assert_eq!(reserve(0x1000), 0x0002_0000, "the parameters");
    assert_eq!(reserve(0x10_0000), 0x0003_0000, "the stack");
    assert_eq!(0x0003_0000 + 0x10_0000, crate::user::USER_STACK_TOP);
    assert_eq!(reserve(0x10_0000), 0x0013_0000, "the process heap");
    assert_eq!(
        space
            .reserve(Some(0x0040_0000), 0x6000, PAGE_READWRITE, Kind::Image)
            .unwrap(),
        0x0040_0000,
        "the image's view"
    );
}

/// Every corpus program places at its own preferred base, clear of the system regions.
#[test]
fn the_corpus_places_at_its_preferred_bases() {
    for (name, file) in CORPUS {
        let image = Image::parse_program(file).expect("fixture parses as a program");
        assert_eq!(image.image_base(), 0x0040_0000, "{name}");
        assert_eq!(
            system_region_overlapping(image.image_base(), image.size_of_image()),
            None,
            "{name}"
        );
    }
}

/// The era's system binaries place at their preferred bases (the images' measured bases, with a
/// generous size: none comes near a system region), kernel32 among them (ntdll's to map);
/// ntdll's own base is the kernel's.
#[test]
fn system_binary_bases_place_cleanly() {
    assert_eq!(
        system_region_overlapping(0x77F8_0000, 0x1000),
        Some("ntdll.dll image")
    );
    for base in [
        0x4AD0_0000,
        0x7800_0000,
        0x77E1_0000,
        0x7C2D_0000,
        0x7C4E_0000,
    ] {
        assert_eq!(
            system_region_overlapping(base, 0x0010_0000),
            None,
            "{base:#x}"
        );
    }
}

/// An image covering any page of a region is refused, edges included; one ending exactly where
/// a region starts is not.
#[test]
fn images_covering_a_system_region_are_refused() {
    use crate::exec::modules::{NTDLL_BASE, NTDLL_SIZE};
    const REGION: Option<&str> = Some("ntdll.dll image");
    assert_eq!(system_region_overlapping(NTDLL_BASE, 0x1000), REGION);
    // The image's last page.
    assert_eq!(
        system_region_overlapping(NTDLL_BASE + NTDLL_SIZE - 0x1000, 0x1000),
        REGION
    );
    assert_eq!(
        system_region_overlapping(NTDLL_BASE + NTDLL_SIZE, 0x1000),
        None
    );
    assert_eq!(
        system_region_overlapping(NTDLL_BASE - 0x1_0000, 0x1_0000),
        None
    );
    assert_eq!(
        system_region_overlapping(NTDLL_BASE - 0x1_0000, 0x1_1000),
        REGION
    );
    // A 16 MiB image at the corpus base covers none of them.
    assert_eq!(
        system_region_overlapping(0x0040_0000, crate::exec::pe::MAX_IMAGE_SIZE),
        None
    );
    // Low memory holds the environment, the parameters and the main thread's stack; the top
    // of the user space the thread blocks and the PEB.
    assert_eq!(
        system_region_overlapping(0x0001_2000, 0x1000),
        Some("environment block")
    );
    assert_eq!(
        system_region_overlapping(0x0002_1000, 0x1000),
        Some("process parameters")
    );
    assert_eq!(
        system_region_overlapping(0x0012_0000, 0x1_0000),
        Some("main thread stack")
    );
    assert_eq!(
        system_region_overlapping(0x0013_0000, 0x1_0000),
        None,
        "the process heap's place, right above the stack"
    );
    assert_eq!(
        system_region_overlapping(crate::user::TEB_PAGE, 0x1000),
        Some("main thread TEB")
    );
    assert_eq!(
        system_region_overlapping(crate::user::TEB_PAGE - 0x1000, 0x1000),
        None,
        "a created thread's TEB is placed at its creation"
    );
    assert_eq!(
        system_region_overlapping(0x7FFD_F000, 0x1000),
        Some("process environment block")
    );
    assert_eq!(
        system_region_overlapping(0x0200_0000, 0x1_0000),
        None,
        "the heaps' reservations are the program's own (NtAllocateVirtualMemory)"
    );
}

const FILE: u8 = 0x20;
const DIR: u8 = 0x10;

/// A crafted volume (1-sector clusters) whose root holds `EXIT0.EXE` — the real fixture, along
/// clusters 3.. — a subdirectory, and `EMPTY.BIN`.
fn volume_with_exit0() -> (Crafted, u32) {
    let clusters = EXIT0.len().div_ceil(512) as u32;
    let chain: Vec<u32> = (3..3 + clusters).collect();
    let mut crafted = Crafted::new(1, 2 + clusters as usize + 1);
    crafted.chain(&chain);
    for (cluster, piece) in chain.iter().zip(EXIT0.chunks(512)) {
        crafted.cluster(*cluster, piece);
    }
    let sub = 3 + clusters;
    crafted.directory(
        2,
        &[
            record(b"EXIT0   EXE", FILE, 3, EXIT0.len() as u32),
            record(b"SUB        ", DIR, sub, 0),
            record(b"EMPTY   BIN", FILE, 0, 0),
        ],
    );
    (crafted, sub)
}

/// The loader's read: the path as the boots spell it (lowercase; the stored name is uppercase)
/// delivers the fixture's bytes, which parse as the image.
#[test]
fn a_program_is_read_by_its_path() {
    let (crafted, _) = volume_with_exit0();
    let mut volume = Volume::mount(crafted.device()).unwrap();
    let mut buffer = vec![0u8; FILE_STAGING_SIZE];
    let length = read_image_file(&mut volume, b"exit0.exe", &mut buffer).unwrap();
    assert_eq!(&buffer[..length], EXIT0);
    assert_eq!(
        Image::parse(&buffer[..length]).unwrap().entry_va(),
        0x0040_1000
    );

    let empty = read_image_file(&mut volume, b"EMPTY.BIN", &mut buffer);
    assert_eq!(
        empty,
        Ok(0),
        "an empty file reads as nothing (the parse refuses it)"
    );
}

/// Program loads read through the general volume: the seam `load_path` and
/// `locate_process_start` read through on target (`read_program_file`, over
/// `crate::fs::volume::with_volume`). With no general volume set no program reads; with one
/// set — the loaded driver's, once the boot wiring handed it over — the program's bytes come
/// from it. The host has no bootstrap volume to fall back to (`with_boot_volume` does not
/// exist here), so the seam being the general volume alone is what pins the redirect: a read
/// reverted to the bootstrap reader would not compile in this test build.
#[test]
fn program_loads_read_through_the_general_volume() {
    let (crafted, _) = volume_with_exit0();
    let mut buffer = vec![0u8; FILE_STAGING_SIZE];
    crate::fs::volume::set_general(None);
    assert!(
        read_program_file(b"exit0.exe", &mut buffer).is_none(),
        "no general volume, no program read"
    );
    crate::fs::volume::set_general(Some(Volume::mount(crafted.device()).unwrap()));
    let read = read_program_file(b"exit0.exe", &mut buffer).expect("the general volume serves");
    let length = read.unwrap();
    assert_eq!(&buffer[..length], EXIT0);
    assert_eq!(
        Image::parse(&buffer[..length]).unwrap().entry_va(),
        0x0040_1000
    );
    crate::fs::volume::set_general(None);
}

/// The refusals, each distinct: a missing file (by its 8.3 or its long name), a malformed path,
/// a directory, a file larger than the staging, and a corrupt chain.
#[test]
fn unreadable_programs_are_refused() {
    let (mut crafted, _) = volume_with_exit0();
    let mut volume = Volume::mount(crafted.device()).unwrap();
    let mut buffer = vec![0u8; FILE_STAGING_SIZE];
    let at_the_file = |error| FileError::Lookup {
        error,
        on_the_way: false,
    };
    assert_eq!(
        read_image_file(&mut volume, b"missing.exe", &mut buffer),
        Err(at_the_file(LookupError::NotFound))
    );
    assert_eq!(
        read_image_file(&mut volume, b"not-an-8.3-name.exe", &mut buffer),
        Err(at_the_file(LookupError::NotFound)),
        "a long name the directory does not hold"
    );
    assert_eq!(
        read_image_file(&mut volume, b"what?.exe", &mut buffer),
        Err(at_the_file(LookupError::Invalid))
    );
    assert_eq!(
        read_image_file(&mut volume, b"sub", &mut buffer),
        Err(FileError::Directory)
    );
    assert_eq!(
        read_image_file(&mut volume, b"exit0.exe", &mut buffer[..EXIT0.len() - 1]),
        Err(FileError::TooLarge(EXIT0.len() as u32))
    );

    crafted.fat(5, 0);
    let mut broken = Volume::mount(crafted.device()).unwrap();
    assert_eq!(
        read_image_file(&mut broken, b"exit0.exe", &mut buffer),
        Err(FileError::Read(STATUS_FILE_CORRUPT_ERROR))
    );
}

/// A missing file is told from a missing path: a file missing from a directory that exists is
/// missing at the file; a directory on the way that is missing, or is a file, is missing on the
/// way. Each answers with its open's status.
#[test]
fn a_missing_file_is_told_from_a_missing_path() {
    let (mut crafted, sub) = volume_with_exit0();
    crafted.chain(&[sub]);
    crafted.directory(sub, &[]);
    let mut volume = Volume::mount(crafted.device()).unwrap();
    let mut buffer = vec![0u8; FILE_STAGING_SIZE];
    let mut status = |path: &[u8]| {
        read_image_file(&mut volume, path, &mut buffer)
            .unwrap_err()
            .status()
    };
    assert_eq!(status(b"missing.exe"), STATUS_OBJECT_NAME_NOT_FOUND);
    assert_eq!(status(b"sub\\missing.exe"), STATUS_OBJECT_NAME_NOT_FOUND);
    assert_eq!(status(b"nodir\\exit0.exe"), STATUS_OBJECT_PATH_NOT_FOUND);
    assert_eq!(
        status(b"sub\\nodir\\exit0.exe"),
        STATUS_OBJECT_PATH_NOT_FOUND
    );
    assert_eq!(
        status(b"exit0.exe\\missing.exe"),
        STATUS_OBJECT_PATH_NOT_FOUND,
        "a path continuing past a file"
    );
}

/// Every refusal answers with Windows' status for it: the open's for the file, the image
/// section's for the image, and a refused process creation its own.
#[test]
fn refusals_answer_with_their_statuses() {
    let cases = [
        (
            LoadError::File(FileError::Lookup {
                error: LookupError::Invalid,
                on_the_way: false,
            }),
            0xC000_0033, // STATUS_OBJECT_NAME_INVALID
        ),
        (
            LoadError::File(FileError::Lookup {
                error: LookupError::Corrupt,
                on_the_way: false,
            }),
            0xC000_0102, // STATUS_FILE_CORRUPT_ERROR
        ),
        (LoadError::File(FileError::Directory), 0xC000_00BA), // STATUS_FILE_IS_A_DIRECTORY
        (LoadError::File(FileError::TooLarge(600_000)), 0xC000_0040), // STATUS_SECTION_TOO_BIG
        (
            LoadError::File(FileError::Read(STATUS_IO_DEVICE_ERROR)),
            0xC000_0185,
        ),
        (LoadError::NoVolume, 0xC000_003A), // STATUS_OBJECT_PATH_NOT_FOUND
        (
            LoadError::Rejected(crate::exec::pe::Reject::NotPe),
            0xC000_007B, // STATUS_INVALID_IMAGE_FORMAT
        ),
        (LoadError::TooBig(0x10_0000), 0xC000_0040), // STATUS_SECTION_TOO_BIG
        (
            LoadError::Conflict {
                base: 0x77F8_0000,
                size: 0x1000,
                region: "ntdll.dll image",
            },
            0xC000_0018, // STATUS_CONFLICTING_ADDRESSES
        ),
        (
            LoadError::Process(STATUS_INSUFFICIENT_RESOURCES),
            0xC000_009A,
        ),
    ];
    for (error, status) in cases {
        assert_eq!(error.status(), NtStatus(status), "{error:?}");
        assert_eq!(NtStatus::from(error), NtStatus(status), "{error:?}");
    }
}

/// The boot's COM1 line for each refusal: the wording the boots have always printed, and the
/// refused process creation's.
#[test]
fn refusals_report_as_the_boot_prints_them() {
    let path = b"CORPUS\\missing.exe";
    let report = |error: LoadError| error.report(path).to_string();
    assert_eq!(
        report(LoadError::File(FileError::Lookup {
            error: LookupError::NotFound,
            on_the_way: false,
        })),
        "image file CORPUS\\missing.exe not loaded: lookup failed (NotFound, status 0xc000000f)"
    );
    assert_eq!(
        report(LoadError::NoVolume),
        "image file CORPUS\\missing.exe not loaded: no boot volume"
    );
    assert_eq!(
        report(LoadError::Rejected(crate::exec::pe::Reject::NotPe)),
        "image rejected by the loader: NotPe"
    );
    assert_eq!(
        report(LoadError::TooBig(0x20_0000)),
        "image rejected by the loader: image 0x200000 exceeds the staging 0x100000"
    );
    assert_eq!(
        report(LoadError::Conflict {
            base: 0x77F0_0000,
            size: 0x10_0000,
            region: "ntdll.dll image",
        }),
        "image rejected by the loader: [0x77f00000, 0x78000000) covers the ntdll.dll image"
    );
    assert_eq!(
        report(LoadError::Process(STATUS_INSUFFICIENT_RESOURCES)),
        "process not created (status 0xc000009a)"
    );
}

/// An image section's pages, as a mapping builds them off the volume: exit0, stored as a DLL
/// on a crafted volume, parses from its first page alone (the file's length known), and each
/// page read through the file's chain is the page the whole-image mapping holds.
#[test]
fn an_image_maps_page_by_page_off_the_volume() {
    use crate::fs::fat32::lookup::lookup;
    use crate::fs::fat32::read::read_at;
    let mut dll = EXIT0.to_vec();
    let characteristics = u32::from_le_bytes(dll[0x3C..0x40].try_into().unwrap()) as usize + 22;
    dll[characteristics + 1] |= 0x20; // IMAGE_FILE_DLL
    let clusters = dll.len().div_ceil(512) as u32;
    let chain: Vec<u32> = (3..3 + clusters).collect();
    let mut crafted = Crafted::new(1, 2 + clusters as usize);
    crafted.chain(&chain);
    for (cluster, piece) in chain.iter().zip(dll.chunks(512)) {
        crafted.cluster(*cluster, piece);
    }
    crafted.directory(2, &[record(b"COMPANIODLL", FILE, 3, dll.len() as u32)]);
    let mut volume = Volume::mount(crafted.device()).unwrap();
    let file = lookup(&mut volume, b"companio.dll").unwrap();

    let mut headers = vec![0u8; 0x1000];
    assert_eq!(read_at(&mut volume, &file, 0, &mut headers), Ok(0x1000));
    let image = Image::parse_headers(&headers, file.size as usize).unwrap();
    assert!(image.is_dll());
    let mut whole = vec![0u8; image.size_of_image() as usize];
    image.map_into(&dll, &mut whole).unwrap();
    let mut page = vec![0u8; PAGE_SIZE as usize];
    for (index, expected) in whole.chunks(PAGE_SIZE as usize).enumerate() {
        let built = image.map_page(index as u32 * PAGE_SIZE, &mut page, |offset, out| {
            read_at(&mut volume, &file, offset, out) == Ok(out.len())
        });
        assert!(built, "page {index}");
        assert_eq!(&page[..], expected, "page {index}");
    }
}

/// The COM1 wording of each refusal carries its status.
#[test]
fn refusals_report_their_status() {
    assert_eq!(
        FileError::Lookup {
            error: LookupError::NotFound,
            on_the_way: false,
        }
        .to_string(),
        format!(
            "lookup failed (NotFound, status {:#010x})",
            STATUS_NO_SUCH_FILE.0
        )
    );
    assert_eq!(FileError::Directory.to_string(), "a directory, not a file");
    assert_eq!(
        FileError::TooLarge(600_000).to_string(),
        "600000 bytes exceed the file staging (524288 bytes)"
    );
    assert_eq!(
        FileError::Read(STATUS_FILE_CORRUPT_ERROR).to_string(),
        "read failed (status 0xc0000102)"
    );
}
