//! Dialog templates: DLGTEMPLATE(EX) and DLGITEMTEMPLATE(EX) read in their public layout.

use rtl::cstr::ascii_units;
use rtl::gdi::{DEFAULT_CHARSET, FW_NORMAL};

use super::*;

/// A name field of a template (sz_Or_Ord): none, an ordinal, or a string, NUL-terminated in the
/// template itself, at the address given (read in place, as long as it is).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    None,
    Ordinal(u16),
    Text(usize),
}

/// A template's bytes read in order: `read` answers the byte at an offset (none past a resource's
/// end), `base` is the template's address (its DWORD boundaries are the address's).
pub struct Reader<'a> {
    read: &'a dyn Fn(usize) -> Option<u8>,
    base: usize,
    at: usize,
}

impl<'a> Reader<'a> {
    pub fn new(read: &'a dyn Fn(usize) -> Option<u8>, base: usize) -> Self {
        Reader { read, base, at: 0 }
    }

    fn byte(&mut self) -> Option<u8> {
        let byte = (self.read)(self.at)?;
        self.at += 1;
        Some(byte)
    }

    fn word(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes([self.byte()?, self.byte()?]))
    }

    fn dword(&mut self) -> Option<u32> {
        Some(u32::from(self.word()?) | u32::from(self.word()?) << 16)
    }

    fn short(&mut self) -> Option<i32> {
        Some(i32::from(self.word()? as i16))
    }

    /// The next DWORD boundary.
    fn align(&mut self) {
        let address = self.base.wrapping_add(self.at);
        self.at += (4 - address % 4) % 4;
    }

    /// A NUL-terminated string, starting with the unit `first` (just read), passed over: its
    /// address in the template; none when the template ends before its terminator.
    fn string(&mut self, first: u16) -> Option<usize> {
        let at = self.base.wrapping_add(self.at - 2);
        let mut unit = first;
        while unit != 0 {
            unit = self.word()?;
        }
        Some(at)
    }

    /// A NUL-terminated string, starting with the unit `first` (just read), into `out`, cut to
    /// it, terminated: a face name for a LOGFONT.
    fn copy_string(&mut self, first: u16, out: &mut [u16]) -> Option<()> {
        let mut length = 0;
        let mut unit = first;
        while unit != 0 {
            if length + 1 < out.len() {
                out[length] = unit;
                length += 1;
            }
            unit = self.word()?;
        }
        if let Some(end) = out.get_mut(length) {
            *end = 0;
        }
        Some(())
    }

    /// A name field.
    fn field(&mut self) -> Option<Field> {
        match self.word()? {
            0 => Some(Field::None),
            0xFFFF => Some(Field::Ordinal(self.word()?)),
            first => Some(Field::Text(self.string(first)?)),
        }
    }
}

/// A template's font: its point size, weight, italic flag and character set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FontSpec {
    pub points: u16,
    pub weight: u16,
    pub italic: u8,
    pub charset: u8,
}

/// A template's header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub extended: bool,
    pub style: u32,
    pub ex_style: u32,
    pub count: u16,
    pub x: i32,
    pub y: i32,
    pub cx: i32,
    pub cy: i32,
    pub menu: Field,
    pub class: Field,
    pub title: Field,
    pub font: Option<FontSpec>,
}

/// A header's font's face name, copied (a LOGFONT's room: its other strings are read in place).
pub type Face = [u16; rtl::gdi::LF_FACESIZE];

/// A template's control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Item {
    pub style: u32,
    pub ex_style: u32,
    pub x: i32,
    pub y: i32,
    pub cx: i32,
    pub cy: i32,
    pub id: u32,
    pub class: Field,
    pub title: Field,
    /// The address of the creation data (its WORD size first), 0 for none.
    pub data: usize,
}

/// The header DLGTEMPLATEEX's first DWORD holds: dlgVer 1 and the signature 0xFFFF.
const EXTENDED_SIGNATURE: u32 = 0xFFFF_0001;

/// The template's header, its strings read in place, its face name into `face`; none for a
/// template cut short.
pub fn read_header(reader: &mut Reader, face: &mut Face) -> Option<Header> {
    let first = reader.dword()?;
    let extended = first == EXTENDED_SIGNATURE;
    let (ex_style, style) = if extended {
        let _help = reader.dword()?;
        let ex_style = reader.dword()?;
        (ex_style, reader.dword()?)
    } else {
        (reader.dword()?, first)
    };
    let count = reader.word()?;
    let (x, y, cx, cy) = (
        reader.short()?,
        reader.short()?,
        reader.short()?,
        reader.short()?,
    );
    let menu = reader.field()?;
    let class = reader.field()?;
    let title = reader.field()?;
    let font = if style & DS_SETFONT != 0 {
        let points = reader.word()?;
        let (weight, italic, charset) = if extended {
            (reader.word()?, reader.byte()?, reader.byte()?)
        } else {
            (FW_NORMAL as u16, 0, DEFAULT_CHARSET)
        };
        let first = reader.word()?;
        reader.copy_string(first, face)?;
        Some(FontSpec {
            points,
            weight,
            italic,
            charset,
        })
    } else {
        None
    };
    Some(Header {
        extended,
        style,
        ex_style,
        count,
        x,
        y,
        cx,
        cy,
        menu,
        class,
        title,
        font,
    })
}

/// The template's next control, on its DWORD boundary, its strings read in place; none for a
/// template cut short.
pub fn read_item(reader: &mut Reader, extended: bool) -> Option<Item> {
    reader.align();
    let (ex_style, style) = if extended {
        let _help = reader.dword()?;
        let ex_style = reader.dword()?;
        (ex_style, reader.dword()?)
    } else {
        let style = reader.dword()?;
        (reader.dword()?, style)
    };
    let (x, y, cx, cy) = (
        reader.short()?,
        reader.short()?,
        reader.short()?,
        reader.short()?,
    );
    let id = if extended {
        reader.dword()?
    } else {
        u32::from(reader.word()?)
    };
    let class = reader.field()?;
    let title = reader.field()?;
    let size = reader.word()?;
    let data = if size == 0 {
        0
    } else {
        reader.base.wrapping_add(reader.at - 2)
    };
    reader.at += usize::from(size);
    Some(Item {
        style,
        ex_style,
        x,
        y,
        cx,
        cy,
        id,
        class,
        title,
        data,
    })
}

/// The predefined control classes' names, by their ordinals 0x80 to 0x85, NUL-terminated.
pub(super) fn predefined_class(ordinal: u16) -> Option<&'static [u16]> {
    const BUTTON: [u16; 7] = ascii_units::<7>("Button");
    const EDIT: [u16; 5] = ascii_units::<5>("Edit");
    const STATIC: [u16; 7] = ascii_units::<7>("Static");
    const LISTBOX: [u16; 8] = ascii_units::<8>("ListBox");
    const SCROLLBAR: [u16; 10] = ascii_units::<10>("ScrollBar");
    const COMBOBOX: [u16; 9] = ascii_units::<9>("ComboBox");
    Some(match ordinal {
        0x80 => &BUTTON,
        0x81 => &EDIT,
        0x82 => &STATIC,
        0x83 => &LISTBOX,
        0x84 => &SCROLLBAR,
        0x85 => &COMBOBOX,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide;

    use super::*;
    use crate::dialog::testkit::*;

    /// A DIALOG template reads back as written, its strings in place whatever their length (a
    /// 1,000-unit caption, a 600-unit control title), its face name copied. A template ending
    /// inside a string is cut short.
    #[test]
    fn templates_read_their_layouts() {
        let caption: std::vec::Vec<u16> = (0..1000u32).map(|i| 0x41 + (i % 26) as u16).collect();
        let label: std::vec::Vec<u16> = (0..600u32).map(|i| 0x61 + (i % 26) as u16).collect();
        let mut words: std::vec::Vec<u16> = std::vec::Vec::new();
        // DIALOG: style with DS_SETFONT, no ex style, one control.
        dword(&mut words, 0x80C8_00C0);
        dword(&mut words, 0);
        words.extend([1, 20, 20, 200, 110, 0, 0]);
        let caption_at = words.len();
        words.extend(&caption);
        words.push(0);
        words.push(8);
        words.extend(wide("MS Shell Dlg"));
        words.push(0);
        while words.len() % 2 != 0 {
            words.push(0);
        }
        dword(&mut words, 0x5001_0001);
        dword(&mut words, 0);
        words.extend([140, 8, 50, 14, 1, 0xFFFF, 0x80]);
        let label_at = words.len();
        words.extend(&label);
        words.extend([0, 0]);
        let base = words.as_ptr() as usize;
        let read = |at: usize| Some(words.get(at / 2)?.to_le_bytes()[at % 2]);
        let mut reader = Reader::new(&read, base);
        let mut face: Face = [0; rtl::gdi::LF_FACESIZE];
        let header = read_header(&mut reader, &mut face).unwrap();
        assert!(!header.extended);
        assert_eq!((header.count, header.cx, header.cy), (1, 200, 110));
        assert_eq!(header.title, Field::Text(base + 2 * caption_at));
        // SAFETY: the template's own string, terminated in it.
        let title = unsafe { rtl::cstr::units_until_nul((base + 2 * caption_at) as *const u16) };
        assert_eq!(title, &caption[..]);
        assert_eq!(header.font.unwrap().points, 8);
        assert_eq!(&face[..13], &wide("MS Shell Dlg\0")[..]);
        let item = read_item(&mut reader, false).unwrap();
        assert_eq!((item.id, item.x, item.cx), (1, 140, 50));
        assert_eq!(item.class, Field::Ordinal(0x80));
        assert_eq!(item.title, Field::Text(base + 2 * label_at));
        assert_eq!(item.data, 0);

        let short = |at: usize| (at < 2 * (caption_at + 500)).then(|| read(at)).flatten();
        let mut reader = Reader::new(&short, base);
        assert_eq!(
            read_header(&mut reader, &mut face),
            None,
            "cut inside the caption"
        );
    }
}
