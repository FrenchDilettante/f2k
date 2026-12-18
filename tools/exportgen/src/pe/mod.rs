//! PE32 images emitted from ELF links, as the Microsoft PE/COFF specification lays them out:
//! the kernel's image `ntoskrnl.exe` ([`emit`], from the kernel's link and its export spec), and
//! the loadable driver images `fastfat.sys` ([`emit_driver`], from a driver's link and its spec —
//! [`driver`]), which carry an import directory the `.sys` loader snaps at load.
//!
//! The link ([`Linked::from_elf`]) lays the image out the way its PE32 form maps it: the headers'
//! page at the image base, then `.text`, `.rdata`, `.data` and `.bss`, each page-aligned and
//! adjacent, so their RVAs are final when the linker is done. What only the finished link can
//! give comes after them, as the sections the specification names for it: `.edata`, the export
//! directory, generated from the spec (each implemented export's name and its ordinal to its
//! `f2k_export_<body>` symbol's RVA), `.idata`, a driver image's import directory (its import
//! slots live in the link's data, one slot per import, in the spec's order), and `.reloc`, the
//! base relocations, one `IMAGE_REL_BASED_HIGHLOW` per absolute address the link wrote into the
//! image (from the relocations `--emit-relocs` keeps). The kernel's image imports nothing.
//!
//! The section and file alignments are both a page, so the headers and the initialized sections
//! lie in the file where they lie in the image; only the generated sections, which follow `.bss`
//! in the image, sit lower in the file than in memory. The checksum is the image checksum Windows
//! computes (CheckSumMappedFile's): the file's 16-bit words summed with their carries folded
//! back, the checksum field counted as zero, plus the file's length.
//!
//! [`read`] reads an image back; [`check`] and [`check_driver`] hold an emitted image to what it
//! was emitted from.

use crate::elf::{self, Elf};

mod driver;
mod emit;
mod read;

pub use driver::{
    check_driver,
    emit_driver,
    load_driver_spec,
    DriverExport,
    DriverImport,
    DriverSpec,
};
pub use emit::{checksum, emit, exports, Exported, ImageSection};
pub use read::{check, read, Image, ImportEntry, Imported};

/// The headers' size, and both alignments: a page.
pub const ALIGNMENT: u32 = 0x1000;

// The format's constants and its structures' sizes the image is written with: a copy of the
// runtime library's (`rtl::image`, the one definition the kernel and its loaders read images by),
// since rtl's build runs this crate and so this crate cannot depend on rtl. The boot loader's
// tests, which see both, hold each to rtl's.

/// "MZ", "PE\0\0", and the optional header's magic: PE32.
pub const DOS_MAGIC: u16 = 0x5A4D;
pub const NT_SIGNATURE: u32 = 0x0000_4550;
pub const PE32_MAGIC: u16 = 0x010B;
/// IMAGE_FILE_MACHINE_I386.
pub const MACHINE_I386: u16 = 0x014C;
/// IMAGE_SUBSYSTEM_NATIVE: a kernel-mode image, no Win32 subsystem.
pub const SUBSYSTEM_NATIVE: u16 = 1;
/// The file header's characteristics: IMAGE_FILE_RELOCS_STRIPPED (an image without base
/// relocations, which loads only at its base), IMAGE_FILE_EXECUTABLE_IMAGE,
/// IMAGE_FILE_32BIT_MACHINE.
pub const FILE_RELOCS_STRIPPED: u16 = 0x0001;
pub const FILE_EXECUTABLE_IMAGE: u16 = 0x0002;
pub const FILE_32BIT_MACHINE: u16 = 0x0100;
/// The characteristics the image always carries (relocations kept: the image may be rebased).
pub const CHARACTERISTICS: u16 = FILE_EXECUTABLE_IMAGE | FILE_32BIT_MACHINE;
/// The section characteristics: code, initialized data, uninitialized data; discardable;
/// executable, readable, writable.
pub const SCN_CNT_CODE: u32 = 0x0000_0020;
pub const SCN_CNT_INITIALIZED_DATA: u32 = 0x0000_0040;
pub const SCN_CNT_UNINITIALIZED_DATA: u32 = 0x0000_0080;
pub const SCN_MEM_DISCARDABLE: u32 = 0x0200_0000;
pub const SCN_MEM_EXECUTE: u32 = 0x2000_0000;
pub const SCN_MEM_READ: u32 = 0x4000_0000;
pub const SCN_MEM_WRITE: u32 = 0x8000_0000;
/// The data directories the image fills: the import table (a driver image's), the export table,
/// the base relocation table; and the format's count of them.
pub const DIRECTORY_IMPORT: usize = 1;
pub const DIRECTORY_EXPORT: usize = 0;
pub const DIRECTORY_BASERELOC: usize = 5;
pub const NUMBER_OF_DIRECTORIES: usize = 16;
/// A base relocation's type: IMAGE_REL_BASED_ABSOLUTE (padding), IMAGE_REL_BASED_HIGHLOW (the
/// delta added to the dword at the offset).
pub const REL_BASED_ABSOLUTE: u16 = 0;
pub const REL_BASED_HIGHLOW: u16 = 3;
/// IMAGE_DOS_HEADER's size, IMAGE_FILE_HEADER's, IMAGE_OPTIONAL_HEADER32's,
/// IMAGE_EXPORT_DIRECTORY's, IMAGE_SECTION_HEADER's.
pub const DOS_HEADER_SIZE: usize = 0x40;
pub const FILE_HEADER_SIZE: usize = 0x14;
pub const OPTIONAL_HEADER_SIZE: usize = 0xE0;
pub const EXPORT_DIRECTORY_SIZE: usize = 0x28;
pub const SECTION_HEADER_SIZE: usize = 0x28;
/// The checksum's offset in the optional header.
pub const CHECKSUM_FIELD: usize = 0x40;

/// The prefix a spec's native body carries as a symbol of the kernel.
pub const EXPORT_PREFIX: &str = "f2k_export_";

/// The DOS stub's program, run from the paragraph after the 64-byte header: print the message
/// that follows it (`push cs; pop ds; mov dx, 14; mov ah, 9; int 21h`), then exit with code 1
/// (`mov ax, 4C01h; int 21h`).
const DOS_PROGRAM: [u8; 14] = [
    0x0E, 0x1F, 0xBA, 0x0E, 0x00, 0xB4, 0x09, 0xCD, 0x21, 0xB8, 0x01, 0x4C, 0xCD, 0x21,
];
const DOS_MESSAGE: &[u8] = b"This image is the F2K kernel: it does not run under DOS.\r\n$";

fn align_up(value: u32, alignment: u32) -> u32 {
    value.next_multiple_of(alignment)
}

/// What a linked section holds, as its PE section is marked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectionKind {
    /// Code: executable, readable (`.text`).
    Code,
    /// Constant data: readable (`.rdata`).
    ReadOnly,
    /// Initialized data: readable, writable (`.data`).
    Data,
    /// Zero-filled data, without file contents: readable, writable (`.bss`).
    Uninitialized,
}

impl SectionKind {
    /// Its section characteristics.
    pub fn characteristics(self) -> u32 {
        match self {
            SectionKind::Code => SCN_CNT_CODE | SCN_MEM_EXECUTE | SCN_MEM_READ,
            SectionKind::ReadOnly => SCN_CNT_INITIALIZED_DATA | SCN_MEM_READ,
            SectionKind::Data => SCN_CNT_INITIALIZED_DATA | SCN_MEM_READ | SCN_MEM_WRITE,
            SectionKind::Uninitialized => SCN_CNT_UNINITIALIZED_DATA | SCN_MEM_READ | SCN_MEM_WRITE,
        }
    }
}

/// The sections the link lays out, in their order, by their names (the ELF's output sections and
/// the image's alike).
pub const LINKED_SECTIONS: [(&str, SectionKind); 4] = [
    (".text", SectionKind::Code),
    (".rdata", SectionKind::ReadOnly),
    (".data", SectionKind::Data),
    (".bss", SectionKind::Uninitialized),
];

/// One of the link's sections, as the image carries it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkedSection {
    pub name: String,
    pub kind: SectionKind,
    pub rva: u32,
    /// Its size in memory.
    pub size: u32,
    /// Its contents (`size` bytes; none for an uninitialized section).
    pub data: Vec<u8>,
}

/// One symbol the link defines in the image: a function, a data object, or a plain label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkedSymbol {
    pub name: String,
    pub rva: u32,
    pub size: u32,
    /// Its ELF type ([`elf::STT_FUNC`], [`elf::STT_OBJECT`], or another).
    pub kind: u8,
}

/// The kernel's link, as the image is made of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Linked {
    /// The address the image is linked at (the link's `__ImageBase`).
    pub image_base: u32,
    /// The entry point's RVA.
    pub entry: u32,
    /// The [`LINKED_SECTIONS`], in order.
    pub sections: Vec<LinkedSection>,
    /// Where the link wrote an absolute address of the image: each dword's RVA, ascending.
    pub fixups: Vec<u32>,
    /// The symbols the link defines in the image.
    pub symbols: Vec<LinkedSymbol>,
}

impl Linked {
    /// The link as the ELF `elf` holds it: its four sections where the image maps them (the first
    /// a page past `__ImageBase`, each page-aligned right after the previous one), its entry, its
    /// symbols, and the fixups its `R_386_32` relocations call for. A relocation against a symbol
    /// of the image moves with it: an absolute one needs a fixup, a PC-relative one (`R_386_PC32`,
    /// or `R_386_PLT32`, a call the static link resolves to the function itself) none. An absolute
    /// relocation against an absolute symbol whose value lies outside the image needs nothing; the
    /// other cases cannot be rebased and are refused, as is any other relocation type.
    pub fn from_elf(elf: &Elf) -> Result<Linked, String> {
        let image_base = elf
            .symbol("__ImageBase")
            .ok_or("the link defines no __ImageBase")?
            .value;
        let allocated: Vec<&elf::Section> = elf
            .sections
            .iter()
            .filter(|s| s.allocated() && s.size > 0)
            .collect();
        let names: Vec<&str> = allocated.iter().map(|s| s.name.as_str()).collect();
        let expected: Vec<&str> = LINKED_SECTIONS.iter().map(|(name, _)| *name).collect();
        if names != expected {
            return Err(format!(
                "the link's allocated sections are {names:?}, not {expected:?}"
            ));
        }
        let mut sections = Vec::new();
        let mut next = image_base
            .checked_add(ALIGNMENT)
            .ok_or("__ImageBase too high")?;
        for (section, (name, kind)) in allocated.iter().zip(LINKED_SECTIONS) {
            if section.address != next {
                return Err(format!(
                    "{name} is linked at {:#x}, not {next:#x} (a page past the image base, or \
                     page-aligned right after the previous section)",
                    section.address
                ));
            }
            let (writable, executable) = (
                section.flags & elf::SHF_WRITE != 0,
                section.flags & elf::SHF_EXECINSTR != 0,
            );
            let flags_fit = match kind {
                SectionKind::Code => executable && !writable,
                SectionKind::ReadOnly => !executable && !writable,
                SectionKind::Data => !executable && writable,
                SectionKind::Uninitialized => writable && section.kind == elf::SHT_NOBITS,
            };
            if !flags_fit
                || (kind != SectionKind::Uninitialized) == (section.kind == elf::SHT_NOBITS)
            {
                return Err(format!(
                    "{name}'s flags or type do not fit a {kind:?} section"
                ));
            }
            sections.push(LinkedSection {
                name: name.to_string(),
                kind,
                rva: section.address - image_base,
                size: section.size,
                data: elf.data(section)?.to_vec(),
            });
            next = align_up(section.address + section.size, ALIGNMENT);
        }
        let image_end = next;
        let image_sections: Vec<usize> = allocated.iter().map(|s| s.index).collect();
        let in_image = |section: u16| image_sections.contains(&(section as usize));

        let entry = elf.entry.wrapping_sub(image_base);
        let text = &sections[0];
        if !(text.rva..text.rva + text.size).contains(&entry) {
            return Err(format!("the entry point {:#x} is not in .text", elf.entry));
        }

        let mut fixups = Vec::new();
        for table in elf.sections.iter().filter(|s| s.kind == elf::SHT_REL) {
            // Relocations of sections the image does not map (debugging information) do not
            // concern it.
            let Some(position) = allocated
                .iter()
                .position(|s| s.index == table.info as usize)
            else {
                continue;
            };
            let target = &sections[position];
            for relocation in elf.relocations(table)? {
                let symbol = elf.symbols.get(relocation.symbol).ok_or_else(|| {
                    format!(
                        "{}: a relocation names symbol {}, past the table",
                        table.name, relocation.symbol
                    )
                })?;
                let rva = relocation.offset.wrapping_sub(image_base);
                let at = rva.wrapping_sub(target.rva) as usize;
                if at + 4 > target.data.len() {
                    return Err(format!(
                        "{}: a relocation at {:#x} lies outside {}",
                        table.name, relocation.offset, target.name
                    ));
                }
                let word = u32::from_le_bytes(target.data[at..at + 4].try_into().unwrap());
                let names_image = in_image(symbol.section);
                let names = || {
                    if symbol.name.is_empty() {
                        "a section".to_string()
                    } else {
                        symbol.name.clone()
                    }
                };
                match relocation.kind {
                    elf::R_386_NONE => {}
                    elf::R_386_32 if names_image => fixups.push(rva),
                    elf::R_386_32 if symbol.section == elf::SHN_ABS => {
                        if (image_base..=image_end).contains(&word) {
                            return Err(format!(
                                "{:#x}: an absolute symbol ({}) gives an address of the image: \
                                 define it in a section, so the image can be rebased",
                                relocation.offset,
                                names()
                            ));
                        }
                    }
                    elf::R_386_PC32 | elf::R_386_PLT32 if names_image => {}
                    kind @ (elf::R_386_32 | elf::R_386_PC32 | elf::R_386_PLT32) => {
                        return Err(format!(
                            "{:#x}: a relocation of type {kind} against {} (outside the image) \
                             cannot be rebased",
                            relocation.offset,
                            names()
                        ))
                    }
                    kind => {
                        return Err(format!(
                            "{:#x}: relocation type {kind} (only R_386_32, R_386_PC32 and \
                             R_386_PLT32 can be carried into the image)",
                            relocation.offset
                        ))
                    }
                }
            }
        }
        fixups.sort_unstable();
        fixups.dedup();

        let symbols = elf
            .symbols
            .iter()
            .filter(|s| !s.name.is_empty() && in_image(s.section) && s.kind() != 3 && s.kind() != 4)
            .map(|s| LinkedSymbol {
                name: s.name.clone(),
                rva: s.value - image_base,
                size: s.size,
                kind: s.kind(),
            })
            .collect();
        Ok(Linked {
            image_base,
            entry,
            sections,
            fixups,
            symbols,
        })
    }

    /// The RVA just past the link's last section, page-aligned.
    pub fn end(&self) -> u32 {
        let last = self.sections.last().expect("a link has its sections");
        align_up(last.rva + last.size, ALIGNMENT)
    }
}

#[cfg(test)]
mod tests {
    use super::emit::{base_relocations, export_directory};
    use super::*;
    use crate::elf::tests::Built;
    use crate::elf::{SHF_ALLOC, SHF_EXECINSTR, SHF_WRITE, SHT_NOBITS, SHT_PROGBITS};
    use crate::parse_spec;
    use crate::Spec;

    pub(crate) const BASE: u32 = 0x8040_0000;

    /// A kernel spec: two natives (one a variable, one with the platform's ordinal), and the
    /// catalogue, one record numbered and one not.
    const KERNEL: &str = r#"
[[group]]
key = "rtl"
title = "runtime library"

[[export]]
name = "RtlInitAnsiString"
group = "rtl"
args = ["ptr DestinationString", "strA? SourceString"]
impl = { native = "RtlInitAnsiString" }
fails = "void"

[[export]]
name = "KeTickCount"
group = "rtl"
impl = { native = "KeTickCount" }
data = true
ordinal = 4

[[export]]
name = "ExAllocatePool"
ordinal = 2

[[export]]
name = "KeBugCheckEx"
"#;

    /// A link of the four sections: .text at a page past the base (two pages of it), .rdata,
    /// .data, then .bss; the natives' bodies and two other symbols; fixups on two pages.
    pub(crate) fn linked() -> Linked {
        let section = |name: &str, kind, rva, data: Vec<u8>, size| LinkedSection {
            name: name.into(),
            kind,
            rva,
            size,
            data,
        };
        let symbol = |name: &str, rva, size, kind| LinkedSymbol {
            name: name.into(),
            rva,
            size,
            kind,
        };
        Linked {
            image_base: BASE,
            entry: 0x1010,
            sections: vec![
                section(
                    ".text",
                    SectionKind::Code,
                    0x1000,
                    (0..0x1800).map(|i| i as u8).collect(),
                    0x1800,
                ),
                section(
                    ".rdata",
                    SectionKind::ReadOnly,
                    0x3000,
                    vec![0x52; 0x100],
                    0x100,
                ),
                section(
                    ".data",
                    SectionKind::Data,
                    0x4000,
                    vec![0x44; 0x1004],
                    0x1004,
                ),
                section(
                    ".bss",
                    SectionKind::Uninitialized,
                    0x6000,
                    Vec::new(),
                    0x3000,
                ),
            ],
            fixups: vec![0x1004, 0x1100, 0x2008, 0x4000],
            symbols: vec![
                symbol("_start", 0x1010, 0x20, elf::STT_FUNC),
                symbol("f2k_export_RtlInitAnsiString", 0x1200, 0x40, elf::STT_FUNC),
                symbol("f2k_export_KeTickCount", 0x6010, 8, elf::STT_OBJECT),
                symbol("memcpy", 0x1400, 12, elf::STT_FUNC),
            ],
        }
    }

    pub(crate) fn spec() -> Spec {
        let spec = parse_spec(KERNEL).unwrap();
        crate::check_kernel(&spec).unwrap();
        spec
    }

    /// The headers: MZ and its stub, the PE signature, an i386 PE32 image at the link's base with
    /// page alignments and its headers' page, the native subsystem at version 5.0, relocations
    /// kept, the entry point the link's.
    #[test]
    fn the_headers_are_a_native_pe32_image_at_the_links_base() {
        let file = emit(&linked(), &spec(), "ntoskrnl.exe").unwrap();
        assert_eq!(&file[..2], b"MZ");
        let lfanew = u32::from_le_bytes(file[0x3C..0x40].try_into().unwrap()) as usize;
        assert_eq!(&file[lfanew..lfanew + 4], b"PE\0\0");
        assert!(file[0x40..lfanew].windows(4).any(|w| w == b"F2K "));
        let image = read(&file).unwrap();
        assert_eq!(image.machine, MACHINE_I386);
        assert_eq!(image.characteristics, 0x0102);
        assert_eq!(image.image_base, BASE);
        assert_eq!(
            (image.section_alignment, image.file_alignment),
            (0x1000, 0x1000)
        );
        assert_eq!(image.size_of_headers, 0x1000);
        assert_eq!(image.subsystem, SUBSYSTEM_NATIVE);
        assert_eq!(image.subsystem_version, (5, 0));
        assert_eq!(image.entry, 0x1010);
        // The import directory is empty: the image imports nothing.
        assert_eq!(image.directories[1], (0, 0));
        assert_eq!(image.directories.len(), 16);
    }

    /// The sections: the link's four at their RVAs and sizes, marked by their kinds, the
    /// initialized ones' contents where the image maps them, .bss without file data; then the
    /// export directory and the base relocations after .bss, adjacent, and the image's size their
    /// end.
    #[test]
    fn the_sections_are_the_links_then_the_directories() {
        let linked = linked();
        let file = emit(&linked, &spec(), "ntoskrnl.exe").unwrap();
        let image = read(&file).unwrap();
        let names: Vec<&str> = image.sections.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            [".text", ".rdata", ".data", ".bss", ".edata", ".reloc"]
        );
        let text = &image.sections[0];
        assert_eq!((text.virtual_address, text.virtual_size), (0x1000, 0x1800));
        assert_eq!(text.characteristics, 0x6000_0020);
        assert_eq!(image.sections[1].characteristics, 0x4000_0040);
        assert_eq!(image.sections[2].characteristics, 0xC000_0040);
        let bss = &image.sections[3];
        assert_eq!((bss.virtual_address, bss.virtual_size), (0x6000, 0x3000));
        assert_eq!(
            (bss.raw_offset, bss.raw_size, bss.characteristics),
            (0, 0, 0xC000_0080)
        );
        for section in &image.sections[..3] {
            // The headers and the initialized sections lie in the file where they lie in memory.
            assert_eq!(
                section.raw_offset, section.virtual_address,
                "{}",
                section.name
            );
            assert_eq!(section.raw_size % 0x1000, 0);
        }
        for linked in &linked.sections[..3] {
            let at = linked.rva as usize;
            assert_eq!(
                &file[at..at + linked.data.len()],
                &linked.data[..],
                "{}",
                linked.name
            );
        }
        let (edata, reloc) = (&image.sections[4], &image.sections[5]);
        assert_eq!(edata.virtual_address, 0x9000);
        assert_eq!(edata.characteristics, 0x4000_0040);
        assert_eq!(reloc.virtual_address, 0xA000);
        assert_eq!(reloc.characteristics, 0x4200_0040);
        // In the file, they follow .data: .bss takes no room there.
        assert_eq!(edata.raw_offset, 0x6000);
        assert_eq!(reloc.raw_offset, 0x7000);
        assert_eq!(file.len(), 0x8000);
        assert_eq!(image.size_of_image, 0xB000);
        assert_eq!(image.directories[DIRECTORY_EXPORT].0, 0x9000);
        assert_eq!(
            image.directories[DIRECTORY_BASERELOC],
            (0xA000, reloc.virtual_size)
        );
        check(&file, &linked, &spec(), "ntoskrnl.exe").unwrap();
    }

    /// The export directory: the module's name, each native at its body's RVA, the ordinals the
    /// spec gives or the next ones free (the catalogue's numbered record holds its own); the
    /// catalogued records exported by none; the name table in byte order.
    #[test]
    fn the_export_directory_is_the_specs() {
        let file = emit(&linked(), &spec(), "ntoskrnl.exe").unwrap();
        let image = read(&file).unwrap();
        assert_eq!(image.module, "ntoskrnl.exe");
        assert_eq!(
            image.exports,
            [
                Exported {
                    name: "KeTickCount".into(),
                    ordinal: 4,
                    rva: 0x6010
                },
                Exported {
                    name: "RtlInitAnsiString".into(),
                    ordinal: 1,
                    rva: 0x1200
                },
            ]
        );
        // The address table runs from ordinal 1 to 4: the two gaps' slots are zero.
        let (directory, _) = image.directories[DIRECTORY_EXPORT];
        let at = image.offset_of(directory).unwrap();
        let word = |offset: usize| {
            u32::from_le_bytes(file[at + offset..at + offset + 4].try_into().unwrap())
        };
        assert_eq!((word(0x10), word(0x14), word(0x18)), (1, 4, 2));
        let table = image.offset_of(word(0x1C)).unwrap();
        let slots: Vec<u32> = (0..4)
            .map(|i| u32::from_le_bytes(file[table + 4 * i..table + 4 * i + 4].try_into().unwrap()))
            .collect();
        assert_eq!(slots, [0x1200, 0, 0, 0x6010]);
        // A native whose body the link does not define is refused.
        let mut missing = linked();
        missing
            .symbols
            .retain(|s| s.name != "f2k_export_KeTickCount");
        let error = emit(&missing, &spec(), "ntoskrnl.exe").unwrap_err();
        assert!(error.contains("f2k_export_KeTickCount"), "{error}");
    }

    /// The spec with nothing implemented gives an empty directory that still names the module.
    #[test]
    fn a_spec_without_implementations_exports_nothing() {
        let spec = parse_spec("[[export]]\nname = \"KeBugCheckEx\"\n").unwrap();
        let file = emit(&linked(), &spec, "ntoskrnl.exe").unwrap();
        let image = read(&file).unwrap();
        assert_eq!(image.module, "ntoskrnl.exe");
        assert!(image.exports.is_empty());
        check(&file, &linked(), &spec, "ntoskrnl.exe").unwrap();
    }

    /// The base relocations: one block per page, HIGHLOW entries at the fixups' offsets, an odd
    /// count padded; read back, the link's fixups. Without fixups the image has no .reloc and says
    /// its relocations are stripped.
    #[test]
    fn the_base_relocations_are_the_links_fixups() {
        let table = base_relocations(&[0x1004, 0x1100, 0x2008]);
        assert_eq!(
            table,
            [
                0x00, 0x10, 0, 0, 12, 0, 0, 0, 0x04, 0x30, 0x00, 0x31, //
                0x00, 0x20, 0, 0, 12, 0, 0, 0, 0x08, 0x30, 0x00, 0x00,
            ]
        );
        let file = emit(&linked(), &spec(), "ntoskrnl.exe").unwrap();
        assert_eq!(read(&file).unwrap().fixups, linked().fixups);
        let mut bare = linked();
        bare.fixups.clear();
        let image = read(&emit(&bare, &spec(), "ntoskrnl.exe").unwrap()).unwrap();
        assert_eq!(image.sections.len(), 5);
        assert_eq!(
            image.characteristics & FILE_RELOCS_STRIPPED,
            FILE_RELOCS_STRIPPED
        );
        assert_eq!(image.directories[DIRECTORY_BASERELOC], (0, 0));
    }

    /// The checksum: words summed with their carries folded, the field skipped, the length added;
    /// the emitted image carries its own, and any change to the file changes it.
    #[test]
    fn the_checksum_is_the_images() {
        assert_eq!(checksum(&[1, 0, 2, 0], 100), 3 + 4);
        assert_eq!(checksum(&[0xFF, 0xFF, 2, 0], 100), 2 + 4);
        assert_eq!(checksum(&[1, 0, 0xAA, 0xBB, 0xCC, 0xDD, 2], 2), 3 + 7);
        let file = emit(&linked(), &spec(), "ntoskrnl.exe").unwrap();
        let image = read(&file).unwrap();
        assert_ne!(image.checksum, 0);
        assert_eq!(image.checksum, checksum(&file, image.checksum_field));
        let mut changed = file.clone();
        changed[0x1100] ^= 1;
        assert!(check(&changed, &linked(), &spec(), "ntoskrnl.exe")
            .unwrap_err()
            .contains("checksum"));
    }

    /// The ELF link a test builds: the four sections where the image maps them, `__ImageBase`, a
    /// function and a variable, and `.rel.text`'s relocations (offset, type, symbol index):
    /// symbol 1 is `.text`'s section symbol, 2 `__ImageBase` (absolute), 3 a function, 4 a
    /// variable in .data, 5 an absolute constant outside the image.
    fn elf_link(relocations: Vec<(u32, u8, u32)>, text_address: u32) -> Vec<u8> {
        let mut text = vec![0u8; 0x20];
        // The words the relocations' sites hold: .data's variable's address, an absolute
        // constant, and the image base itself.
        text[4..8].copy_from_slice(&(BASE + 0x3000).to_le_bytes());
        text[8..12].copy_from_slice(&0x0000_B800u32.to_le_bytes());
        text[12..16].copy_from_slice(&BASE.to_le_bytes());
        Built {
            kind: elf::ET_EXEC,
            entry: BASE + 0x1000,
            sections: vec![
                (
                    ".text".into(),
                    SHT_PROGBITS,
                    SHF_ALLOC | SHF_EXECINSTR,
                    text_address,
                    text,
                    0,
                ),
                (
                    ".rdata".into(),
                    SHT_PROGBITS,
                    SHF_ALLOC,
                    BASE + 0x2000,
                    vec![1, 2, 3],
                    0,
                ),
                (
                    ".data".into(),
                    SHT_PROGBITS,
                    SHF_ALLOC | SHF_WRITE,
                    BASE + 0x3000,
                    vec![9; 8],
                    0,
                ),
                (
                    ".bss".into(),
                    SHT_NOBITS,
                    SHF_ALLOC | SHF_WRITE,
                    BASE + 0x4000,
                    Vec::new(),
                    0x1800,
                ),
                (".comment".into(), SHT_PROGBITS, 0, 0, b"ld\0".to_vec(), 0),
            ],
            symbols: vec![
                (String::new(), BASE + 0x1000, 0, 3, 1),
                ("__ImageBase".into(), BASE, 0, 0x10, elf::SHN_ABS),
                ("_start".into(), BASE + 0x1000, 0x20, 0x12, 1),
                ("COUNTER".into(), BASE + 0x3000, 4, 0x11, 3),
                ("VGA".into(), 0xB800, 0, 0x10, elf::SHN_ABS),
            ],
            relocations: vec![(1, relocations)],
        }
        .bytes()
    }

    /// From the ELF: the sections at their RVAs with their contents, the entry, the symbols of the
    /// image, and a fixup for each absolute relocation against the image's symbols, none for a
    /// PC-relative one or an absolute constant outside the image.
    #[test]
    fn the_link_is_read_from_the_elf() {
        let bytes = elf_link(
            vec![
                (BASE + 0x1004, elf::R_386_32, 4),
                (BASE + 0x1008, elf::R_386_32, 5),
                (BASE + 0x1010, elf::R_386_PC32, 3),
                (BASE + 0x1014, elf::R_386_PLT32, 3),
                (BASE + 0x1018, elf::R_386_32, 1),
                (BASE + 0x101C, elf::R_386_NONE, 0),
            ],
            BASE + 0x1000,
        );
        let linked = Linked::from_elf(&Elf::parse(&bytes).unwrap()).unwrap();
        assert_eq!(linked.image_base, BASE);
        assert_eq!(linked.entry, 0x1000);
        let layout: Vec<(&str, SectionKind, u32, u32)> = linked
            .sections
            .iter()
            .map(|s| (s.name.as_str(), s.kind, s.rva, s.size))
            .collect();
        assert_eq!(
            layout,
            [
                (".text", SectionKind::Code, 0x1000, 0x20),
                (".rdata", SectionKind::ReadOnly, 0x2000, 3),
                (".data", SectionKind::Data, 0x3000, 8),
                (".bss", SectionKind::Uninitialized, 0x4000, 0x1800),
            ]
        );
        assert_eq!(linked.sections[2].data, [9; 8]);
        assert_eq!(linked.fixups, [0x1004, 0x1018]);
        let names: Vec<&str> = linked.symbols.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["_start", "COUNTER"]);
        assert_eq!(linked.end(), 0x6000);
        let file = emit(&linked, &parse_spec("").unwrap(), "ntoskrnl.exe").unwrap();
        check(&file, &linked, &parse_spec("").unwrap(), "ntoskrnl.exe").unwrap();
    }

    /// What cannot be carried into a rebasable image is refused: an absolute symbol that is an
    /// address of the image, a PC-relative reference out of it, another relocation type, a
    /// section out of place.
    #[test]
    fn what_cannot_be_rebased_is_refused() {
        for (relocation, message) in [
            ((BASE + 0x100C, elf::R_386_32, 2), "absolute symbol"),
            ((BASE + 0x1010, elf::R_386_PC32, 5), "cannot be rebased"),
            ((BASE + 0x1010, 20, 3), "relocation type 20"),
        ] {
            let bytes = elf_link(vec![relocation], BASE + 0x1000);
            let error = Linked::from_elf(&Elf::parse(&bytes).unwrap()).unwrap_err();
            assert!(error.contains(message), "{relocation:?}: {error}");
        }
        let misplaced = elf_link(Vec::new(), BASE + 0x800);
        let error = Linked::from_elf(&Elf::parse(&misplaced).unwrap()).unwrap_err();
        assert!(error.contains(".text is linked at"), "{error}");
    }

    /// The kernel's own spec: it reads, holds to the kernel's terms, and its export directory is
    /// emitted against a link defining its natives' bodies.
    #[test]
    fn the_kernels_spec_emits() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../kernel/exports.toml");
        let spec = crate::load(&path).unwrap();
        crate::check_kernel(&spec).unwrap();
        assert!(spec
            .catalogued
            .iter()
            .any(|c| c.name == "KeServiceDescriptorTable" && c.data));
        let mut link = linked();
        for native in spec.natives() {
            link.symbols.push(LinkedSymbol {
                name: format!("{EXPORT_PREFIX}{}", native.body()),
                rva: 0x1300,
                size: 4,
                kind: elf::STT_FUNC,
            });
        }
        let file = emit(&link, &spec, "ntoskrnl.exe").unwrap();
        check(&file, &link, &spec, "ntoskrnl.exe").unwrap();
        assert_eq!(read(&file).unwrap().exports.len(), spec.natives().len());
    }

    /// The kernel's terms: natives only.
    #[test]
    fn the_kernel_implements_natives_only() {
        for (implementation, message) in [
            (
                "{ stub = \"not yet implemented\" }\nfails = \"void\"",
                "stub bodies",
            ),
            ("{ forward = \"HAL.KfRaiseIrql\" }", "forwards nothing"),
        ] {
            let text = format!(
                "[[group]]\nkey = \"k\"\ntitle = \"k\"\n\n[[export]]\nname = \"KeX\"\ngroup = \"k\"\nargs = []\nimpl = {implementation}\n"
            );
            let error = crate::check_kernel(&parse_spec(&text).unwrap()).unwrap_err();
            assert!(error.contains(message), "{error}");
        }
    }
}
