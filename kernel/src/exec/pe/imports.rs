//! The import walk, the tests' alone (ntdll's loader snaps every module's imports in user mode):
//! the import directory resolved module by module through a caller-supplied resolver, the IAT's
//! slots written, every malformed read a panic naming what it read.

use core::mem::size_of;

use rtl::image::{ImageImportDescriptor, DIRECTORY_IAT, DIRECTORY_IMPORT, ORDINAL_FLAG};
use rtl::pod::Pod;

use super::{get_cstr, Image, Unresolved};

/// The outcome of an import snap: descriptors walked and IAT slots written.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg(test)]
pub struct SnapResult {
    pub descriptors: usize,
    pub thunks: usize,
}

/// Bounds-check one of the import walk's reads: `what` at `[off, off + len)` must fit inside
/// `bytes`. Violations are malformed-image bounds, so they panic naming what was being read.
#[cfg(test)]
fn need(bytes: &[u8], off: usize, len: usize, what: &str) {
    let end = off.checked_add(len).unwrap_or_else(|| {
        panic!("{what} at 0x{off:x} wraps");
    });
    assert!(
        end <= bytes.len(),
        "{what} at [0x{off:x}, 0x{end:x}) exceeds the buffer size 0x{:x}",
        bytes.len()
    );
}

/// The `T` at `off`, for the import walk: one past the bytes panics naming `what` ([`need`]).
#[cfg(test)]
fn read_at<T: Pod>(bytes: &[u8], off: usize, what: &str) -> T {
    need(bytes, off, size_of::<T>(), what);
    T::read_from(bytes, off).expect("the bounds were checked")
}

#[cfg(test)]
fn write_u32(bytes: &mut [u8], off: usize, value: u32, what: &str) {
    need(bytes, off, 4, what);
    bytes[off..off + 4].copy_from_slice(&value.to_le_bytes());
}

/// A NUL-terminated string at `off`, for the import snapping's tests: an unterminated string is
/// malformed bytes, so it panics naming `what`; so does a non-UTF-8 one.
#[cfg(test)]
fn read_cstr<'a>(bytes: &'a [u8], off: usize, what: &str) -> &'a str {
    need(bytes, off, 1, what);
    get_cstr(bytes, off)
        .unwrap_or_else(|| panic!("{what} at 0x{off:x} is not NUL-terminated UTF-8"))
}

impl Image<'_> {
    /// The IAT region: the IAT directory when the linker emitted one, else the whole raw extent of
    /// the section holding the import directory. Call only when an import directory exists (the
    /// zero-import image never reaches here).
    #[cfg(test)]
    fn iat_region(&self) -> (u32, u32) {
        if let Some((rva, size)) = self.directory(DIRECTORY_IAT) {
            return (rva, size);
        }
        let (import_rva, _) = self
            .directory(DIRECTORY_IMPORT)
            .expect("the caller checked for an import directory");
        let s = self
            .sections()
            .find(|s| {
                import_rva >= s.virtual_address && import_rva < s.virtual_address + s.raw_size
            })
            .unwrap_or_else(|| panic!("unable to locate the IAT region"));
        (s.virtual_address, s.effective_vsize())
    }

    /// Read one import's name out of the file bytes. The name must live in file-backed bytes: the
    /// zero tail cannot hold names. The hint is read but never authoritative. An import by
    /// ordinal is named `#<ordinal>`, as the import dumps write it (a corpus program's own
    /// companion DLL may export by ordinal only; a system DLL's imports are by name).
    #[cfg(test)]
    fn import_name<'f>(&self, file: &'f [u8], thunk: u32) -> std::borrow::Cow<'f, str> {
        if thunk & ORDINAL_FLAG != 0 {
            return format!("#{}", thunk & 0xFFFF).into();
        }
        assert!(
            thunk < self.size_of_image(),
            "import name RVA 0x{thunk:x} is outside the image 0x{:x}",
            self.size_of_image()
        );
        let off = self.rva_to_offset(thunk).unwrap_or_else(|| {
            panic!("import name RVA 0x{thunk:x} is not backed by file data");
        });
        let _hint: u16 = read_at(file, off, "hint/name entry");
        read_cstr(file, off + 2, "import name").into()
    }

    /// A NUL-terminated string at `rva`, read out of the file bytes: it must lie inside the image
    /// and be file-backed.
    #[cfg(test)]
    fn file_cstr<'f>(&self, file: &'f [u8], rva: u32, what: &str) -> &'f str {
        assert!(
            rva < self.size_of_image(),
            "{what} RVA 0x{rva:x} is outside the image 0x{:x}",
            self.size_of_image()
        );
        let off = self.rva_to_offset(rva).unwrap_or_else(|| {
            panic!("{what} RVA 0x{rva:x} is not backed by file data");
        });
        read_cstr(file, off, what)
    }

    /// Resolve the import directory: `resolve` maps a (module, entry point) pair — the module as
    /// the descriptor spells it — to the address the IAT slot receives. Each IAT slot is
    /// written; the original thunk array is left untouched, and whatever the IAT held before
    /// (lookup values, or addresses a bind step wrote against some other build of the module)
    /// is never trusted. Descriptor and thunk reads come from the mapped image (what the loader
    /// actually walks); module and entry-point names come from the file bytes (they must be
    /// file-backed).
    #[cfg(test)]
    pub fn snap_imports(
        &self,
        file: &[u8],
        image: &mut [u8],
        mut resolve: impl FnMut(&str, &str) -> Result<u32, Unresolved>,
    ) -> SnapResult {
        let Some((import_rva, _)) = self.directory(DIRECTORY_IMPORT) else {
            // No import directory: nothing to snap (an importless program must end by fault).
            return SnapResult::default();
        };
        let (iat_base, iat_size) = self.iat_region();
        let mut result = SnapResult::default();
        let mut off = import_rva as usize;
        loop {
            let descriptor: ImageImportDescriptor = read_at(image, off, "import descriptor");
            // The all-zero descriptor ends the array.
            if descriptor.name == 0 || descriptor.first_thunk == 0 {
                break;
            }
            off += size_of::<ImageImportDescriptor>();
            result.descriptors += 1;
            let module = self.file_cstr(file, descriptor.name, "import module name");
            let first_thunk = descriptor.first_thunk;
            // An import with no live references is skipped.
            if read_at::<u32>(image, first_thunk as usize, "thunk slot") == 0 {
                continue;
            }
            // A thunk array pointer that does not point inside the image is bogus; the first-thunk
            // array is walked in place instead.
            let original_first_thunk = descriptor.original_first_thunk;
            let lookup = if original_first_thunk < self.size_of_headers()
                || original_first_thunk >= self.size_of_image()
            {
                first_thunk
            } else {
                original_first_thunk
            };
            let mut lookup_off = lookup as usize;
            let mut slot_off = first_thunk as usize;
            loop {
                let thunk: u32 = read_at(image, lookup_off, "thunk slot");
                // The zero slot ends the array.
                if thunk == 0 {
                    break;
                }
                let name = self.import_name(file, thunk);
                let address = match resolve(module, &name) {
                    Ok(address) => address,
                    Err(Unresolved::NoModule) => panic!("import module '{module}' is not loaded"),
                    Err(Unresolved::NoEntry) => {
                        panic!("entry point '{name}' not found in {module}")
                    }
                };
                write_u32(image, slot_off, address, "IAT slot");
                assert!(
                    slot_off >= iat_base as usize
                        && slot_off + 4 <= iat_base as usize + iat_size as usize,
                    "IAT slot at RVA 0x{slot_off:x} lies outside the IAT region [0x{iat_base:x}, 0x{:x})",
                    iat_base + iat_size
                );
                result.thunks += 1;
                lookup_off += 4;
                slot_off += 4;
            }
        }
        // A run-to-completion program must resolve at least one import: its exit path. A DLL may
        // import nothing.
        assert!(
            result.thunks > 0 || self.is_dll(),
            "image has no live imports (run-to-completion contract)"
        );
        result
    }
}

#[cfg(test)]
mod tests {
    use rtl::image::FILE_DLL;

    use super::*;
    use crate::exec::pe::same_module;
    use crate::exec::pe::testing::*;

    // exit0: NT at 0xb8, optional header at 0xd0, section table at 0x1b0; ret0: NT at 0xc8,
    // optional header at 0xe0, section table at 0x1c0. Import surfaces: exit0 has one import
    // (KERNEL32.dll!ExitProcess, hint/name at 0x2038, IL at 0x2030, IAT at 0x2000, module name at
    // 0x2046); ret0 has 35 (IL at 0x441c, IAT at 0x4000, module name at 0x4708).

    /// The ret0 import order, as the linker emitted it.
    const RET0_IMPORTS: [&str; 35] = [
        "VirtualFree",
        "GetVersion",
        "ExitProcess",
        "TerminateProcess",
        "GetCurrentProcess",
        "UnhandledExceptionFilter",
        "GetModuleFileNameA",
        "FreeEnvironmentStringsA",
        "FreeEnvironmentStringsW",
        "WideCharToMultiByte",
        "GetEnvironmentStrings",
        "GetEnvironmentStringsW",
        "SetHandleCount",
        "GetStdHandle",
        "GetFileType",
        "GetStartupInfoA",
        "HeapDestroy",
        "HeapCreate",
        "GetCommandLineA",
        "HeapFree",
        "RtlUnwind",
        "WriteFile",
        "HeapAlloc",
        "GetCPInfo",
        "GetACP",
        "GetOEMCP",
        "VirtualAlloc",
        "HeapReAlloc",
        "GetProcAddress",
        "LoadLibraryA",
        "MultiByteToWideChar",
        "LCMapStringA",
        "LCMapStringW",
        "GetStringTypeA",
        "GetStringTypeW",
    ];

    /// Map a fixture (or a mutated copy) and snap its imports against `table`, recording every name
    /// the resolver saw.
    fn snap<'f>(
        file: &'f [u8],
        table: &[(&str, u32)],
    ) -> (Image<'f>, Vec<u8>, SnapResult, Vec<String>) {
        let image = parse_ok(file);
        let mut mapped = vec![0u8; image.size_of_image() as usize];
        image.map_into(file, &mut mapped).unwrap();
        let mut seen: Vec<String> = Vec::new();
        let result = image.snap_imports(file, &mut mapped, |module: &str, name: &str| {
            if !same_module(module, "KERNEL32.dll") {
                return Err(Unresolved::NoModule);
            }
            seen.push(name.to_string());
            table
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, a)| *a)
                .ok_or(Unresolved::NoEntry)
        });
        (image, mapped, result, seen)
    }

    fn snap_default(file: &[u8]) -> (Image<'_>, Vec<u8>, SnapResult, Vec<String>) {
        // A full kernel32 stand-in covering both fixtures; the ret0 list contains ExitProcess
        // (index 2).
        let table: Vec<(&str, u32)> = RET0_IMPORTS
            .iter()
            .enumerate()
            .map(|(i, n)| (*n, 0x5000_0000 + i as u32))
            .collect();
        snap(file, &table)
    }

    #[test]
    fn absent_import_directory_snaps_zero_imports() {
        let bad = patched(EXIT0, |b| w32(b, off_dir(b, DIRECTORY_IMPORT), 0));
        let image = parse_ok(&bad);
        let mut mapped = vec![0u8; image.size_of_image() as usize];
        image.map_into(&bad, &mut mapped).unwrap();
        // Nothing to snap: the image imports nothing and must end by fault.
        assert_eq!(
            image.snap_imports(&bad, &mut mapped, |_, _| Err(Unresolved::NoModule)),
            SnapResult::default()
        );
    }

    #[test]
    fn exit0_snaps_its_single_import() {
        let (image, mapped, result, seen) = snap_default(EXIT0);
        assert_eq!(result.descriptors, 1);
        assert_eq!(result.thunks, 1);
        assert_eq!(seen, vec!["ExitProcess"]);
        // ExitProcess sits at index 2 of the stand-in table.
        assert_eq!(r32(&mapped, 0x2000), 0x5000_0002);
        // The terminator slot stays zero.
        assert_eq!(r32(&mapped, 0x2004), 0);
        assert_eq!(image.directory(DIRECTORY_IAT), Some((0x2000, 8)));
    }

    #[test]
    fn ret0_snaps_its_crt_startup_surface() {
        let (image, mapped, result, seen) = snap_default(RET0);
        assert_eq!(result.descriptors, 1);
        assert_eq!(result.thunks, 35);
        assert_eq!(seen.len(), 35);
        for (i, name) in RET0_IMPORTS.iter().enumerate() {
            assert_eq!(seen[i], *name);
            assert_eq!(r32(&mapped, 0x4000 + 4 * i), 0x5000_0000 + i as u32);
        }
        // The terminator slot stays zero.
        assert_eq!(r32(&mapped, 0x4000 + 4 * 35), 0);
        assert_eq!(image.directory(DIRECTORY_IAT), Some((0x4000, 0x90)));
    }

    #[test]
    fn lookup_array_is_preserved_by_the_snap() {
        for (src, il_rva, count) in [(EXIT0, 0x2030usize, 1usize), (RET0, 0x441c, 35)] {
            let (_, mapped, _, _) = snap_default(src);
            for i in 0..=count {
                let original = r32(src, il_rva + 4 * i);
                assert_eq!(r32(&mapped, il_rva + 4 * i), original);
            }
        }
    }

    #[test]
    fn iat_holds_lookup_values_before_the_snap() {
        let image = parse_ok(EXIT0);
        let mut mapped = vec![0u8; image.size_of_image() as usize];
        image.map_into(EXIT0, &mut mapped).unwrap();
        assert_eq!(r32(&mapped, 0x2000), 0x2038);
        assert_eq!(r32(&mapped, 0x2030), 0x2038);
    }

    #[test]
    fn bogus_lookup_pointer_falls_back_to_the_iat() {
        for oft in [0u32, 0x3000] {
            let bad = patched(EXIT0, |b| w32(b, 0x2008, oft));
            let (_, _, result, seen) = snap(&bad, &[("ExitProcess", 0x5000_1000)]);
            assert_eq!(result.thunks, 1);
            assert_eq!(seen, vec!["ExitProcess"]);
        }
    }

    #[test]
    #[should_panic(expected = "outside the image")]
    fn terminator_slot_is_not_assumed() {
        // The walk stops at the zero slot, not at a count: a nonzero value where the terminator
        // should be is walked as an import and fails on the bogus name.
        let bad = patched(EXIT0, |b| w32(b, 0x2034, 0x0000_beef));
        let _ = snap_default(&bad);
    }

    /// An import by ordinal reaches the resolver as `#<ordinal>` (here no export of the stand-in
    /// table, so the snap refuses it by that name).
    #[test]
    #[should_panic(expected = "entry point '#8248' not found")]
    fn ordinal_imports_reach_the_resolver_by_number() {
        let bad = patched(EXIT0, |b| w32(b, 0x2030, 0x8000_2038));
        let _ = snap_default(&bad);
    }

    #[test]
    #[should_panic(expected = "no live imports")]
    fn import_with_no_references_has_no_live_thunks() {
        let bad = patched(EXIT0, |b| w32(b, 0x2000, 0));
        let _ = snap_default(&bad);
    }

    #[test]
    #[should_panic(expected = "no live imports")]
    fn lookup_pointer_into_padding_yields_no_imports() {
        let bad = patched(EXIT0, |b| w32(b, 0x2008, 0x2ff0));
        let _ = snap_default(&bad);
    }

    #[test]
    #[should_panic(expected = "exceeds the buffer size")]
    fn lookup_pointer_at_image_end_panics() {
        let bad = patched(EXIT0, |b| w32(b, 0x2008, 0x2ffd));
        let _ = snap_default(&bad);
    }

    #[test]
    #[should_panic(expected = "import module name RVA 0x5000 is outside the image")]
    fn module_name_outside_image_panics() {
        let bad = patched(EXIT0, |b| w32(b, 0x2008 + 12, 0x5000));
        let _ = snap_default(&bad);
    }

    #[test]
    #[should_panic(expected = "not NUL-terminated")]
    fn unterminated_module_name_panics() {
        // Point the module name at a tail with no NUL before the image ends.
        let bad = patched(EXIT0, |b| {
            w32(b, 0x2008 + 12, 0x2ff8);
            b[0x2ff8..0x3000].fill(0xaa);
        });
        let _ = snap_default(&bad);
    }

    #[test]
    #[should_panic(expected = "exceeds the buffer size")]
    fn descriptor_at_image_end_panics() {
        let bad = patched(EXIT0, |b| w32(b, off_dir(b, DIRECTORY_IMPORT), 0x2ff8));
        let _ = snap_default(&bad);
    }

    #[test]
    fn hint_is_never_authoritative() {
        let wrong_hint = patched(EXIT0, |b| w16(b, 0x2038, 1));
        let (_, _, result, _) = snap(&wrong_hint, &[("ExitProcess", 0x5000_1000)]);
        assert_eq!(result.thunks, 1);
    }

    #[test]
    #[should_panic(expected = "not found in KERNEL32.dll")]
    fn renamed_export_misses() {
        let renamed = patched(EXIT0, |b| {
            b[0x203a..0x203a + 4].copy_from_slice(b"XitP");
        });
        let _ = snap_default(&renamed);
    }

    #[test]
    #[should_panic(expected = "not found in KERNEL32.dll")]
    fn missing_export_panics() {
        let _ = snap(EXIT0, &[("SomethingElse", 1)]);
    }

    #[test]
    #[should_panic(expected = "import module 'USER32.dll' is not loaded")]
    fn foreign_module_panics() {
        let bad = patched(EXIT0, |b| {
            b[0x2046..0x2046 + 11].copy_from_slice(b"USER32.dll\0");
        });
        let _ = snap_default(&bad);
    }

    #[test]
    fn the_resolver_sees_the_module_as_spelled() {
        let image = parse_ok(EXIT0);
        let mut mapped = vec![0u8; image.size_of_image() as usize];
        image.map_into(EXIT0, &mut mapped).unwrap();
        let mut asked: Vec<(String, String)> = Vec::new();
        image.snap_imports(EXIT0, &mut mapped, |module, name| {
            asked.push((module.to_string(), name.to_string()));
            Ok(0x5000_1000)
        });
        assert_eq!(
            asked,
            vec![("KERNEL32.dll".to_string(), "ExitProcess".to_string())]
        );
    }

    #[test]
    fn bound_iat_values_are_overwritten() {
        // A bind step pre-fills the IAT with addresses inside some build of the module and stamps
        // the descriptor's time-date field: the snap still resolves by name from the lookup array
        // and overwrites the slot.
        let bound = patched(EXIT0, |b| {
            w32(b, 0x2000, 0x7C4E_1234);
            w32(b, 0x2008 + 4, 0xFFFF_FFFF);
        });
        let (_, mapped, result, seen) = snap(&bound, &[("ExitProcess", 0x5000_1000)]);
        assert_eq!(result.thunks, 1);
        assert_eq!(seen, vec!["ExitProcess"]);
        assert_eq!(r32(&mapped, 0x2000), 0x5000_1000);
    }

    #[test]
    fn a_dll_may_import_nothing() {
        let bad = patched(EXIT0, |b| {
            w32(b, 0x2000, 0);
            let at = off_nt(b) + 22;
            w16(b, at, r16(b, at) | FILE_DLL);
        });
        let (_, _, result, _) = snap_default(&bad);
        assert_eq!(result.thunks, 0);
    }

    #[test]
    #[should_panic(expected = "outside the image")]
    fn import_name_outside_image_panics() {
        let bad = patched(EXIT0, |b| w32(b, 0x2030, 0x9000));
        let _ = snap_default(&bad);
    }

    #[test]
    #[should_panic(expected = "not backed by file data")]
    fn import_name_in_the_zero_tail_panics() {
        let bad = patched(EXIT0, |b| {
            w32(b, off_sec(b, 1) + S_VSIZE, 0x2000);
            w32(b, off_opt(b) + 56, 0x4000);
            w32(b, 0x2030, 0x3000);
        });
        let _ = snap_default(&bad);
    }

    #[test]
    fn cross_field_contract_holds_on_fixtures() {
        for src in [EXIT0, RET0] {
            let (image, _, result, _) = snap_default(src);
            // The IAT directory covers every slot the walk writes, terminator included.
            let (iat_rva, iat_size) = image.directory(DIRECTORY_IAT).unwrap();
            let ft = r32(
                src,
                image.directory(DIRECTORY_IMPORT).unwrap().0 as usize + 16,
            );
            assert!(ft >= iat_rva);
            assert!(ft + (result.thunks as u32 + 1) * 4 <= iat_rva + iat_size);
            // The entry point lies inside the executable section.
            assert_eq!(image.section(0).name_str(), ".text");
            assert!(image.entry_rva() >= image.section(0).virtual_address);
            assert!(image.entry_rva() < image.section(0).virtual_address + image.section_extent(0));
        }
    }
}
