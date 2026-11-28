//! A batch argument's `%~` modifiers (`call /?`): the parts of its full or short path, and the
//! attributes, last write and size of the file it names.

use core::fmt;

use super::format;
use crate::{copy, Time, TooLong, Variables, MAX_LINE, SPACE};

/// The letters a batch argument's `%~` may carry before its digit (`call /?`): the argument as a
/// full path, its drive, path, name, extension, short name, attributes, time and size.
pub(crate) const MODIFIERS: &[u8] = b"fdpnxsatz";

/// The attributes `%~a1` shows, in its order, by their FILE_ATTRIBUTE_ bits: directory,
/// read-only, archive, hidden, system, compressed, offline, temporary, reparse point; a `-` for
/// each the file has not.
const ATTRIBUTES: [(u8, u32); 9] = [
    (b'd', 0x10),
    (b'r', 0x01),
    (b'a', 0x20),
    (b'h', 0x02),
    (b's', 0x04),
    (b'c', 0x800),
    (b'o', 0x1000),
    (b't', 0x100),
    (b'l', 0x400),
];

/// A batch argument's `%~` modifiers applied to `name` (the argument without its quotes), in
/// `value`, in the order of the directory-listing line `for /?`'s `%~ftzaI` shows: the attributes
/// (`a`), last write's date and time (`t`, as [`Written`] shows them) and size (`z`) of the file
/// it names, then the parts of its full path (`f` all of it, else `d` its drive, `p` its
/// directory, `n` its name, `x` its extension, in that order), separated by blanks. With `s` the
/// parts are those of its short path ([`short_path`]), all of it when no other letter picks a
/// part. The attributes, time and size are left out for a name that names nothing. An empty
/// argument gives nothing. The units written.
#[inline(never)]
pub(crate) fn modified(
    name: &[u16],
    letters: &[u16],
    variables: &mut dyn Variables,
    value: &mut [u16],
) -> Result<usize, TooLong> {
    if name.is_empty() {
        return Ok(0);
    }
    let has = |letter: u8| letters.contains(&u16::from(letter));
    let mut full = [0; MAX_LINE];
    let full = match variables.full_path(name, &mut full) {
        Some(length) => &full[..length],
        None => name,
    };
    let file = variables.file(full);
    let mut length = 0;
    let gap = |length: &mut usize, value: &mut [u16]| {
        if *length > 0 {
            copy(&[SPACE], value, length)
        } else {
            Ok(())
        }
    };
    if let (true, Some((attributes, _))) = (has(b'a'), file) {
        for (letter, bit) in ATTRIBUTES {
            let shown = if attributes & bit != 0 { letter } else { b'-' };
            copy(&[u16::from(shown)], value, &mut length)?;
        }
    }
    let written = if has(b't') {
        file.and_then(|_| variables.written(full))
    } else {
        None
    };
    if let Some(time) = written {
        gap(&mut length, value)?;
        length += format(&mut value[length..], format_args!("{}", Written(&time)))?;
    }
    if let (true, Some((_, size))) = (has(b'z'), file) {
        gap(&mut length, value)?;
        length += format(&mut value[length..], format_args!("{size}"))?;
    }
    let mut short = [0; MAX_LINE];
    let path = if has(b's') {
        short_path(full, variables, &mut short)
    } else {
        full
    };
    let (drive, directory, stem, extension) = path_parts(path);
    let parts = [
        (b'd', drive),
        (b'p', directory),
        (b'n', stem),
        (b'x', extension),
    ];
    let picked = parts.iter().any(|&(letter, _)| has(letter));
    let whole = has(b'f') || (has(b's') && !picked);
    if picked || whole {
        gap(&mut length, value)?;
        for (letter, part) in parts {
            if whole || has(letter) {
                copy(part, value, &mut length)?;
            }
        }
    }
    Ok(length)
}

/// `%~s`'s path: the full path `full` with each long name in it replaced by its 8.3 name
/// ([`Variables::short_path`]), in `buffer`; `full` itself when the short path cannot be made
/// (nothing goes by it).
fn short_path<'a>(
    full: &'a [u16],
    variables: &mut dyn Variables,
    buffer: &'a mut [u16],
) -> &'a [u16] {
    match variables.short_path(full, buffer) {
        Some(length) => &buffer[..length],
        None => full,
    }
}

/// A file's last write as `%~t1` shows it, the US short date then the time on a 12-hour clock
/// without seconds, as `time /t` shows it: `11/04/2026 06:31 PM`.
pub struct Written<'a>(pub &'a Time);

impl fmt::Display for Written<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let time = self.0;
        let hour = match time.hour % 12 {
            0 => 12,
            hour => hour,
        };
        let half = if time.hour < 12 { "AM" } else { "PM" };
        write!(
            f,
            "{:02}/{:02}/{:04} {hour:02}:{:02} {half}",
            time.month, time.day, time.year, time.minute
        )
    }
}

/// A full path's drive (`C:`), directory (`\WINNT\`), name and extension (`.exe`, its dot
/// included; none without a dot in the last component).
fn path_parts(path: &[u16]) -> (&[u16], &[u16], &[u16], &[u16]) {
    let drive = match path {
        [_, colon, ..] if *colon == u16::from(b':') => 2,
        _ => 0,
    };
    let name = path
        .iter()
        .rposition(|&unit| unit == u16::from(b'\\') || unit == u16::from(b'/'))
        .map_or(drive, |separator| separator + 1)
        .max(drive);
    let dot = path[name..]
        .iter()
        .rposition(|&unit| unit == u16::from(b'.'))
        .map_or(path.len(), |dot| name + dot);
    (
        &path[..drive],
        &path[drive..name],
        &path[name..dot],
        &path[dot..],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{in_batch, Fake, TIME};

    #[test]
    fn a_batch_argument_s_modifiers() {
        let mut fake = Fake::new(&[]);
        fake.files
            .insert("C:\\WINNT\\A.TXT".to_string(), (0x21, 42));
        let arguments = "t \"a.txt\" b.c.d e";
        assert_eq!(
            in_batch("[%~f1][%~d1][%~p1][%~n1][%~x1]", arguments, &mut fake),
            "[C:\\WINNT\\a.txt][C:][\\WINNT\\][a][.txt]"
        );
        assert_eq!(
            in_batch("[%~nx2][%~xn2][%~n3%~x3]", arguments, &mut fake),
            "[b.c.d][b.c.d][e]"
        );
        // The attributes and size of a file there is; nothing of them for one there is not.
        assert_eq!(
            in_batch("[%~a1][%~z1]", arguments, &mut fake),
            "[-ra------][42]"
        );
        assert_eq!(
            in_batch("[%~zanx1][%~az2][%~z4]", arguments, &mut fake),
            "[-ra------ 42 a.txt][][]"
        );
        // %0 not quoted is the batch file found; quoted, its name as typed.
        assert_eq!(
            in_batch("[%~nx0][%~x0][%~dp0]", arguments, &mut fake),
            "[t.cmd][.cmd][C:\\D\\]"
        );
        assert_eq!(in_batch("[%~nx0][%~x0]", "\"t\" x", &mut fake), "[t][]");
    }

    #[test]
    fn s_reads_the_short_path_and_t_the_last_write() {
        let mut fake = Fake::new(&[]);
        fake.files.insert(
            "C:\\WINNT\\LONG NAME\\A LONG FILE.TEXT".to_string(),
            (0x20, 7),
        );
        fake.short.insert(
            "C:\\WINNT\\LONG NAME\\A LONG FILE.TEXT".to_string(),
            "C:\\WINNT\\LONGNA~1\\ALONGF~1.TEX".to_string(),
        );
        let arguments = "t \"long name\\a long file.text\" missing.txt";
        // `s` alone is the whole short path; with part letters, those parts of it.
        assert_eq!(
            in_batch("[%~s1][%~sf1][%~fs1]", arguments, &mut fake),
            "[C:\\WINNT\\LONGNA~1\\ALONGF~1.TEX][C:\\WINNT\\LONGNA~1\\ALONGF~1.TEX]\
             [C:\\WINNT\\LONGNA~1\\ALONGF~1.TEX]"
        );
        assert_eq!(
            in_batch("[%~snx1][%~sp1][%~sd1][%~nx1]", arguments, &mut fake),
            "[ALONGF~1.TEX][\\WINNT\\LONGNA~1\\][C:][a long file.text]"
        );
        // A name with no short path (nothing goes by it) keeps its full path.
        assert_eq!(
            in_batch("[%~s2][%~snx2]", arguments, &mut fake),
            "[C:\\WINNT\\missing.txt][missing.txt]"
        );
        // The last write as `11/03/2026 06:31 PM`, in the directory-listing order with the
        // attributes, the size and the path; nothing of it for a file there is not.
        assert_eq!(
            in_batch("[%~t1][%~t2]", arguments, &mut fake),
            "[11/03/2026 06:31 PM][]"
        );
        assert_eq!(
            in_batch("[%~ftza1]", arguments, &mut fake),
            "[--a------ 11/03/2026 06:31 PM 7 C:\\WINNT\\long name\\a long file.text]"
        );
        assert_eq!(
            in_batch("[%~tsnx1][%~tnx2]", arguments, &mut fake),
            "[11/03/2026 06:31 PM ALONGF~1.TEX][missing.txt]"
        );
    }

    #[test]
    fn written_is_the_us_date_and_a_twelve_hour_clock() {
        let at = |hour, minute| {
            let time = Time {
                year: 2026,
                month: 1,
                day: 9,
                hour,
                minute,
                ..TIME
            };
            Written(&time).to_string()
        };
        assert_eq!(at(0, 5), "01/09/2026 12:05 AM");
        assert_eq!(at(9, 30), "01/09/2026 09:30 AM");
        assert_eq!(at(12, 0), "01/09/2026 12:00 PM");
        assert_eq!(at(23, 59), "01/09/2026 11:59 PM");
    }
}
