//! The locale and the character functions: setlocale, the `is*` and `isw*` classes, the `tow*`
//! mappings, toupper and tolower (and the _toupper, _tolower, __isascii and __toascii exports), and
//! the conversions between a narrow character and a wide one the formatter and the scanner use.
//!
//! As wide's capture shows them:
//!
//! - A program starts in the "C" locale. setlocale(LC_ALL, "") selects the user's locale, named
//!   `<language>_<country>.<code page>` from its English names (`English_United States.1252`); a
//!   category set alone makes LC_ALL's name the composite
//!   `LC_COLLATE=…;LC_CTYPE=…;LC_MONETARY=…;LC_NUMERIC=…;LC_TIME=…`; a name that names no locale
//!   answers NULL and changes nothing.
//! - A character below U+0100 is classified by the LC_CTYPE locale's table: the "C" locale's knows
//!   ASCII alone (a letter is `_UPPER` or `_LOWER`, without the `_ALPHA` bit), another locale's is
//!   its code page's CT_CTYPE1 flags (GetStringTypeA, whose bits are ctype.h's). One from U+0100 up
//!   is GetStringTypeW's, in any locale.
//! - The "C" locale maps the case of ASCII letters alone; another locale maps every character's
//!   through LCMapStringW.
//! - The "C" locale converts a byte to the wide character of the same value (and back, below
//!   U+0100); another locale converts through its ANSI code page.
//!
//! The character functions read LC_CTYPE's tables without a lock, as Windows 2000's do through
//! `_pctype` (an exported pointer to the classification table, which setlocale points at another):
//! the tables are published whole through one pointer (`CTYPE`), and never changed or freed once
//! published. setlocale makes a locale's tables once and keeps them, under the locale's lock, which
//! also guards the categories' names and its answer.

use crate::kernel32;

mod locale;

use locale::tables;
pub use locale::{code_page, is_c_category, is_c_locale, setlocale};

/// setlocale's categories (locale.h).
pub const LC_ALL: i32 = 0;
pub const LC_CTYPE: i32 = 2;
pub const LC_TIME: i32 = 5;
pub(crate) const LC_MAX: usize = 5;
/// The categories' names, as LC_ALL's composite name spells them.
pub(crate) const CATEGORY_NAMES: [&[u8]; LC_MAX + 1] = [
    b"LC_ALL",
    b"LC_COLLATE",
    b"LC_CTYPE",
    b"LC_MONETARY",
    b"LC_NUMERIC",
    b"LC_TIME",
];

/// ctype.h's classes.
pub const UPPER: u16 = 0x0001;
pub const LOWER: u16 = 0x0002;
pub const DIGIT: u16 = 0x0004;
pub const SPACE: u16 = 0x0008;
pub const PUNCT: u16 = 0x0010;
pub const CONTROL: u16 = 0x0020;
pub const BLANK: u16 = 0x0040;
pub const HEX: u16 = 0x0080;
pub const ALPHA: u16 = 0x0100 | UPPER | LOWER;
/// ctype.h's `_ALPHA` as the header spells it: the 0x0100 bit alone (the `ALPHA` above is the
/// composite the is* functions mask with).
const ALPHA_BIT: u16 = 0x0100;

/// WEOF: the wide end of file.
pub const WEOF: u16 = 0xFFFF;

/// The NLS calls' constants.
pub(crate) const CT_CTYPE1: u32 = 1;
pub(crate) const LCMAP_LOWERCASE: u32 = 0x0100;
pub(crate) const LCMAP_UPPERCASE: u32 = 0x0200;
pub(crate) const LOCALE_SABBREVLANGNAME: u32 = 0x03;
pub(crate) const LOCALE_SABBREVCTRYNAME: u32 = 0x07;
pub(crate) const LOCALE_IDEFAULTCODEPAGE: u32 = 0x0B;
pub(crate) const LOCALE_SENGLANGUAGE: u32 = 0x1001;
pub(crate) const LOCALE_SENGCOUNTRY: u32 = 0x1002;
pub(crate) const LOCALE_IDEFAULTANSICODEPAGE: u32 = 0x1004;

/// The classes of a narrow character in the LC_CTYPE locale.
pub fn byte_class(byte: u8) -> u16 {
    tables().class[byte as usize]
}

/// iswctype: whether `c` is in any of the `mask` classes (the classes found, masked).
pub fn wide_class(c: u16, mask: u16) -> u16 {
    if c == WEOF {
        return 0;
    }
    if c < 0x100 {
        return byte_class(c as u8) & mask;
    }
    let mut types = [0u16];
    kernel32::string_type_w(CT_CTYPE1, &[c], &mut types);
    types[0] & mask
}

/// A wide character's case mapped, in the LC_CTYPE locale.
fn map_wide(c: u16, upper: bool) -> u16 {
    if c == WEOF {
        return c;
    }
    let state = tables();
    if state.lcid == 0 {
        return match c {
            0x41..=0x5A if !upper => c + 0x20,
            0x61..=0x7A if upper => c - 0x20,
            _ => c,
        };
    }
    let flags = if upper {
        LCMAP_UPPERCASE
    } else {
        LCMAP_LOWERCASE
    };
    let mut mapped = [0u16];
    match kernel32::lcmap_w(state.lcid, flags, &[c], &mut mapped) {
        0 => c,
        _ => mapped[0],
    }
}

pub fn wide_lower(c: u16) -> u16 {
    map_wide(c, false)
}

pub fn wide_upper(c: u16) -> u16 {
    map_wide(c, true)
}

/// A narrow character lowered, in the LC_CTYPE locale.
pub fn byte_lower(byte: u8) -> u8 {
    tables().lower[byte as usize]
}

/// A narrow character raised, in the LC_CTYPE locale.
pub fn byte_upper(byte: u8) -> u8 {
    tables().upper[byte as usize]
}

/// A narrow character as a wide one (mbtowc), in the LC_CTYPE locale.
pub fn byte_to_wide(byte: u8) -> u16 {
    let state = tables();
    if state.lcid == 0 {
        return byte as u16;
    }
    let mut wide = [0u16];
    match kernel32::multi_byte_to_wide(state.page, 0, &[byte], &mut wide) {
        0 => byte as u16,
        _ => wide[0],
    }
}

/// A wide character as a narrow one (wctomb), in the LC_CTYPE locale; none when the locale's code
/// page has no character for it.
pub fn wide_to_byte(c: u16) -> Option<u8> {
    let state = tables();
    if state.lcid == 0 {
        return (c < 0x100).then_some(c as u8);
    }
    let mut byte = [0u8];
    let (written, defaulted) = kernel32::wide_to_multi_byte(state.page, 0, &[c], &mut byte);
    (written == 1 && !defaulted).then_some(byte[0])
}

/// iswctype: the classes of `mask` (ctype.h's `_UPPER` to `_ALPHA`, or several) that `c` is in:
/// nonzero when it is in any; WEOF is in none. The isw* functions are each iswctype of one mask.
#[unsafe(export_name = "f2k_export_iswctype")]
pub extern "C" fn iswctype(c: u32, mask: u32) -> i32 {
    wide_class(c as u16, mask as u16) as i32
}

/// is_wctype: the classes of `mask` (ctype.h's `_UPPER` to `_CNTRL`, or several) that `c` is in:
/// nonzero when it is in any; WEOF is in none. The header's `_ALPHA` is the 0x0100 bit alone,
/// which the "C" locale's narrow table does not carry on its letters, so that bit also tests
/// `_UPPER|_LOWER`.
#[unsafe(export_name = "f2k_export_is_wctype")]
pub extern "C" fn is_wctype(c: u32, mask: u32) -> i32 {
    let mask = mask as u16;
    let mask = if mask & ALPHA_BIT != 0 {
        mask | UPPER | LOWER
    } else {
        mask
    };
    wide_class(c as u16, mask) as i32
}

/// iswalpha: a letter (`_ALPHA`'s classes).
#[unsafe(export_name = "f2k_export_iswalpha")]
pub extern "C" fn iswalpha(c: u32) -> i32 {
    wide_class(c as u16, ALPHA) as i32
}

/// iswdigit: a decimal digit.
#[unsafe(export_name = "f2k_export_iswdigit")]
pub extern "C" fn iswdigit(c: u32) -> i32 {
    wide_class(c as u16, DIGIT) as i32
}

/// iswspace: a space character.
#[unsafe(export_name = "f2k_export_iswspace")]
pub extern "C" fn iswspace(c: u32) -> i32 {
    wide_class(c as u16, SPACE) as i32
}

/// iswxdigit: a hexadecimal digit.
#[unsafe(export_name = "f2k_export_iswxdigit")]
pub extern "C" fn iswxdigit(c: u32) -> i32 {
    wide_class(c as u16, HEX) as i32
}

/// towlower: `c`'s small letter, in the LC_CTYPE locale.
#[unsafe(export_name = "f2k_export_towlower")]
pub extern "C" fn towlower(c: u32) -> u32 {
    wide_lower(c as u16) as u32
}

/// towupper: `c`'s capital letter, in the LC_CTYPE locale.
#[unsafe(export_name = "f2k_export_towupper")]
pub extern "C" fn towupper(c: u32) -> u32 {
    wide_upper(c as u16) as u32
}

/// toupper: `c`'s capital letter, in the LC_CTYPE locale (the "C" locale's ASCII letters alone);
/// a value that is not an unsigned char's (EOF among them) unchanged.
#[unsafe(export_name = "f2k_export_toupper")]
pub extern "C" fn toupper(c: i32) -> i32 {
    match u8::try_from(c) {
        Ok(byte) => byte_upper(byte) as i32,
        Err(_) => c,
    }
}

/// tolower: `c`'s small letter, in the LC_CTYPE locale (the "C" locale's ASCII letters alone); a
/// value that is not an unsigned char's (EOF among them) unchanged.
#[unsafe(export_name = "f2k_export_tolower")]
pub extern "C" fn tolower(c: i32) -> i32 {
    match u8::try_from(c) {
        Ok(byte) => byte_lower(byte) as i32,
        Err(_) => c,
    }
}

/// _tolower: `c` shifted up by 0x20, as the export answers it: it carries no letter or range
/// check, so every value moves (EOF among them).
#[unsafe(export_name = "f2k_export__tolower")]
pub extern "C" fn _tolower(c: i32) -> i32 {
    c.wrapping_add(0x20)
}

/// _toupper: `c` shifted down by 0x20, as the export answers it: it carries no letter or range
/// check, so every value moves (EOF among them).
#[unsafe(export_name = "f2k_export__toupper")]
pub extern "C" fn _toupper(c: i32) -> i32 {
    c.wrapping_sub(0x20)
}

/// __isascii: whether `c` is an ASCII character, one below 0x80.
#[unsafe(export_name = "f2k_export___isascii")]
pub extern "C" fn isascii(c: i32) -> i32 {
    i32::from((c as u32) < 0x80)
}

/// __toascii: `c` forced into ASCII, its low 7 bits.
#[unsafe(export_name = "f2k_export___toascii")]
pub extern "C" fn toascii(c: i32) -> i32 {
    c & 0x7F
}

/// A narrow character's classes, masked: the classes of `mask` that `c` is in, as the is* functions
/// answer (the class bits found, 0 when `c` is in none); 0 when `c` is not a byte's (EOF among
/// them). The is* functions are each this of one mask.
fn byte_masked(c: i32, mask: u16) -> i32 {
    match u8::try_from(c) {
        Ok(byte) => (byte_class(byte) & mask) as i32,
        Err(_) => 0,
    }
}

/// isalnum: a letter or a digit.
#[unsafe(export_name = "f2k_export_isalnum")]
pub extern "C" fn isalnum(c: i32) -> i32 {
    byte_masked(c, ALPHA | DIGIT)
}

/// isalpha: a letter (`_ALPHA`'s classes).
#[unsafe(export_name = "f2k_export_isalpha")]
pub extern "C" fn isalpha(c: i32) -> i32 {
    byte_masked(c, ALPHA)
}

/// iscntrl: a control character.
#[unsafe(export_name = "f2k_export_iscntrl")]
pub extern "C" fn iscntrl(c: i32) -> i32 {
    byte_masked(c, CONTROL)
}

/// isdigit: a decimal digit.
#[unsafe(export_name = "f2k_export_isdigit")]
pub extern "C" fn isdigit(c: i32) -> i32 {
    byte_masked(c, DIGIT)
}

/// isgraph: a printable character but a space.
#[unsafe(export_name = "f2k_export_isgraph")]
pub extern "C" fn isgraph(c: i32) -> i32 {
    byte_masked(c, ALPHA | DIGIT | PUNCT)
}

/// islower: a small letter.
#[unsafe(export_name = "f2k_export_islower")]
pub extern "C" fn islower(c: i32) -> i32 {
    byte_masked(c, LOWER)
}

/// isprint: a printable character (a space included).
#[unsafe(export_name = "f2k_export_isprint")]
pub extern "C" fn isprint(c: i32) -> i32 {
    byte_masked(c, ALPHA | DIGIT | PUNCT | BLANK)
}

/// ispunct: a printable character that is neither a letter, a digit nor a space.
#[unsafe(export_name = "f2k_export_ispunct")]
pub extern "C" fn ispunct(c: i32) -> i32 {
    byte_masked(c, PUNCT)
}

/// isspace: a space character.
#[unsafe(export_name = "f2k_export_isspace")]
pub extern "C" fn isspace(c: i32) -> i32 {
    byte_masked(c, SPACE)
}

/// isupper: a capital letter.
#[unsafe(export_name = "f2k_export_isupper")]
pub extern "C" fn isupper(c: i32) -> i32 {
    byte_masked(c, UPPER)
}

/// isxdigit: a hexadecimal digit.
#[unsafe(export_name = "f2k_export_isxdigit")]
pub extern "C" fn isxdigit(c: i32) -> i32 {
    byte_masked(c, HEX)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The host tests share the process's locale: those that change it hold this.
    pub static LOCALE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    pub(crate) fn set(category: i32, name: &[u8]) -> Option<String> {
        let mut text = name.to_vec();
        text.push(0);
        // SAFETY: a NUL-terminated name.
        let answer = unsafe { setlocale(category, text.as_ptr()) };
        name_of(answer)
    }

    pub(crate) fn ask(category: i32) -> Option<String> {
        // SAFETY: a query.
        name_of(unsafe { setlocale(category, core::ptr::null()) })
    }

    pub(crate) fn name_of(answer: *const u8) -> Option<String> {
        // SAFETY: setlocale's NUL-terminated answer.
        (!answer.is_null()).then(|| unsafe {
            core::ffi::CStr::from_ptr(answer.cast())
                .to_string_lossy()
                .into_owned()
        })
    }
    #[test]
    fn classes_as_captured() {
        let _locale = LOCALE.lock().unwrap();
        // (code point, alpha, digit, space, xdigit, lower, upper) in "C", then in "".
        let c_locale: &[(u32, i32, i32, i32, i32, u32, u32)] = &[
            (0x0009, 0, 0, 8, 0, 0x0009, 0x0009),
            (0x0030, 0, 4, 0, 0x80, 0x0030, 0x0030),
            (0x0041, 1, 0, 0, 0x80, 0x0061, 0x0041),
            (0x0047, 1, 0, 0, 0, 0x0067, 0x0047),
            (0x005F, 0, 0, 0, 0, 0x005F, 0x005F),
            (0x0061, 2, 0, 0, 0x80, 0x0061, 0x0041),
            (0x007F, 0, 0, 0, 0, 0x007F, 0x007F),
            (0x00A0, 0, 0, 0, 0, 0x00A0, 0x00A0),
            (0x00C9, 0, 0, 0, 0, 0x00C9, 0x00C9),
            (0x00FF, 0, 0, 0, 0, 0x00FF, 0x00FF),
            (0x0100, 0x101, 0, 0, 0, 0x0100, 0x0100),
            (0x03B1, 0x102, 0, 0, 0, 0x03B1, 0x03B1),
            (0x0660, 0, 4, 0, 0, 0x0660, 0x0660),
            (0x2028, 0, 0, 0, 0, 0x2028, 0x2028),
            (0x3000, 0, 0, 8, 0, 0x3000, 0x3000),
            (0x4E00, 0x100, 0, 0, 0, 0x4E00, 0x4E00),
            (0xFEFF, 0, 0, 8, 0, 0xFEFF, 0xFEFF),
            (0xFF10, 0, 4, 0, 0x80, 0xFF10, 0xFF10),
            (0xFF21, 0x101, 0, 0, 0x80, 0xFF21, 0xFF21),
        ];
        let user_locale: &[(u32, i32, i32, i32, i32, u32, u32)] = &[
            (0x0041, 0x101, 0, 0, 0x80, 0x0061, 0x0041),
            (0x0061, 0x102, 0, 0, 0x80, 0x0061, 0x0041),
            (0x00A0, 0, 0, 8, 0, 0x00A0, 0x00A0),
            (0x00AA, 0, 0, 0, 0, 0x00AA, 0x00AA),
            (0x00B2, 0, 4, 0, 0, 0x00B2, 0x00B2),
            (0x00B5, 0, 0, 0, 0, 0x00B5, 0x00B5),
            (0x00C9, 0x101, 0, 0, 0, 0x00E9, 0x00C9),
            (0x00DF, 0x102, 0, 0, 0, 0x00DF, 0x00DF),
            (0x00FF, 0x102, 0, 0, 0, 0x00FF, 0x0178),
            (0x0100, 0x101, 0, 0, 0, 0x0101, 0x0100),
            (0x0178, 0x101, 0, 0, 0, 0x00FF, 0x0178),
            (0x0391, 0x101, 0, 0, 0, 0x03B1, 0x0391),
            (0x0436, 0x102, 0, 0, 0, 0x0436, 0x0416),
            (0xFF21, 0x101, 0, 0, 0x80, 0xFF41, 0xFF21),
            (0xFF41, 0x102, 0, 0, 0x80, 0xFF41, 0xFF21),
        ];
        let check = |table: &[(u32, i32, i32, i32, i32, u32, u32)]| {
            for &(c, alpha, digit, space, xdigit, lower, upper) in table {
                assert_eq!(
                    (
                        iswalpha(c),
                        iswdigit(c),
                        iswspace(c),
                        iswxdigit(c),
                        towlower(c),
                        towupper(c)
                    ),
                    (alpha, digit, space, xdigit, lower, upper),
                    "U+{c:04X}"
                );
            }
        };
        set(LC_ALL, b"C");
        check(c_locale);
        set(LC_ALL, b"");
        check(user_locale);
        set(LC_ALL, b"C");
    }

    /// The wclass block, as captured: is_wctype of fixed wide characters against each of ctype.h's
    /// class masks, in the "C" locale, as a bit string over ALPHA DIGIT SPACE PUNCT UPPER LOWER
    /// XDIGIT CNTRL. The header spells _ALPHA as the 0x0100 bit alone, which the "C" locale's
    /// narrow table does not carry on its letters, so that bit also answers for _UPPER|_LOWER.
    #[test]
    fn is_wctype_as_captured() {
        let _locale = LOCALE.lock().unwrap();
        set(LC_ALL, b"C");
        // ctype.h's mask bits, as the header spells them.
        const H_ALPHA: u32 = 0x0100;
        const H_DIGIT: u32 = 0x0004;
        const H_SPACE: u32 = 0x0008;
        const H_PUNCT: u32 = 0x0010;
        const H_UPPER: u32 = 0x0001;
        const H_LOWER: u32 = 0x0002;
        const H_XDIGIT: u32 = 0x0080;
        const H_CNTRL: u32 = 0x0020;
        let masks = [
            H_ALPHA, H_DIGIT, H_SPACE, H_PUNCT, H_UPPER, H_LOWER, H_XDIGIT, H_CNTRL,
        ];
        // The capture's bit strings, one per probe.
        let captured: &[(u32, &str)] = &[
            (0x0061, "10000110"),
            (0x0035, "01000010"),
            (0x0020, "00100000"),
            (0x002E, "00010000"),
            (0x00E9, "00000000"),
            (0x03B1, "10000100"),
        ];
        for &(c, bits) in captured {
            for (j, &mask) in masks.iter().enumerate() {
                assert_eq!(
                    is_wctype(c, mask) != 0,
                    bits.as_bytes()[j] == b'1',
                    "U+{c:04X} against mask {mask:#06X}"
                );
            }
        }
        // The answer is the class bits found, masked: a small letter against _ALPHA|_DIGIT|_XDIGIT
        // answers _LOWER|_HEX, a capital against _ALPHA answers _UPPER, a digit against
        // _ALPHA|_DIGIT answers _DIGIT, and WEOF is in none.
        assert_eq!(is_wctype(0x0061, H_ALPHA | H_DIGIT | H_XDIGIT), 0x0082);
        assert_eq!(is_wctype(0x0041, H_ALPHA), 0x0001);
        assert_eq!(is_wctype(0x0035, H_ALPHA | H_DIGIT), 0x0004);
        assert_eq!(is_wctype(u32::from(WEOF), H_ALPHA | H_DIGIT), 0);
        set(LC_ALL, b"C");
    }

    /// toupper raises the "C" locale's ASCII letters alone, the user locale's code page 1252
    /// letters too; a value outside an unsigned char's passes unchanged.
    #[test]
    fn toupper_raises_in_the_locale() {
        let _locale = LOCALE.lock().unwrap();
        set(LC_ALL, b"C");
        assert_eq!(
            [b'a', b'z', b'A', b'1', b'{', 0xE9].map(|c| toupper(c as i32)),
            [b'A', b'Z', b'A', b'1', b'{', 0xE9].map(i32::from)
        );
        assert_eq!([-1, 0x161, -23].map(|c| toupper(c)), [-1, 0x161, -23]);
        set(LC_ALL, b"");
        assert_eq!(toupper(0xE9), 0xC9);
        assert_eq!(toupper(b'q' as i32), b'Q' as i32);
        set(LC_ALL, b"C");
    }

    /// The narrow is* functions over the 256 byte values, in the "C" locale: how many bytes each
    /// accepts, and its answer for 'a', '5', ' ', '.', 0x80 and 0xE9 (the class bits found).
    #[test]
    fn narrow_classes_as_captured() {
        let _locale = LOCALE.lock().unwrap();
        set(LC_ALL, b"C");
        let functions: [(&str, extern "C" fn(i32) -> i32, usize); 11] = [
            ("isalpha", isalpha, 52),
            ("isalnum", isalnum, 62),
            ("iscntrl", iscntrl, 33),
            ("isdigit", isdigit, 10),
            ("isgraph", isgraph, 94),
            ("islower", islower, 26),
            ("isprint", isprint, 95),
            ("ispunct", ispunct, 32),
            ("isspace", isspace, 6),
            ("isupper", isupper, 26),
            ("isxdigit", isxdigit, 22),
        ];
        // The probes' answers, in the order above: 'a', '5', ' ', '.', 0x80, 0xE9.
        let probes: [[i32; 6]; 11] = [
            [2, 0, 0, 0, 0, 0],
            [2, 4, 0, 0, 0, 0],
            [0, 0, 0, 0, 0, 0],
            [0, 4, 0, 0, 0, 0],
            [2, 4, 0, 16, 0, 0],
            [2, 0, 0, 0, 0, 0],
            [2, 4, 64, 16, 0, 0],
            [0, 0, 0, 16, 0, 0],
            [0, 0, 8, 0, 0, 0],
            [0, 0, 0, 0, 0, 0],
            [128, 128, 0, 0, 0, 0],
        ];
        let named = [b'a', b'5', b' ', b'.', 0x80, 0xE9];
        for (i, &(name, function, count)) in functions.iter().enumerate() {
            let accepted = (0..=255).filter(|&c| function(c) != 0).count();
            assert_eq!(accepted, count, "{name}");
            for (j, &c) in named.iter().enumerate() {
                assert_eq!(function(i32::from(c)), probes[i][j], "{name}(0x{c:02X})");
            }
            assert_eq!(function(-1), 0, "{name}(EOF)");
            assert_eq!(function(0x141), 0, "{name}(out of range)");
        }
        set(LC_ALL, b"C");
    }

    /// ctype's map block, as captured: _tolower and _toupper shift their argument by 0x20
    /// whatever it is (the exports carry no letter or range check), __isascii takes only the
    /// values below 0x80, and __toascii keeps a value's low 7 bits.
    #[test]
    fn map_functions_as_captured() {
        assert_eq!(
            [0x41, 0x61, 0x35, 0xC9].map(|c| _tolower(c)),
            [0x61, 0x81, 0x55, 0xE9]
        );
        assert_eq!([0x61, 0x41, 0xE9].map(|c| _toupper(c)), [0x41, 0x21, 0xC9]);
        assert_eq!(
            [0x00, 0x7F, 0x80, 0x141, -1].map(|c| isascii(c)),
            [1, 1, 0, 0, 0]
        );
        assert_eq!([0x141, 0x1FF, -1].map(|c| toascii(c)), [0x41, 0x7F, 0x7F]);
        assert_eq!(_tolower(-1), 0x1F);
        assert_eq!(_toupper(-1), -0x21);
    }

    /// tolower lowers the "C" locale's ASCII letters alone, the user locale's code page 1252
    /// letters too; a value outside an unsigned char's passes unchanged.
    #[test]
    fn tolower_lowers_in_the_locale() {
        let _locale = LOCALE.lock().unwrap();
        set(LC_ALL, b"C");
        assert_eq!(
            [b'A', b'Z', b'a', b'1', b'[', 0xC9].map(|c| tolower(c as i32)),
            [b'a', b'z', b'a', b'1', b'[', 0xC9].map(i32::from)
        );
        assert_eq!([-1, 0x141, -55].map(|c| tolower(c)), [-1, 0x141, -55]);
        set(LC_ALL, b"");
        assert_eq!(tolower(0xC9), 0xE9);
        assert_eq!(tolower(b'Q' as i32), b'q' as i32);
        set(LC_ALL, b"C");
    }
}
