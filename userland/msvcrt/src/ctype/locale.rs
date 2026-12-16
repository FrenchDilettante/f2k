//! The locale: setlocale's categories and names, and the LC_CTYPE tables the character
//! functions read.

use core::sync::atomic::{AtomicPtr, Ordering::Acquire, Ordering::Release};

use rtl::sync::Locked;

use super::{
    BLANK,
    CATEGORY_NAMES,
    CONTROL,
    CT_CTYPE1,
    DIGIT,
    HEX,
    LCMAP_LOWERCASE,
    LCMAP_UPPERCASE,
    LC_CTYPE,
    LC_MAX,
    LOCALE_IDEFAULTANSICODEPAGE,
    LOCALE_IDEFAULTCODEPAGE,
    LOCALE_SABBREVCTRYNAME,
    LOCALE_SABBREVLANGNAME,
    LOCALE_SENGCOUNTRY,
    LOCALE_SENGLANGUAGE,
    LOWER,
    PUNCT,
    SPACE,
    UPPER,
};
use crate::kernel32;
use crate::thread::Lock;

/// The "C" locale's table: ASCII's classes, nothing above.
const C_TABLE: [u16; 256] = {
    let mut table = [0u16; 256];
    let mut c = 0;
    while c < 128 {
        table[c] = match c as u8 {
            b' ' => SPACE | BLANK,
            0x09..=0x0D => SPACE | CONTROL,
            0x00..=0x1F | 0x7F => CONTROL,
            b'0'..=b'9' => DIGIT | HEX,
            b'A'..=b'F' => UPPER | HEX,
            b'G'..=b'Z' => UPPER,
            b'a'..=b'f' => LOWER | HEX,
            b'g'..=b'z' => LOWER,
            _ => PUNCT,
        };
        c += 1;
    }
    table
};

/// A locale's name, as setlocale answers it.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Name {
    bytes: [u8; 64],
    length: usize,
}

impl Name {
    const C: Name = Name::of(b"C");

    const fn of(text: &[u8]) -> Name {
        let mut bytes = [0; 64];
        let mut i = 0;
        while i < text.len() {
            bytes[i] = text[i];
            i += 1;
        }
        Name {
            bytes,
            length: text.len(),
        }
    }

    fn text(&self) -> &[u8] {
        &self.bytes[..self.length]
    }

    fn push(&mut self, text: &[u8]) {
        let room = self.bytes.len() - 1 - self.length;
        let take = text.len().min(room);
        self.bytes[self.length..self.length + take].copy_from_slice(&text[..take]);
        self.length += take;
    }
}

/// A locale setlocale can select: its LCID (0 for "C"), its ANSI code page, its name.
#[derive(Clone, Copy)]
struct Resolved {
    lcid: u32,
    page: u32,
    name: Name,
}

/// LC_CTYPE's tables: its locale (its LCID, 0 for "C", and its ANSI code page), and the classes
/// and case mappings of the 256 narrow characters in it. Once published they never change.
pub(crate) struct Tables {
    pub(crate) lcid: u32,
    pub(crate) page: u32,
    pub(crate) class: [u16; 256],
    pub(crate) lower: [u8; 256],
    pub(crate) upper: [u8; 256],
    /// The tables setlocale made before these (none for the "C" locale's): the ones it may reuse.
    next: Option<&'static Tables>,
}

/// The "C" locale's tables.
static C_TABLES: Tables = Tables {
    lcid: 0,
    page: 0,
    class: C_TABLE,
    lower: ascii_case(false),
    upper: ascii_case(true),
    next: None,
};

/// LC_CTYPE's tables: the "C" locale's, or tables setlocale made, published here whole (Release,
/// read with Acquire) and never freed. Only setlocale changes it, under the locale's lock.
static CTYPE: AtomicPtr<Tables> = AtomicPtr::new(core::ptr::addr_of!(C_TABLES).cast_mut());

/// LC_CTYPE's tables, as setlocale last published them.
pub(crate) fn tables() -> &'static Tables {
    // SAFETY: CTYPE holds C_TABLES, or tables `make_tables` made: filled in before setlocale's
    // Release store published them (this Acquire load sees them whole), and never changed or
    // freed after, so a shared reference to them is valid for the process's life.
    unsafe { &*CTYPE.load(Acquire) }
}

/// The locale's state, behind its lock: each category's name, the tables setlocale made (the
/// newest first), and setlocale's answer.
struct Locale {
    names: [Name; LC_MAX + 1],
    made: Option<&'static Tables>,
    /// setlocale's answer: its own storage, overwritten by the next call (as the C runtime's
    /// contract has it).
    answer: [u8; 512],
}

static STATE: Locked<Locale, Lock> = Locked::new(
    Lock::new(),
    Locale {
        names: [Name::C; LC_MAX + 1],
        made: None,
        answer: [0; 512],
    },
);

const fn ascii_case(upper: bool) -> [u8; 256] {
    let mut table = [0u8; 256];
    let mut c = 0;
    while c < 256 {
        table[c] = match c as u8 {
            b'A'..=b'Z' if !upper => c as u8 + 32,
            b'a'..=b'z' if upper => c as u8 - 32,
            _ => c as u8,
        };
        c += 1;
    }
    table
}

/// Whether LC_CTYPE is the "C" locale.
pub fn is_c_locale() -> bool {
    tables().lcid == 0
}

/// The LC_CTYPE locale's ANSI code page (0 for the "C" locale).
pub fn code_page() -> u32 {
    tables().page
}

/// A string locale value of `lcid` (GetLocaleInfoA), into `out`; its length.
fn locale_info(lcid: u32, lctype: u32, out: &mut [u8; 64]) -> usize {
    kernel32::locale_info(lcid, lctype, out).saturating_sub(1)
}

/// A numeric locale value of `lcid`.
fn locale_number(lcid: u32, lctype: u32) -> u32 {
    let mut text = [0u8; 64];
    let length = locale_info(lcid, lctype, &mut text);
    text[..length]
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .fold(0, |value, &b| value * 10 + (b - b'0') as u32)
}

fn equal_ignoring_case(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.eq_ignore_ascii_case(y))
}

/// The locale a setlocale name selects: "C", "" (the user's), or
/// `language[_country][.code_page]` / `.code_page` naming the user's locale (kernel32 knows that
/// one alone) by its English or abbreviated names, its code page its ANSI one (or "ACP"), or its
/// OEM one (or "OCP").
fn resolve(text: &[u8]) -> Option<Resolved> {
    if text == b"C" {
        return Some(Resolved {
            lcid: 0,
            page: 0,
            name: Name::C,
        });
    }
    let lcid = kernel32::user_default_lcid();
    let ansi = locale_number(lcid, LOCALE_IDEFAULTANSICODEPAGE);
    let mut page = ansi;
    if !text.is_empty() {
        let (names, code_page) = match text.iter().position(|&b| b == b'.') {
            Some(dot) => (&text[..dot], Some(&text[dot + 1..])),
            None => (text, None),
        };
        let (language, country) = match names.iter().position(|&b| b == b'_') {
            Some(underscore) => (&names[..underscore], Some(&names[underscore + 1..])),
            None => (names, None),
        };
        let matches = |given: &[u8], lctypes: &[u32], aliases: &[&[u8]]| {
            lctypes.iter().any(|&lctype| {
                let mut value = [0u8; 64];
                let length = locale_info(lcid, lctype, &mut value);
                equal_ignoring_case(given, &value[..length])
            }) || aliases
                .iter()
                .any(|alias| equal_ignoring_case(given, alias))
        };
        if !language.is_empty()
            && !matches(
                language,
                &[LOCALE_SENGLANGUAGE, LOCALE_SABBREVLANGNAME],
                &[
                    b"american",
                    b"american english",
                    b"american-english",
                    b"english-american",
                    b"english-us",
                    b"english-usa",
                ],
            )
        {
            return None;
        }
        if language.is_empty() && code_page.is_none() {
            return None;
        }
        if let Some(country) = country {
            if !matches(
                country,
                &[LOCALE_SENGCOUNTRY, LOCALE_SABBREVCTRYNAME],
                &[b"america", b"united-states", b"us"],
            ) {
                return None;
            }
        }
        if let Some(code_page) = code_page {
            let oem = locale_number(lcid, LOCALE_IDEFAULTCODEPAGE);
            page = if equal_ignoring_case(code_page, b"ACP") {
                ansi
            } else if equal_ignoring_case(code_page, b"OCP") {
                oem
            } else if !code_page.is_empty() && code_page.iter().all(u8::is_ascii_digit) {
                code_page.iter().fold(0u32, |value, &b| {
                    value.saturating_mul(10).saturating_add((b - b'0') as u32)
                })
            } else {
                return None;
            };
            if page != ansi && page != oem {
                return None;
            }
        }
    }
    let mut name = Name::of(b"");
    let mut value = [0u8; 64];
    let length = locale_info(lcid, LOCALE_SENGLANGUAGE, &mut value);
    name.push(&value[..length]);
    name.push(b"_");
    let length = locale_info(lcid, LOCALE_SENGCOUNTRY, &mut value);
    name.push(&value[..length]);
    name.push(b".");
    let mut digits = [0u8; 10];
    let mut count = 0;
    let mut rest = page;
    loop {
        digits[count] = b'0' + (rest % 10) as u8;
        count += 1;
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    digits[..count].reverse();
    name.push(&digits[..count]);
    Some(Resolved { lcid, page, name })
}

/// New LC_CTYPE tables for `locale` (not the "C" locale), from the C runtime's heap, `next` after
/// them; none when the heap has no room. They are never freed: a reader may hold them at any time.
fn make_tables(locale: &Resolved, next: Option<&'static Tables>) -> Option<&'static Tables> {
    let block = crate::heap::allocate(core::mem::size_of::<Tables>(), true).cast::<Tables>();
    if block.is_null() {
        return None;
    }
    debug_assert!(block.is_aligned());
    // SAFETY: a fresh, zeroed block of the C runtime's heap of a Tables' size, aligned (the heap's
    // blocks are 8-aligned), and all zero is a valid Tables (numbers, and `next` none). It is never
    // freed, and nothing else reaches it until it is published.
    let tables: &'static mut Tables = unsafe { &mut *block };
    tables.lcid = locale.lcid;
    tables.page = locale.page;
    tables.next = next;
    let mut bytes = [0u8; 256];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = i as u8;
    }
    kernel32::string_type_a(locale.lcid, CT_CTYPE1, &bytes, &mut tables.class);
    kernel32::lcmap_a(locale.lcid, LCMAP_LOWERCASE, &bytes, &mut tables.lower);
    kernel32::lcmap_a(locale.lcid, LCMAP_UPPERCASE, &bytes, &mut tables.upper);
    Some(tables)
}

impl Locale {
    /// LC_CTYPE's tables for `locale`: the "C" locale's, those made before for its LCID and code
    /// page, or new ones; none when the heap has no room for them.
    fn tables_for(&mut self, locale: &Resolved) -> Option<&'static Tables> {
        if locale.lcid == 0 {
            return Some(&C_TABLES);
        }
        let mut made = self.made;
        while let Some(tables) = made {
            if (tables.lcid, tables.page) == (locale.lcid, locale.page) {
                return Some(tables);
            }
            made = tables.next;
        }
        let tables = make_tables(locale, self.made)?;
        self.made = Some(tables);
        Some(tables)
    }

    /// The name setlocale answers for `category`, into its answer storage: the storage's address.
    /// It stays valid for the process's life; the next setlocale overwrites it, as the C runtime's
    /// contract says.
    fn answer(&mut self, category: usize) -> *const u8 {
        let names = &self.names;
        let storage = &mut self.answer;
        let mut length = 0;
        let mut push = |text: &[u8]| {
            let take = text.len().min(storage.len() - 1 - length);
            storage[length..length + take].copy_from_slice(&text[..take]);
            length += take;
        };
        if category == 0 && names[1..].iter().any(|name| *name != names[1]) {
            for c in 1..=LC_MAX {
                if c > 1 {
                    push(b";");
                }
                push(CATEGORY_NAMES[c]);
                push(b"=");
                push(names[c].text());
            }
        } else {
            push(names[category.max(1)].text());
        }
        storage[length] = 0;
        storage.as_ptr()
    }

    /// setlocale's work, under the locale's lock: `category` set to the locale `text` names, or
    /// asked (none); the answer's address, or none when `text` names no locale or the heap has no
    /// room for its tables (nothing changes then).
    fn set(&mut self, category: usize, text: Option<&[u8]>) -> Option<*const u8> {
        if let Some(text) = text {
            let mut chosen = [None; LC_MAX + 1];
            if category == 0 && text.contains(&b'=') {
                chosen = resolve_composite(text)?;
            } else {
                let resolved = resolve(text)?;
                if category == 0 {
                    chosen[1..].fill(Some(resolved));
                } else {
                    chosen[category] = Some(resolved);
                }
            }
            let ctype = match &chosen[LC_CTYPE as usize] {
                Some(locale) => Some(self.tables_for(locale)?),
                None => None,
            };
            for (name, locale) in self.names.iter_mut().zip(&chosen) {
                if let Some(locale) = locale {
                    *name = locale.name;
                }
            }
            if let Some(tables) = ctype {
                CTYPE.store(core::ptr::from_ref(tables).cast_mut(), Release);
            }
        }
        Some(self.answer(category))
    }
}

/// A composite LC_ALL name's categories (`LC_X=name;…`) resolved, each in its place; none when
/// one names no category or no locale.
fn resolve_composite(text: &[u8]) -> Option<[Option<Resolved>; LC_MAX + 1]> {
    let mut resolved = [None; LC_MAX + 1];
    for part in text.split(|&b| b == b';') {
        let equals = part.iter().position(|&b| b == b'=')?;
        let category = (1..=LC_MAX).find(|&c| CATEGORY_NAMES[c] == &part[..equals])?;
        resolved[category] = Some(resolve(&part[equals + 1..])?);
    }
    Some(resolved)
}

/// setlocale: `category`'s locale set to the one `locale` names, or asked (NULL); answers its name
/// (LC_ALL's composite when its categories differ), or NULL when `locale` names none (nothing
/// changes) or the category is unknown.
///
/// # Safety
///
/// `locale` is null or a NUL-terminated string.
#[unsafe(export_name = "f2k_export_setlocale")]
pub unsafe extern "C" fn setlocale(category: i32, locale: *const u8) -> *const u8 {
    if !(0..=LC_MAX as i32).contains(&category) {
        return core::ptr::null();
    }
    let category = category as usize;
    // SAFETY: the caller's string.
    let text =
        (!locale.is_null()).then(|| unsafe { core::ffi::CStr::from_ptr(locale.cast()) }.to_bytes());
    STATE
        .with(|state| state.set(category, text))
        .unwrap_or(core::ptr::null())
}

/// Whether `category` (LC_COLLATE to LC_TIME) is the "C" locale's.
pub fn is_c_category(category: i32) -> bool {
    let category = usize::try_from(category).unwrap_or(usize::MAX);
    STATE.with(|state| {
        state
            .names
            .get(category)
            .is_none_or(|name| *name == Name::C)
    })
}

#[cfg(test)]
mod tests {
    use crate::ctype::{
        tests::{ask, set, LOCALE},
        LC_ALL,
        LC_CTYPE,
    };

    /// wide's locale block.
    #[test]
    fn setlocale_as_captured() {
        let _locale = LOCALE.lock().unwrap();
        let user = Some("English_United States.1252".to_string());
        assert_eq!(ask(LC_ALL).as_deref(), Some("C"));
        assert_eq!(set(LC_ALL, b""), user);
        assert_eq!(ask(LC_CTYPE), user);
        assert_eq!(set(LC_ALL, b"C").as_deref(), Some("C"));
        assert_eq!(set(LC_ALL, b"zz-not-a-locale"), None);
        assert_eq!(ask(LC_ALL).as_deref(), Some("C"));
        assert_eq!(set(4, b""), user);
        assert_eq!(
            ask(LC_ALL).as_deref(),
            Some("LC_COLLATE=C;LC_CTYPE=C;LC_MONETARY=C;LC_NUMERIC=English_United States.1252;LC_TIME=C")
        );
        let composite = ask(LC_ALL).unwrap();
        assert_eq!(set(LC_ALL, b"C").as_deref(), Some("C"));
        assert_eq!(set(LC_ALL, composite.as_bytes()), Some(composite));
        assert_eq!(set(LC_ALL, b"english_usa.1252"), user);
        assert_eq!(set(LC_ALL, b".ACP"), user);
        assert_eq!(set(LC_ALL, b"German"), None);
        assert_eq!(set(6, b"C"), None);
        assert_eq!(set(LC_ALL, b"C").as_deref(), Some("C"));
    }
}
