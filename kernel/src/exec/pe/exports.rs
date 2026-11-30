//! The export directory of a mapped image: its entries by name and by ordinal, forwarders split
//! into their module and target, and module names compared as the loader compares them.

use rtl::image::{
    data_directory,
    ImageDosHeader,
    ImageExportDirectory,
    ImageNtHeaders32,
    DIRECTORY_EXPORT,
    DOS_MAGIC,
    MACHINE_I386,
    NT_SIGNATURE,
    PE32_MAGIC,
};
use rtl::pod::Pod;

use super::{get_cstr, span, Image};

/// What an export slot holds: an address in the exporting image (an RVA), or a forwarder — the
/// export lives in another module, named by a "MODULE.Name" or "MODULE.#ordinal" string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Export<'a> {
    Address(u32),
    Forwarder(&'a str),
}

/// A forwarder's target entry point: by name, or by ordinal ("MODULE.#ordinal").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForwardTarget<'a> {
    Name(&'a str),
    Ordinal(u32),
}

/// Split a forwarder string into its module and target. The module part is everything before the
/// first dot and carries no extension (".dll" is implied, see [`same_module`]); the target is
/// everything after it, dots included. `None` for a string without a dot or with an empty part —
/// malformed exports are the caller's to report.
pub fn split_forwarder(forwarder: &str) -> Option<(&str, ForwardTarget<'_>)> {
    let (module, entry) = forwarder.split_once('.')?;
    if module.is_empty() || entry.is_empty() {
        return None;
    }
    match entry.strip_prefix('#') {
        Some(digits) => Some((module, ForwardTarget::Ordinal(digits.parse().ok()?))),
        None => Some((module, ForwardTarget::Name(entry))),
    }
}

/// Whether two module names designate the same module: ASCII-case-insensitively, with a missing
/// extension standing for ".dll" (a forwarder names "NTDLL" for NTDLL.dll; an import descriptor
/// spells the extension out).
pub fn same_module(a: &str, b: &str) -> bool {
    // `full` spelled with an extension, `bare` without: equal when `full` is `bare` plus ".dll".
    fn implied_dll(full: &[u8], bare: &[u8]) -> bool {
        full.len() == bare.len() + 4
            && full[..bare.len()].eq_ignore_ascii_case(bare)
            && full[bare.len()..].eq_ignore_ascii_case(b".dll")
    }
    match (a.contains('.'), b.contains('.')) {
        (true, false) => implied_dll(a.as_bytes(), b.as_bytes()),
        (false, true) => implied_dll(b.as_bytes(), a.as_bytes()),
        _ => a.eq_ignore_ascii_case(b),
    }
}

/// The export directory of an image that is already mapped in memory — `mapped` begins at the
/// image's base, so RVAs are offsets into it (the kernel image at its base is the case: the
/// `.sys` loader resolves ntoskrnl.exe imports through it). None when the bytes are not a PE32
/// i386 image or the directory or one of its arrays does not lie inside `mapped`.
pub fn exports_of_mapped(mapped: &[u8]) -> Option<Exports> {
    let dos: ImageDosHeader = Pod::read_from(mapped, 0)?;
    if dos.e_magic != DOS_MAGIC {
        return None;
    }
    let nt: ImageNtHeaders32 = Pod::read_from(mapped, dos.e_lfanew as usize)?;
    if nt.signature != NT_SIGNATURE
        || nt.file_header.machine != MACHINE_I386
        || nt.optional_header.magic != PE32_MAGIC
    {
        return None;
    }
    let directory = data_directory(&nt, DIRECTORY_EXPORT)?;
    Exports::read(mapped, directory.virtual_address, directory.size)
}

/// An image's export directory, as read from the mapped image: where its three arrays live and how
/// they are numbered. Lookups read the arrays from the same mapped bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exports {
    /// The directory's own range: a function RVA inside it is a forwarder string.
    directory_rva: u32,
    directory_size: u32,
    /// The ordinal of the address table's first slot.
    pub ordinal_base: u32,
    pub num_functions: u32,
    pub num_names: u32,
    functions_rva: u32,
    names_rva: u32,
    name_ordinals_rva: u32,
}

impl Exports {
    /// The export directory at `rva` (`size` bytes) of the mapped image `mapped`, its arrays
    /// checked to lie inside the image. None when the directory or an array does not: the bytes
    /// are malformed.
    fn read(mapped: &[u8], rva: u32, size: u32) -> Option<Exports> {
        let directory: ImageExportDirectory = Pod::read_from(mapped, rva as usize)?;
        let exports = Exports {
            directory_rva: rva,
            directory_size: size,
            ordinal_base: directory.base,
            num_functions: directory.number_of_functions,
            num_names: directory.number_of_names,
            functions_rva: directory.address_of_functions,
            names_rva: directory.address_of_names,
            name_ordinals_rva: directory.address_of_name_ordinals,
        };
        // The arrays must lie inside the image: every lookup indexes them.
        let array = |rva: u32, count: u32, width: usize| {
            span(mapped, rva as usize, (count as usize).checked_mul(width)?).map(|_| ())
        };
        array(exports.functions_rva, exports.num_functions, 4)?;
        array(exports.names_rva, exports.num_names, 4)?;
        array(exports.name_ordinals_rva, exports.num_names, 2)?;
        Some(exports)
    }

    /// The export with this name. Names compare exactly (export names are case-sensitive); the name
    /// table is walked in full, so its sort order is not relied on. None as well when the walk
    /// meets malformed bytes: a name outside the image or unterminated, or a slot past the address
    /// table.
    pub fn by_name<'a>(&self, mapped: &'a [u8], name: &str) -> Option<Export<'a>> {
        for index in 0..self.num_names as usize {
            let name_rva: u32 = Pod::read_from(mapped, self.names_rva as usize + index * 4)?;
            if get_cstr(mapped, name_rva as usize)? == name {
                let slot: u16 =
                    Pod::read_from(mapped, self.name_ordinals_rva as usize + index * 2)?;
                // The name-ordinal table holds address-table indexes, not biased ordinals.
                if slot as u32 >= self.num_functions {
                    return None;
                }
                return self.slot(mapped, slot as u32);
            }
        }
        None
    }

    /// The export with this ordinal (biased by the directory's ordinal base).
    pub fn by_ordinal<'a>(&self, mapped: &'a [u8], ordinal: u32) -> Option<Export<'a>> {
        let slot = ordinal.checked_sub(self.ordinal_base)?;
        if slot >= self.num_functions {
            return None;
        }
        self.slot(mapped, slot)
    }

    /// Address-table slot `slot`: an unused slot (zero) exports nothing, nor does one whose RVA
    /// lies outside the image or names an unterminated forwarder.
    fn slot<'a>(&self, mapped: &'a [u8], slot: u32) -> Option<Export<'a>> {
        let rva: u32 = Pod::read_from(mapped, self.functions_rva as usize + slot as usize * 4)?;
        if rva == 0 {
            return None;
        }
        if rva >= self.directory_rva && rva - self.directory_rva < self.directory_size {
            return get_cstr(mapped, rva as usize).map(Export::Forwarder);
        }
        ((rva as usize) < mapped.len()).then_some(Export::Address(rva))
    }
}

impl Image<'_> {
    /// The export directory of the mapped image `mapped` (as [`Image::map_into`] builds it, or a
    /// file whose offsets are its RVAs), if the image has one. None as well when the directory or
    /// one of its arrays does not lie inside `mapped`: a malformed image exports nothing, so a
    /// damaged system DLL read from disk fails its lookups instead of panicking the kernel.
    pub fn exports(&self, mapped: &[u8]) -> Option<Exports> {
        let directory = data_directory(&self.nt, DIRECTORY_EXPORT)?;
        Exports::read(mapped, directory.virtual_address, directory.size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::pe::testing::*;

    // No DLL fixture exists yet: the export directory is synthesized into exit0's .rdata padding
    // (0x2100.., past the import surface's last byte at 0x2054), flagged as a DLL.

    /// One address-table slot of a synthesized export directory.
    #[derive(Clone, Copy)]
    enum Slot<'a> {
        Code(u32),
        Unused,
        Forward(&'a str),
    }

    /// Where the synthesized directory and its pieces live.
    const EXPORT_DIR: usize = 0x2100;
    const EXPORT_FUNCTIONS: usize = 0x2140;
    const EXPORT_NAMES: usize = 0x2200;
    const EXPORT_ORDINALS: usize = 0x2280;
    const EXPORT_STRINGS: usize = 0x2300;
    /// Forwarder strings must lie inside the directory's range: the range covers them.
    const EXPORT_FORWARDERS: usize = 0x2400;
    const EXPORT_DIR_SIZE: u32 = 0x400;

    /// exit0 as a DLL exporting `slots` from ordinal `base`, with `names` naming address-table
    /// slots. Names are written in the order given (a real linker sorts them).
    fn with_exports(base: u32, slots: &[Slot], names: &[(&str, u16)]) -> Vec<u8> {
        /// Write `s` NUL-terminated at `*at`, advance past it, and return its RVA.
        fn put_str(b: &mut [u8], at: &mut usize, s: &str) -> u32 {
            let rva = *at as u32;
            b[*at..*at + s.len()].copy_from_slice(s.as_bytes());
            b[*at + s.len()] = 0;
            *at += s.len() + 1;
            rva
        }
        patched(&as_dll(EXIT0), |b| {
            w32(b, off_dir(b, DIRECTORY_EXPORT), EXPORT_DIR as u32);
            w32(b, off_dir(b, DIRECTORY_EXPORT) + 4, EXPORT_DIR_SIZE);
            let mut strings = EXPORT_STRINGS;
            let module = put_str(b, &mut strings, "SYNTH.dll");
            w32(b, EXPORT_DIR + 12, module);
            w32(b, EXPORT_DIR + 16, base);
            w32(b, EXPORT_DIR + 20, slots.len() as u32);
            w32(b, EXPORT_DIR + 24, names.len() as u32);
            w32(b, EXPORT_DIR + 28, EXPORT_FUNCTIONS as u32);
            w32(b, EXPORT_DIR + 32, EXPORT_NAMES as u32);
            w32(b, EXPORT_DIR + 36, EXPORT_ORDINALS as u32);
            let mut forwarders = EXPORT_FORWARDERS;
            for (i, slot) in slots.iter().enumerate() {
                let value = match *slot {
                    Slot::Code(rva) => rva,
                    Slot::Unused => 0,
                    Slot::Forward(target) => put_str(b, &mut forwarders, target),
                };
                w32(b, EXPORT_FUNCTIONS + 4 * i, value);
            }
            for (i, (name, slot)) in names.iter().enumerate() {
                let rva = put_str(b, &mut strings, name);
                w32(b, EXPORT_NAMES + 4 * i, rva);
                w16(b, EXPORT_ORDINALS + 2 * i, *slot);
            }
        })
    }

    /// Map `file` and read its export directory.
    fn exports_of(file: &[u8]) -> (Vec<u8>, Exports) {
        let image = parse_ok(file);
        let mut mapped = vec![0u8; image.size_of_image() as usize];
        image.map_into(file, &mut mapped).unwrap();
        let exports = image.exports(&mapped).expect("export directory present");
        assert_eq!(
            image.exports(file),
            Some(exports),
            "the file reads the same: its offsets are its RVAs"
        );
        (mapped, exports)
    }

    /// A small export surface: ordinals 5..=8, slot 2 unused, slot 3 forwarded, one slot exported
    /// by ordinal only.
    fn synth() -> Vec<u8> {
        with_exports(
            5,
            &[
                Slot::Code(0x1000),
                Slot::Code(0x1008),
                Slot::Unused,
                Slot::Forward("NTDLL.RtlAllocateHeap"),
            ],
            &[("Alpha", 0), ("Forwarded", 3), ("Gamma", 1)],
        )
    }

    #[test]
    fn the_fixtures_export_nothing() {
        for src in [EXIT0, RET0] {
            let image = parse_ok(src);
            let mut mapped = vec![0u8; image.size_of_image() as usize];
            image.map_into(src, &mut mapped).unwrap();
            assert_eq!(image.exports(&mapped), None);
        }
    }

    #[test]
    fn export_directory_fields_parse() {
        let (_, exports) = exports_of(&synth());
        assert_eq!(exports.ordinal_base, 5);
        assert_eq!(exports.num_functions, 4);
        assert_eq!(exports.num_names, 3);
    }

    #[test]
    fn exports_resolve_by_name() {
        let (mapped, exports) = exports_of(&synth());
        assert_eq!(
            exports.by_name(&mapped, "Alpha"),
            Some(Export::Address(0x1000))
        );
        assert_eq!(
            exports.by_name(&mapped, "Gamma"),
            Some(Export::Address(0x1008))
        );
        // Export names are case-sensitive, and a missing name is no export.
        assert_eq!(exports.by_name(&mapped, "alpha"), None);
        assert_eq!(exports.by_name(&mapped, "Delta"), None);
    }

    #[test]
    fn exports_resolve_by_ordinal() {
        let (mapped, exports) = exports_of(&synth());
        assert_eq!(
            exports.by_ordinal(&mapped, 5),
            Some(Export::Address(0x1000))
        );
        assert_eq!(
            exports.by_ordinal(&mapped, 6),
            Some(Export::Address(0x1008))
        );
        // The unused slot exports nothing; ordinals outside [base, base + count) are no exports.
        assert_eq!(exports.by_ordinal(&mapped, 7), None);
        assert_eq!(exports.by_ordinal(&mapped, 4), None);
        assert_eq!(exports.by_ordinal(&mapped, 9), None);
    }

    #[test]
    fn a_slot_inside_the_directory_is_a_forwarder() {
        let (mapped, exports) = exports_of(&synth());
        let forwarded = Some(Export::Forwarder("NTDLL.RtlAllocateHeap"));
        assert_eq!(exports.by_name(&mapped, "Forwarded"), forwarded);
        assert_eq!(exports.by_ordinal(&mapped, 8), forwarded);
    }

    #[test]
    fn the_name_table_order_is_not_relied_on() {
        let unsorted = with_exports(
            1,
            &[Slot::Code(0x1000), Slot::Code(0x1004)],
            &[("Zulu", 0), ("Alpha", 1)],
        );
        let (mapped, exports) = exports_of(&unsorted);
        assert_eq!(
            exports.by_name(&mapped, "Alpha"),
            Some(Export::Address(0x1004))
        );
        assert_eq!(
            exports.by_name(&mapped, "Zulu"),
            Some(Export::Address(0x1000))
        );
    }

    #[test]
    fn a_name_past_the_address_table_is_no_export() {
        let bad = with_exports(5, &[Slot::Code(0x1000); 4], &[("Alpha", 4)]);
        let (mapped, exports) = exports_of(&bad);
        assert_eq!(exports.by_name(&mapped, "Alpha"), None);
    }

    #[test]
    fn an_address_table_past_the_image_is_no_directory() {
        let bad = patched(&synth(), |b| w32(b, EXPORT_DIR + 20, 0x1000));
        let image = parse_ok(&bad);
        let mut mapped = vec![0u8; image.size_of_image() as usize];
        image.map_into(&bad, &mut mapped).unwrap();
        assert_eq!(image.exports(&mapped), None);
    }

    #[test]
    fn an_export_rva_past_the_image_is_no_export() {
        let bad = with_exports(1, &[Slot::Code(0x9000)], &[("Far", 0)]);
        let (mapped, exports) = exports_of(&bad);
        assert_eq!(exports.by_name(&mapped, "Far"), None);
        assert_eq!(exports.by_ordinal(&mapped, 1), None);
    }

    /// A name-table entry pointing outside the image is malformed bytes: the lookup that meets it
    /// finds nothing, where it used to panic the kernel reading a damaged system DLL from disk.
    #[test]
    fn a_name_rva_past_the_image_is_no_export() {
        let bad = patched(&synth(), |b| w32(b, EXPORT_NAMES, 0x9000));
        let (mapped, exports) = exports_of(&bad);
        assert_eq!(exports.by_name(&mapped, "Alpha"), None);
        // The ordinal path never reads the names.
        assert_eq!(
            exports.by_ordinal(&mapped, 5),
            Some(Export::Address(0x1000))
        );
    }

    /// A name that runs to the image's end without a NUL is no name either.
    #[test]
    fn an_unterminated_name_is_no_export() {
        let file = synth();
        let image = parse_ok(&file);
        let mut mapped = vec![0u8; image.size_of_image() as usize];
        image.map_into(&file, &mut mapped).unwrap();
        let end = mapped.len();
        mapped[end - 4..].copy_from_slice(b"Tail");
        w32(&mut mapped, EXPORT_NAMES, (end - 4) as u32);
        let exports = image.exports(&mapped).expect("the directory still reads");
        assert_eq!(exports.by_name(&mapped, "Alpha"), None);
    }

    /// An export directory entry whose directory runs past the mapped bytes reads no directory:
    /// none, not a panic.
    #[test]
    fn a_directory_past_the_image_reads_no_directory() {
        let bad = patched(&synth(), |b| w32(b, off_dir(b, DIRECTORY_EXPORT), 0x2FF0));
        let image = parse_ok(&bad);
        let mut mapped = vec![0u8; image.size_of_image() as usize];
        image.map_into(&bad, &mut mapped).unwrap();
        assert_eq!(image.exports(&mapped), None);
    }

    #[test]
    fn forwarders_split_into_module_and_target() {
        assert_eq!(
            split_forwarder("NTDLL.RtlAllocateHeap"),
            Some(("NTDLL", ForwardTarget::Name("RtlAllocateHeap")))
        );
        assert_eq!(
            split_forwarder("NTDLL.#12"),
            Some(("NTDLL", ForwardTarget::Ordinal(12)))
        );
        // The first dot splits: everything after it is the entry, dots and all.
        assert_eq!(
            split_forwarder("API.MS.Entry"),
            Some(("API", ForwardTarget::Name("MS.Entry")))
        );
        assert_eq!(
            split_forwarder("NTDLL.#12.x"),
            None,
            "an ordinal target is digits alone"
        );
        for bad in ["NTDLL", ".Entry", "NTDLL.", "NTDLL.#", "NTDLL.#x1"] {
            assert_eq!(split_forwarder(bad), None, "{bad}");
        }
    }

    #[test]
    fn module_names_match_with_an_implied_dll_extension() {
        assert!(same_module("KERNEL32.dll", "kernel32.DLL"));
        assert!(same_module("NTDLL", "ntdll.dll"));
        assert!(same_module("ntdll.dll", "NTDLL"));
        assert!(same_module("NTDLL", "ntdll"));
        assert!(!same_module("NTDLL", "NTDLL.EXE"));
        assert!(!same_module("KERNEL32.dll", "KERNEL.dll"));
        assert!(!same_module("KERNEL", "KERNEL32.dll"));
    }
}
