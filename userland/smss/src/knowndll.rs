//! The known DLLs, as Windows 2000's SmpInitializeKnownDlls maps them: `\KnownDlls`, a permanent
//! object directory holding `KnownDllPath` (a permanent symbolic link to the DLLs' directory,
//! `KnownDLLs\DllDirectory` expanded: `C:\WINNT\system32`) and one permanent image section per
//! known DLL, named by its file name, which ntdll's loader maps in place of a search for a DLL
//! named without a path (`userland/ntdll/src/loader/known.rs`).
//!
//! - **The list** is the `KnownDLLs` key's REG_SZ values, each a DLL's file name, in the key's
//!   order (their names are only labels); `DllDirectory` is the directory, a REG_EXPAND_SZ (or
//!   REG_SZ). A value of another type is passed over. A name `ExcludeFromKnownDlls` lists (compared
//!   without regard to case) is left out, as a name listed twice is listed once.
//! - **The imports join the list:** each known DLL's import directory is read from a view of its
//!   section, and every module it imports that is not listed yet joins the list's end (ntdll.dll
//!   aside: every process has it mapped already), so the closure ends up mapped whole, as sminfo's
//!   `knownall` prediction lists it (book question B6).
//! - **A DLL whose file is missing, or that does not map as an image, is passed over** with a line,
//!   as F2K's disk carries only some of Windows 2000's twenty (smss.md D15). A missing
//!   `DllDirectory` maps nothing; `\KnownDlls` and its link failing to be made fails smss.
//!
//! The list and the imports' reading are plain code, host-tested; the directory, the link and the
//! sections are made on the target alone.

use native::{Full, WideBuf};

use crate::config::{is, text, REG_EXPAND_SZ, REG_SZ};

/// The value naming the known DLLs' directory.
pub const DLL_DIRECTORY: &str = "DllDirectory";

/// The module every process maps already, which never joins the list.
const NTDLL: &str = "ntdll.dll";

/// The most units a known DLL's name takes, and the most names the list holds.
pub const NAME: usize = 64;
pub const MAX_KNOWN: usize = 64;

/// The most import descriptors one image's walk reads.
const MAX_DESCRIPTORS: u32 = 256;

/// A `KnownDLLs` value: the DLLs' directory (its data's text and type, to expand), or a DLL's file
/// name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Value<'v> {
    Directory(u32, &'v [u16]),
    Dll(&'v [u16]),
}

/// What the `KnownDLLs` value `name` of `kind` and `data` is: none for a type that is neither, or
/// an empty name.
pub fn value<'v>(kind: u32, name: &[u16], data: &'v [u16]) -> Option<Value<'v>> {
    let data = text(data);
    if is(name, DLL_DIRECTORY) {
        return matches!(kind, REG_SZ | REG_EXPAND_SZ).then_some(Value::Directory(kind, data));
    }
    (kind == REG_SZ && !data.is_empty()).then_some(Value::Dll(data))
}

/// Whether two names are the same, ASCII letters compared without regard to case.
fn same(a: &[u16], b: &[u16]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(&x, &y)| {
            let fold = |unit: u16| match u8::try_from(unit) {
                Ok(byte) => u16::from(byte.to_ascii_lowercase()),
                Err(_) => unit,
            };
            fold(x) == fold(y)
        })
}

/// What [`KnownList::add`] did with a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Added {
    New,
    Listed,
    Excluded,
    Full,
}

/// The known DLLs' names, in order: the key's, then the imports that joined.
pub struct KnownList {
    names: [WideBuf<NAME>; MAX_KNOWN],
    count: usize,
}

impl Default for KnownList {
    fn default() -> Self {
        Self::new()
    }
}

impl KnownList {
    /// An empty list.
    pub const fn new() -> Self {
        Self {
            names: [WideBuf::new(); MAX_KNOWN],
            count: 0,
        }
    }

    /// The names, in order.
    pub fn names(&self) -> impl Iterator<Item = &[u16]> {
        self.names[..self.count].iter().map(WideBuf::units)
    }

    /// The name at `index`, a copy (the list may grow meanwhile).
    pub fn get(&self, index: usize) -> Option<WideBuf<NAME>> {
        self.names[..self.count].get(index).copied()
    }

    /// `name` at the list's end, unless `excluded` (ExcludeFromKnownDlls' strings) names it or the
    /// list has it already; [`Added::Full`] past the list's room or a name's.
    pub fn add(&mut self, name: &[u16], excluded: &[u16]) -> Added {
        if crate::config::strings(excluded).any(|other| same(other, name)) {
            return Added::Excluded;
        }
        if self.names().any(|other| same(other, name)) {
            return Added::Listed;
        }
        let Some(slot) = self.names.get_mut(self.count) else {
            return Added::Full;
        };
        let Ok(string) = WideBuf::from_units(name) else {
            return Added::Full;
        };
        *slot = string;
        self.count += 1;
        Added::New
    }
}

/// Map each name of `list` in turn through `map` (which hands each module the DLL imports to its
/// second argument), the imports joining the list's end (see the module notes): the list closed
/// over its imports.
pub fn walk(
    list: &mut KnownList,
    excluded: &[u16],
    mut map: impl FnMut(&[u16], &mut dyn FnMut(&[u16])),
) {
    let mut index = 0;
    while let Some(name) = list.get(index) {
        index += 1;
        map(name.units(), &mut |import| {
            if !is(import, NTDLL) {
                list.add(import, excluded);
            }
        });
    }
}

/// An image's bytes as a view of it holds them, by address: zero outside it.
pub trait ImageBytes {
    /// The byte at `at`.
    fn byte(&self, at: u32) -> u8;

    /// The little-endian word at `at`.
    fn half(&self, at: u32) -> u16 {
        u16::from_le_bytes([self.byte(at), self.byte(at.wrapping_add(1))])
    }

    /// The little-endian dword at `at`.
    fn word(&self, at: u32) -> u32 {
        u32::from(self.half(at)) | u32::from(self.half(at.wrapping_add(2))) << 16
    }
}

/// The names of the modules the image mapped at `base` imports, each handed to `each` (its ASCII as
/// units), in its import directory's order, up to the descriptor with no name or no import address
/// table (the walk Windows 2000's loader makes). A name longer than [`NAME`] is passed over; an
/// image that is no PE32 image imports nothing.
pub fn imports(image: &impl ImageBytes, base: u32, mut each: impl FnMut(&[u16])) {
    if image.half(base) != 0x5A4D {
        return;
    }
    let nt = base.wrapping_add(image.word(base + 0x3C));
    // The optional header's magic, its directories' count, and the import directory's address.
    let optional = nt.wrapping_add(24);
    if image.word(nt) != 0x4550
        || image.half(optional) != 0x010B
        || image.word(optional.wrapping_add(92)) < 2
    {
        return;
    }
    let directory = image.word(optional.wrapping_add(104));
    if directory == 0 {
        return;
    }
    for index in 0..MAX_DESCRIPTORS {
        let descriptor = base.wrapping_add(directory).wrapping_add(20 * index);
        let (name, iat) = (
            image.word(descriptor.wrapping_add(12)),
            image.word(descriptor.wrapping_add(16)),
        );
        if name == 0 || iat == 0 {
            return;
        }
        let at = base.wrapping_add(name);
        let mut units = [0u16; NAME + 1];
        let length = (0..=NAME as u32)
            .find(|&offset| {
                units[offset as usize] = u16::from(image.byte(at.wrapping_add(offset)));
                units[offset as usize] == 0
            })
            .map(|length| length as usize);
        if let Some(length @ 1..) = length {
            each(&units[..length]);
        }
    }
}

/// The NT name of the known DLL `name` in the directory `path` (a DOS path): `\??\<path>\<name>`.
pub fn file_name(path: &[u16], name: &[u16]) -> Result<WideBuf<{ 2 * NAME + 260 }>, Full> {
    let mut file = WideBuf::of("\\??\\")?;
    file.push_units(path)?;
    if path.last() != Some(&u16::from(b'\\')) {
        file.push_str("\\")?;
    }
    file.push_units(name)?;
    Ok(file)
}

#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub use calls::*;

/// The list read and the known DLLs mapped, on the target.
#[cfg(all(target_arch = "x86", target_os = "windows"))]
mod calls {
    use native::file::open_file;
    use native::object::{create_directory, create_link, OBJ_OPENIF, OBJ_PERMANENT};
    use native::registry::Key;
    use native::section::{create_image_section, View};
    use native::{debug, units_of, Handle, Startup, Status, Wide, WideBuf, OBJ_CASE_INSENSITIVE};

    use super::{file_name, value, walk, Added, ImageBytes, KnownList, Value};
    use crate::config::{wide, ANSWER, STATUS_OBJECT_NAME_NOT_FOUND};
    use crate::environ;

    /// How smss makes `\KnownDlls`, its link and its sections: permanent, case-insensitive.
    const ATTRIBUTES: u32 = OBJ_CASE_INSENSITIVE | OBJ_PERMANENT;

    /// The rights a known DLL's file is opened with: reading and executing (FILE_READ_DATA,
    /// FILE_EXECUTE), as an image section needs.
    const FILE_READ_EXECUTE: u32 = 0x0001 | 0x0020;

    /// The most units the DLLs' directory takes, expanded.
    pub const DIRECTORY: usize = 260;

    impl ImageBytes for View {
        fn byte(&self, at: u32) -> u8 {
            View::byte(self, at)
        }
    }

    /// The `KnownDLLs` key's list into `list` (less `excluded`'s names) and its directory, expanded
    /// through smss's environment: none without a `DllDirectory` (said so).
    pub fn read_known_dlls(
        key: &Key,
        excluded: &[u16],
        startup: &Startup,
        list: &mut KnownList,
    ) -> Result<Option<WideBuf<DIRECTORY>>, Status> {
        let mut directory = None;
        let mut index = 0;
        loop {
            let mut answer = [0u8; ANSWER];
            let Some(named) = key.enumerate(index, &mut answer)? else {
                break;
            };
            index += 1;
            let (mut name, mut data) = ([0u16; 64], [0u16; 512]);
            let (Ok(name), Ok(data)) = (
                units_of(named.name, &mut name),
                units_of(named.value.data, &mut data),
            ) else {
                debug!(
                    "smss: KnownDLLs value {}: too long, passed over\n",
                    index - 1
                );
                continue;
            };
            match value(named.value.kind, name, data) {
                Some(Value::Dll(dll)) => {
                    if list.add(dll, excluded) == Added::Full {
                        debug!("smss: KnownDLL {}: no room, passed over\n", Wide(dll));
                    }
                }
                Some(Value::Directory(kind, _)) => {
                    let mut out = [0u16; DIRECTORY];
                    let expanded = environ::value(startup, kind, data, &mut out);
                    directory = expanded.and_then(|path| WideBuf::from_units(path.ok()?).ok());
                }
                None => debug!(
                    "smss: KnownDLLs value {}: type {}, passed over\n",
                    Wide(name),
                    named.value.kind
                ),
            }
        }
        if directory.is_none() {
            debug!("smss: KnownDLLs: no DllDirectory, no known DLLs\n");
        }
        Ok(directory)
    }

    /// `\KnownDlls`, its `KnownDllPath` link to `path`, and the sections of `list`'s DLLs and
    /// their imports (see the module notes); nothing without a directory.
    pub fn initialize_known_dlls(
        path: Option<&[u16]>,
        list: &mut KnownList,
        excluded: &[u16],
    ) -> Result<(), Status> {
        let Some(path) = path else {
            return Ok(());
        };
        let made = create_directory(
            None,
            wide::<10>("\\KnownDlls").units(),
            ATTRIBUTES | OBJ_OPENIF,
        )
        .and_then(|directory| {
            let link = wide::<12>("KnownDllPath");
            create_link(Some(&directory.handle), link.units(), path, ATTRIBUTES)?;
            Ok(directory.handle)
        });
        let directory = match made {
            Ok(directory) => directory,
            Err(status) => {
                debug!("smss: \\KnownDlls not made ({:#010x})\n", status);
                return Err(status);
            }
        };
        debug!("smss: KnownDllPath => {}\n", Wide(path));
        walk(list, excluded, |name, imports| {
            map_known_dll(&directory, path, name, imports)
        });
        Ok(())
    }

    /// The section of the known DLL `name` in `\KnownDlls` (`directory`), of its file in `path`,
    /// and the modules it imports handed to `imports`; a file missing or not mapped passed over.
    fn map_known_dll(
        directory: &Handle,
        path: &[u16],
        name: &[u16],
        imports: &mut dyn FnMut(&[u16]),
    ) {
        let made = file_name(path, name)
            .map_err(|_| native::STATUS_NAME_TOO_LONG)
            .and_then(|file| open_file(file.units(), FILE_READ_EXECUTE))
            .and_then(|file| create_image_section(directory, name, ATTRIBUTES, &file));
        let section = match made {
            Ok(section) => section,
            Err(STATUS_OBJECT_NAME_NOT_FOUND) => {
                debug!("smss: KnownDLL {}: not found, passed over\n", Wide(name));
                return;
            }
            Err(status) => {
                debug!(
                    "smss: KnownDLL {}: not mapped ({:#010x}), passed over\n",
                    Wide(name),
                    status
                );
                return;
            }
        };
        debug!("smss: KnownDLL {}: section created\n", Wide(name));
        match View::map(&section) {
            Ok(view) => super::imports(&view, view.base(), imports),
            Err(status) => debug!(
                "smss: KnownDLL {}: imports not read ({:#010x})\n",
                Wide(name),
                status
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::REG_DWORD;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn shown(list: &KnownList) -> Vec<String> {
        list.names().map(String::from_utf16_lossy).collect()
    }

    /// A REG_SZ is a DLL's file name, `DllDirectory` (any case) the directory; other types are
    /// none.
    #[test]
    fn the_key_s_values() {
        let data = units("kernel32.dll\0");
        assert_eq!(
            value(REG_SZ, &units("kernel32"), &data),
            Some(Value::Dll(&units("kernel32.dll")[..]))
        );
        let path = units("%SystemRoot%\\system32\0");
        assert_eq!(
            value(REG_EXPAND_SZ, &units("dlldirectory"), &path),
            Some(Value::Directory(
                REG_EXPAND_SZ,
                &units("%SystemRoot%\\system32")[..]
            ))
        );
        assert_eq!(value(REG_DWORD, &units("DllDirectory"), &[1, 0]), None);
        assert_eq!(value(REG_EXPAND_SZ, &units("user32"), &data), None);
        assert_eq!(value(REG_SZ, &units("empty"), &units("\0")), None);
    }

    /// Names are listed once, in order, without regard to case; excluded ones never.
    #[test]
    fn the_list_takes_each_name_once() {
        let excluded = units("Version.DLL\0\0");
        let mut list = KnownList::new();
        assert_eq!(list.add(&units("kernel32.dll"), &excluded), Added::New);
        assert_eq!(list.add(&units("KERNEL32.DLL"), &excluded), Added::Listed);
        assert_eq!(list.add(&units("version.dll"), &excluded), Added::Excluded);
        assert_eq!(list.add(&units("user32.dll"), &[]), Added::New);
        assert_eq!(shown(&list), ["kernel32.dll", "user32.dll"]);
        let mut full = KnownList::new();
        for index in 0..MAX_KNOWN {
            assert_eq!(full.add(&units(&format!("d{index}.dll")), &[]), Added::New);
        }
        assert_eq!(full.add(&units("one.dll"), &[]), Added::Full);
        assert_eq!(
            KnownList::new().add(&[b'x' as u16; NAME + 1], &[]),
            Added::Full
        );
    }

    /// The walk maps each name once, the imports joining the end (ntdll aside, excluded names
    /// aside), recursively; a module that does not map imports nothing.
    #[test]
    fn the_imports_join_the_list() {
        let imports = |name: &str| -> &[&str] {
            match name {
                "shell32.dll" => &["ntdll.dll", "KERNEL32.dll", "shlwapi.dll", "comctl32.dll"],
                "shlwapi.dll" => &["msvcrt.dll", "kernel32.dll", "gdi32.dll"],
                "comctl32.dll" => &["NTDLL.DLL", "ws2_32.dll"],
                "user32.dll" => &["gdi32.dll"],
                _ => &[],
            }
        };
        let excluded = units("ws2_32.dll\0\0");
        let mut list = KnownList::new();
        for name in ["kernel32.dll", "shell32.dll", "user32.dll"] {
            list.add(&units(name), &excluded);
        }
        let mut mapped = Vec::new();
        walk(&mut list, &excluded, |name, each| {
            let name = String::from_utf16_lossy(name);
            for import in imports(&name) {
                each(&units(import));
            }
            mapped.push(name);
        });
        let expected = [
            "kernel32.dll",
            "shell32.dll",
            "user32.dll",
            "shlwapi.dll",
            "comctl32.dll",
            "gdi32.dll",
            "msvcrt.dll",
        ];
        assert_eq!(shown(&list), expected);
        assert_eq!(mapped, expected);
    }

    /// An image's bytes at a base, zero outside them.
    struct Bytes(u32, Vec<u8>);

    impl ImageBytes for Bytes {
        fn byte(&self, at: u32) -> u8 {
            at.checked_sub(self.0)
                .and_then(|offset| self.1.get(offset as usize).copied())
                .unwrap_or(0)
        }
    }

    /// A PE32 image's headers and import directory: `names` imported, at `base`.
    fn image(base: u32, names: &[&str]) -> Bytes {
        let mut bytes = vec![0u8; 0x1000];
        let put = |bytes: &mut Vec<u8>, at: usize, value: &[u8]| {
            bytes[at..at + value.len()].copy_from_slice(value)
        };
        put(&mut bytes, 0, b"MZ");
        put(&mut bytes, 0x3C, &0x80u32.to_le_bytes());
        put(&mut bytes, 0x80, b"PE\0\0");
        put(&mut bytes, 0x80 + 24, &0x010Bu16.to_le_bytes());
        put(&mut bytes, 0x80 + 24 + 92, &16u32.to_le_bytes());
        put(&mut bytes, 0x80 + 24 + 104, &0x400u32.to_le_bytes());
        for (index, name) in names.iter().enumerate() {
            let descriptor = 0x400 + 20 * index;
            let text = 0x800 + 0x40 * index;
            put(&mut bytes, descriptor + 12, &(text as u32).to_le_bytes());
            put(&mut bytes, descriptor + 16, &0x900u32.to_le_bytes());
            put(&mut bytes, text, name.as_bytes());
        }
        Bytes(base, bytes)
    }

    fn imported(image: &Bytes) -> Vec<String> {
        let mut names = Vec::new();
        imports(image, image.0, |name| {
            names.push(String::from_utf16_lossy(name))
        });
        names
    }

    /// The import directory's names, in order, to the empty descriptor; no image, no imports.
    #[test]
    fn an_image_s_imports() {
        let user32 = image(0x77E1_0000, &["kernel32.dll", "ntdll.dll", "gdi32.dll"]);
        assert_eq!(
            imported(&user32),
            ["kernel32.dll", "ntdll.dll", "gdi32.dll"]
        );
        assert!(imported(&image(0x1000_0000, &[])).is_empty());
        let mut broken = image(0x1000_0000, &["a.dll"]);
        broken.1[0x80] = b'X';
        assert!(imported(&broken).is_empty(), "no PE signature");
        assert!(imported(&Bytes(0, vec![])).is_empty());
    }

    /// A known DLL's file is the directory's, under `\??\`.
    #[test]
    fn a_known_dll_s_file() {
        let name = |path: &str| {
            String::from_utf16_lossy(
                file_name(&units(path), &units("user32.dll"))
                    .unwrap()
                    .units(),
            )
        };
        assert_eq!(
            name("C:\\WINNT\\system32"),
            "\\??\\C:\\WINNT\\system32\\user32.dll"
        );
        assert_eq!(name("C:\\"), "\\??\\C:\\user32.dll");
    }
}
