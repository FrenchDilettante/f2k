//! The files icons come from, read whole into memory: a PE image's resources (an .exe's, a
//! .dll's: its RT_GROUP_ICON directories and RT_ICON images, found through its sections as a file
//! on disk lays them out), and an .ico or .cur file (an ICONDIR of 16-byte entries, each image a
//! DIB at an offset of the file).
//!
//! A group's directory is handed out as a resource's is (GRPICONDIR and 14-byte entries, the last
//! word an image's id): an .ico file's is made of its entries, each image's id its entry's number
//! from 1, so rtl::icon's lookup reads either.

use rtl::icon::RT_GROUP_ICON;

use crate::imports::HeapBlock;

/// RT_ICON, the images' resource type.
const RT_ICON: u32 = rtl::icon::RT_ICON as u32;

/// A little-endian word of `data` at `at`; none past it.
fn word(data: &[u8], at: usize) -> Option<u16> {
    data.get(at..at + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
}

/// A little-endian dword of `data` at `at`; none past it.
fn dword(data: &[u8], at: usize) -> Option<u32> {
    data.get(at..at + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// A PE image's file: its sections and its resource directory, by file offset.
pub struct Pe<'a> {
    file: &'a [u8],
    /// The section table's offset and its count.
    sections: (usize, usize),
    /// The resource directory's offset.
    root: usize,
}

impl<'a> Pe<'a> {
    fn parse(file: &'a [u8]) -> Option<Pe<'a>> {
        if word(file, 0)? != 0x5A4D {
            return None;
        }
        let nt = dword(file, 0x3C)? as usize;
        if dword(file, nt)? != 0x0000_4550 {
            return None;
        }
        let count = usize::from(word(file, nt + 6)?);
        let optional = nt + 24;
        let optional_size = usize::from(word(file, nt + 20)?);
        if word(file, optional)? != 0x10B {
            return None;
        }
        // The resource directory: the optional header's third data directory.
        let rva = dword(file, optional + 96 + 2 * 8)?;
        let mut pe = Pe {
            file,
            sections: (optional + optional_size, count),
            root: 0,
        };
        pe.root = pe.offset(rva)?;
        Some(pe)
    }

    /// The file offset of the RVA `rva`: in the section that holds it.
    fn offset(&self, rva: u32) -> Option<usize> {
        let (table, count) = self.sections;
        (0..count).find_map(|index| {
            let at = table + 40 * index;
            let size = dword(self.file, at + 8)?.max(dword(self.file, at + 16)?);
            let address = dword(self.file, at + 12)?;
            let raw = dword(self.file, at + 20)?;
            (rva >= address && rva - address < size).then(|| (raw + rva - address) as usize)
        })
    }

    /// The entries of the resource table at `table` (named first, then numbered): each one's name
    /// word and target word.
    fn entries(&self, table: usize) -> impl Iterator<Item = (u32, u32)> + '_ {
        let count = word(self.file, table + 12).unwrap_or(0) as usize
            + word(self.file, table + 14).unwrap_or(0) as usize;
        (0..count).map_while(move |index| {
            let at = table + 16 + 8 * index;
            Some((dword(self.file, at)?, dword(self.file, at + 4)?))
        })
    }

    /// The subtable an entry's target names; none for a data entry.
    fn subtable(&self, target: u32) -> Option<usize> {
        (target & 0x8000_0000 != 0).then(|| self.root + (target & 0x7FFF_FFFF) as usize)
    }

    /// The table of the resource type `kind`.
    fn kind(&self, kind: u32) -> Option<usize> {
        let (_, target) = self.entries(self.root).find(|&(name, _)| name == kind)?;
        self.subtable(target)
    }

    /// The data of a name's table (`target`): its first language's.
    fn data(&self, target: u32) -> Option<&'a [u8]> {
        let languages = self.subtable(target)?;
        let (_, entry) = self.entries(languages).next()?;
        let entry = self.root + (entry & 0x7FFF_FFFF) as usize;
        let at = self.offset(dword(self.file, entry)?)?;
        self.file
            .get(at..at + dword(self.file, entry + 4)? as usize)
    }
}

/// A group's directory: a resource's own bytes, or one made of an .ico file's entries.
pub enum Directory<'a> {
    Resource(&'a [u8]),
    Made(HeapBlock),
}

impl Directory<'_> {
    pub fn bytes(&self) -> &[u8] {
        match self {
            Directory::Resource(bytes) => bytes,
            Directory::Made(block) => block.bytes(),
        }
    }
}

/// A file of icons.
pub enum Source<'a> {
    Pe(Pe<'a>),
    /// An .ico or .cur file: its bytes and its kind (1 icons, 2 cursors).
    Icons(&'a [u8], u16),
}

impl<'a> Source<'a> {
    /// The icons `file` holds; none for a file of none.
    pub fn parse(file: &'a [u8]) -> Option<Source<'a>> {
        if let Some(pe) = Pe::parse(file) {
            return Some(Source::Pe(pe));
        }
        let kind = word(file, 2)?;
        (word(file, 0)? == 0 && matches!(kind, 1 | 2) && word(file, 4)? > 0)
            .then_some(Source::Icons(file, kind))
    }

    /// How many groups the file holds: a PE image's RT_GROUP_ICON resources, an .ico file's one.
    pub fn groups(&self) -> usize {
        match self {
            Source::Pe(pe) => pe
                .kind(u32::from(RT_GROUP_ICON))
                .map_or(0, |table| pe.entries(table).count()),
            Source::Icons(..) => 1,
        }
    }

    /// The directory of the group `index` (in the file's order), or with a negative index the
    /// group whose resource id is its opposite.
    pub fn group(&self, index: i32) -> Option<Directory<'a>> {
        match self {
            Source::Pe(pe) => {
                let table = pe.kind(u32::from(RT_GROUP_ICON))?;
                let (_, target) = match index {
                    ..0 => pe
                        .entries(table)
                        .find(|&(name, _)| name == index.unsigned_abs())?,
                    _ => pe.entries(table).nth(index as usize)?,
                };
                pe.data(target).map(Directory::Resource)
            }
            Source::Icons(file, kind) => {
                if index != 0 {
                    return None;
                }
                let count = usize::from(word(file, 4)?);
                let mut made = HeapBlock::new(6 + 14 * count)?;
                let out = made.bytes_mut();
                out[..6].copy_from_slice(&file[..6]);
                for entry in 0..count {
                    let from = file.get(6 + 16 * entry..6 + 16 * entry + 12)?;
                    let to = &mut out[6 + 14 * entry..6 + 14 * (entry + 1)];
                    to[..12].copy_from_slice(from);
                    if *kind == 2 {
                        // A cursor file's entry: a byte width and height, as an icon's.
                        to[4..8].copy_from_slice(&[1, 0, 1, 0]);
                    }
                    to[12..].copy_from_slice(&(entry as u16 + 1).to_le_bytes());
                }
                Some(Directory::Made(made))
            }
        }
    }

    /// The image `id` names: a PE image's RT_ICON, an .ico file's entry `id` (from 1).
    pub fn image(&self, id: u16) -> Option<&'a [u8]> {
        match self {
            Source::Pe(pe) => {
                let table = pe.kind(RT_ICON)?;
                let (_, target) = pe.entries(table).find(|&(name, _)| name == u32::from(id))?;
                pe.data(target)
            }
            Source::Icons(file, _) => {
                let entry = 6 + 16 * usize::from(id.checked_sub(1)?);
                let bytes = dword(file, entry + 8)? as usize;
                let at = dword(file, entry + 12)? as usize;
                file.get(at..at + bytes)
            }
        }
    }

    /// A cursor file's hotspot of its entry `id` (from 1); none for another file.
    pub fn hotspot(&self, id: u16) -> Option<(i32, i32)> {
        let Source::Icons(file, 2) = self else {
            return None;
        };
        let entry = 6 + 16 * usize::from(id.checked_sub(1)?);
        Some((
            i32::from(word(file, entry + 4)?),
            i32::from(word(file, entry + 6)?),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An .ico file's entries make a group directory, its images found by entry; a .cur file's
    /// hotspot is its entry's.
    #[test]
    fn icon_files_make_groups() {
        let mut file = std::vec![0u8, 0, 2, 0, 1, 0];
        file.extend_from_slice(&[32, 32, 0, 0, 5, 0, 7, 0]);
        file.extend_from_slice(&4u32.to_le_bytes());
        file.extend_from_slice(&22u32.to_le_bytes());
        file.extend_from_slice(&[1, 2, 3, 4]);
        let source = Source::parse(&file).unwrap();
        assert_eq!(source.groups(), 1);
        let group = source.group(0).unwrap();
        assert_eq!(group.bytes().len(), 20);
        assert_eq!(&group.bytes()[18..], &[1, 0]);
        assert_eq!(source.image(1), Some(&[1u8, 2, 3, 4][..]));
        assert_eq!(source.hotspot(1), Some((5, 7)));
        assert!(source.group(1).is_none());
        assert!(Source::parse(&[0u8; 4]).is_none());
    }
}
