//! A module mapped, joined to the lists and its imports snapped, and unloaded again (see the
//! loader's module doc): an image section's view of its file, its entry on the process heap, each
//! import descriptor's module referenced or loaded in turn, each import address table written.

use rtl::nt::access::{SECTION_MAP_EXECUTE, SECTION_MAP_READ, SECTION_QUERY};

use super::known::{open_known, KnownSection};
use super::search::{open_module, Found};
use super::*;

/// The section and view arguments a load passes, as Windows 2000's loader passes them: an image
/// section mapped for reading and executing; the view shared, PAGE_READWRITE (an image's pages take
/// their sections' protections).
const PAGE_READWRITE: u32 = 0x4;
const PAGE_EXECUTE: u32 = 0x10;
const SEC_IMAGE: u32 = 0x0100_0000;
const VIEW_SHARE: u32 = 1;

/// Close a handle.
fn close(handle: u32) {
    service::close(handle);
}

/// Map the image file `file` names as an image section's view: its base and its size.
fn map_image(file: u32) -> Result<(u32, u32), u32> {
    let section = service::create_section(
        SECTION_QUERY | SECTION_MAP_READ | SECTION_MAP_EXECUTE,
        PAGE_EXECUTE,
        SEC_IMAGE,
        file,
    )?;
    map_section(section)
}

/// Map the image section `section` names as a view, and close the handle: the view's base and its
/// size.
fn map_section(section: u32) -> Result<(u32, u32), u32> {
    let (mut base, mut size) = (0u32, 0u32);
    let status =
        service::map_view_of_section(section, &mut base, &mut size, VIEW_SHARE, PAGE_READWRITE);
    // The view holds the image (its file's segment), not the section: the section goes now.
    close(section);
    match status {
        STATUS_SUCCESS => Ok((base, size)),
        // Mapped away from its base, which another region holds: the loader does not relocate,
        // so the view goes and the load fails.
        STATUS_IMAGE_NOT_AT_BASE => {
            unmap(base);
            Err(STATUS_CONFLICTING_ADDRESSES)
        }
        status => Err(status),
    }
}

/// Unmap the view of a module's image at `base`, whose entry is out of the lists (or never joined
/// them): nothing reaches it any more.
fn unmap(base: u32) {
    // SAFETY: the view a load mapped, whose module the lists no longer hold: the loader keeps no
    // reference into an image (it reads and writes one by address, through `Mapped`), and reaches
    // a module only through the lists.
    unsafe { service::unmap_view_of_section(base) };
}

/// Give the pages `[at, at + size)` of an image's import address table the protection `protect`:
/// their old protection.
fn protect(at: u32, size: u32, protect: u32) -> Result<u32, u32> {
    let (mut base, mut size) = (at, size);
    // SAFETY: an import address table's pages, which the loader writes by address alone (through
    // `Mapped`, holding no reference into them), and which no code reads while its image's imports
    // are snapped, the image not yet initialized.
    unsafe { service::protect_virtual_memory(&mut base, &mut size, protect) }
}

/// The entry of the module mapped at `base` (`size` bytes; none: its headers' SizeOfImage) from
/// the full path `path`, made on the process heap (the path's text after it) and joined to the
/// load and memory orders; none without room.
pub(super) fn add_entry(
    memory: &mut Mapped,
    base: u32,
    size: Option<u32>,
    path: &[u16],
) -> Option<Module> {
    let room = 2 * (path.len() + 1);
    let at = sys::process_heap().alloc(&Native, 0, size_of::<Entry>() + room)? as u32;
    let buffer = at + size_of::<Entry>() as u32;
    let module = modules::loaded(memory, base, size);
    // A fresh block of the entry's size and the path's room: the entry, then the path and its
    // terminator.
    memory.write(
        at,
        modules::loaded_entry(at, &module, buffer, path, room as u32),
    );
    for (index, &unit) in path.iter().chain(&[0]).enumerate() {
        memory.write(buffer + 2 * index as u32, unit);
    }
    let module = Module(at);
    modules::insert(memory, ldr(), module);
    Some(module)
}

/// Report a module's file that could not be mapped (see [`report`]).
#[inline(never)]
fn report_unmapped(path: &[u16], status: u32) {
    let mut shown = [0u8; 96];
    report(|line| {
        write!(
            line,
            "{} could not be mapped (status {status:#010X})",
            narrow(path, &mut shown)
        )
    });
}

/// A module's image, found: a known DLL's section, or its file, found and opened.
pub(super) enum Image {
    Known(KnownSection),
    File(Found),
}

impl Image {
    /// The module's full name.
    fn path(&self) -> &[u16] {
        match self {
            Image::Known(known) => known.path(),
            Image::File(found) => found.path(),
        }
    }

    /// The image mapped as a view, its handle closed (a file's section holds the file): the view's
    /// base and size; a failure reported (see [`report`]).
    fn map(&self) -> Result<(u32, u32), u32> {
        let mapped = match self {
            Image::Known(known) => map_section(known.section),
            Image::File(found) => {
                let mapped = map_image(found.file);
                close(found.file);
                mapped
            }
        };
        mapped.inspect_err(|&status| report_unmapped(self.path(), status))
    }
}

/// The image of the module `name` (formed: its default extension supplied), which the lists do
/// not hold: its known DLL's section (see [`super::known`]), or else its file, found and opened
/// (a module not found reported).
fn locate(memory: &Mapped, name: &[u16]) -> Result<Image, u32> {
    match open_known(memory, name)? {
        Some(known) => Ok(Image::Known(known)),
        None => open_module(name).map(Image::File),
    }
}

/// Load the module `name` (formed: its default extension supplied), a known DLL's section or its
/// file: see [`load_image`].
pub(super) fn load(memory: &mut Mapped, name: &[u16]) -> Result<Module, u32> {
    let image = locate(memory, name)?;
    load_image(memory, image)
}

/// Load the module `name` (formed), a known DLL's section or its file, without resolving it, as
/// LdrLoadDll does for the IMAGE_FILE_EXECUTABLE_IMAGE characteristic (kernel32's
/// DONT_RESOLVE_DLL_REFERENCES): its entry joins the lists, its load count 1, but its imports are
/// not snapped, it joins no initialization order and its entry point is never called (entry
/// processed; not marked a DLL's image, which its unload reads as no imports to release). Under the
/// loader lock.
pub(super) fn load_unresolved(memory: &mut Mapped, name: &[u16]) -> Result<Module, u32> {
    let image = locate(memory, name)?;
    let (base, size) = image.map()?;
    let added = add_entry(memory, base, Some(size), image.path());
    drop(image);
    let Some(module) = added else {
        unmap(base);
        return Err(STATUS_NO_MEMORY);
    };
    change_flags(memory, module, flags::ENTRY_PROCESSED, flags::IMAGE_DLL);
    Ok(module)
}

/// Load the module whose image `image` found (see the module doc): its entry, its load count 1, its
/// imports snapped, in the initialization order (its entry point not called yet). The search's
/// buffers go back to the heap before its imports load. Under the loader lock.
fn load_image(memory: &mut Mapped, image: Image) -> Result<Module, u32> {
    let (base, size) = image.map()?;
    let added = add_entry(memory, base, Some(size), image.path());
    drop(image);
    let Some(module) = added else {
        unmap(base);
        return Err(STATUS_NO_MEMORY);
    };
    if let Err((status, referenced)) = snap(memory, base) {
        discard(memory, module, referenced);
        return Err(status);
    }
    modules::insert_initialized(memory, ldr(), module);
    Ok(module)
}

/// What the lists, `\KnownDlls` or the volume hold for a module an image imports: its entry, or its
/// image, found.
enum Located {
    Listed(Module),
    Opened(Image),
}

/// The module an import descriptor names (its ANSI name at `name`, formed): its entry in the lists,
/// or else its image, a known DLL's section or its file (see [`locate`]). STATUS_DLL_NOT_FOUND for
/// a name that does not fit. Never inlined: the name's buffer stays out of the recursion's frames.
#[inline(never)]
fn locate_import(memory: &Mapped, name: u32) -> Result<Located, u32> {
    let mut formed = [0u16; NAME_ROOM];
    let length =
        modules::import_module_name(memory, name, &mut formed).ok_or(STATUS_DLL_NOT_FOUND)?;
    match find(memory, &formed[..length]) {
        Some(module) => Ok(Located::Listed(module)),
        None => locate(memory, &formed[..length]).map(Located::Opened),
    }
}

/// The entry of the module an import descriptor names (its ANSI name at `name`), when the lists
/// hold it. Never inlined, as [`locate_import`].
#[inline(never)]
fn find_import(memory: &Mapped, name: u32) -> Option<Module> {
    let mut formed = [0u16; NAME_ROOM];
    let length = modules::import_module_name(memory, name, &mut formed)?;
    find(memory, &formed[..length])
}

/// Snap the imports of the image mapped at `base` against the lists, descriptor by descriptor: each
/// module it imports referenced once more, or loaded. On a failure, its status and how many
/// descriptors' modules were referenced.
pub(super) fn snap(memory: &mut Mapped, base: u32) -> Result<(), (u32, usize)> {
    // The descriptors are read through a copy of the handle while the loads write through it.
    let image = *memory;
    for (index, descriptor) in modules::import_descriptors(&image, base).enumerate() {
        let located = locate_import(memory, descriptor.name).map_err(|status| (status, index))?;
        let module = match located {
            Located::Listed(module) => {
                change_load_count(memory, module, modules::referenced);
                base_of(memory, module)
            }
            Located::Opened(image) => {
                let module = load_image(memory, image).map_err(|status| (status, index))?;
                base_of(memory, module)
            }
        };
        snap_descriptor(memory, base, &descriptor, module).map_err(|status| (status, index + 1))?;
    }
    Ok(())
}

/// Write each IAT slot of `descriptor` (of the image at `base`) with its import's address in the
/// module whose handle is `module`, the IAT writable meanwhile. An import the module does not
/// export is STATUS_ENTRYPOINT_NOT_FOUND by name, STATUS_ORDINAL_NOT_FOUND by ordinal, as Windows
/// 2000's snap answers.
fn snap_descriptor(
    memory: &mut Mapped,
    base: u32,
    descriptor: &Descriptor,
    module: u32,
) -> Result<(), u32> {
    let count = modules::imports(memory, base, descriptor.lookup).count() as u32;
    if count == 0 {
        return Ok(());
    }
    let old = protect(descriptor.iat, 4 * count, PAGE_READWRITE)?;
    let ldr = ldr();
    let mut snapped = Ok(());
    // The imports are read through a copy of the handle while the slots are written through it.
    let image = *memory;
    for (index, import) in modules::imports(&image, base, descriptor.lookup).enumerate() {
        match modules::import_address(memory, ldr, module, import) {
            Ok(address) => memory.write(descriptor.iat + 4 * index as u32, address),
            Err(status) => {
                snapped = Err(match (status, import) {
                    // A forwarder naming a module the process has not loaded.
                    (STATUS_DLL_NOT_FOUND, _) => status,
                    (_, Import::Ordinal(_)) => STATUS_ORDINAL_NOT_FOUND,
                    (_, Import::Name(_)) => STATUS_ENTRYPOINT_NOT_FOUND,
                });
                report_import(memory, import, descriptor.name);
                break;
            }
        }
    }
    let _ = protect(descriptor.iat, 4 * count, old);
    snapped
}

/// Report an import that does not resolve, of the module an import descriptor names (its ANSI name
/// at `module`; see [`report`]).
#[inline(never)]
fn report_import(memory: &Mapped, import: Import, module: u32) {
    let mut formed = [0u16; NAME_ROOM];
    let length = modules::import_module_name(memory, module, &mut formed).unwrap_or(0);
    let mut shown = [0u8; 96];
    let module = narrow(&formed[..length], &mut shown);
    report(|line| match import {
        Import::Ordinal(ordinal) => write!(line, "ordinal {ordinal} was not found in {module}"),
        Import::Name(at) => {
            let mut text = [0u8; 96];
            let length = (0..text.len())
                .find(|&index| {
                    text[index] = memory.byte(at + index as u32);
                    text[index] == 0
                })
                .unwrap_or(text.len());
            let name = core::str::from_utf8(&text[..length]).unwrap_or("?");
            write!(line, "the entry point {name} was not found in {module}")
        }
    });
}

/// One reference fewer to `module`: a loaded module's last unloads it (a module the process
/// started with keeps its count).
pub(super) fn dereference(memory: &mut Mapped, module: Module) {
    let count = module.load_count(memory);
    module.set_load_count(memory, modules::released(count));
    if count == 1 {
        discard(memory, module, usize::MAX);
    }
}

/// Unload the loaded `module`: its entry point called with DLL_PROCESS_DETACH (lpReserved NULL)
/// when it had its DLL_PROCESS_ATTACH, out of the lists, the modules its first `referenced` import
/// descriptors name released (none for a module loaded unresolved, which referenced none), its
/// view unmapped, its entry freed.
fn discard(memory: &mut Mapped, module: Module, referenced: usize) {
    let base = base_of(memory, module);
    let referenced = if module.flags(memory) & flags::IMAGE_DLL == 0 {
        0
    } else {
        referenced
    };
    module.set_load_count(memory, 0);
    if module.flags(memory) & flags::PROCESS_ATTACH_CALLED != 0 {
        change_flags(memory, module, 0, flags::PROCESS_ATTACH_CALLED);
        count_attached(false);
        call_entry(memory, module, DLL_PROCESS_DETACH, 0);
    }
    modules::remove(memory, module);
    // The descriptors are read through a copy of the handle while the releases write through it.
    let image = *memory;
    for descriptor in modules::import_descriptors(&image, base).take(referenced) {
        if let Some(found) = find_import(memory, descriptor.name) {
            dereference(memory, found);
        }
    }
    unmap(base);
    sys::process_heap().free(&Native, 0, module.at() as usize);
}
