//! A variable's value edited as it expands: `%NAME:~offset,count%` keeps a part of it,
//! `%NAME:old=new%` replaces text in it (`set /?`).

use crate::{copy, fold, same_name, TooLong, EQUALS, LINE};

/// A variable's value, at the start of `buffer` and `length` units long, edited as `name` (the
/// text between its `%`s, its colon at `colon`) says: `~offset,count` keeps the part [`cut`]
/// says, and `old=new` replaces `old` ([`replace`]). A substring whose numbers cannot be read
/// gives `name` itself, as Windows 2000's cmd expands it. The units the result holds.
pub(super) fn edit(
    name: &[u16],
    colon: usize,
    length: usize,
    buffer: &mut [u16],
) -> Result<usize, TooLong> {
    let spec = &name[colon + 1..];
    if spec.first() == Some(&u16::from(b'~')) {
        return Ok(match offsets(&spec[1..]) {
            Some((offset, count)) => {
                let range = cut(length, offset, count);
                buffer.copy_within(range.clone(), 0);
                range.len()
            }
            None => {
                let mut written = 0;
                copy(name, buffer, &mut written)?;
                written
            }
        });
    }
    let equals = spec
        .iter()
        .position(|&unit| unit == EQUALS)
        .unwrap_or(spec.len());
    let new = spec.get(equals + 1..).unwrap_or(&[]);
    replace(&spec[..equals], new, length, buffer)
}

/// `%NAME:old=new%`'s value, from the value at the start of `buffer` (`length` units): every
/// `old` replaced by `new`, whatever the case of their ASCII letters; `*old` replaces everything
/// up to the first `old`, that `old` included. An empty `old` changes nothing. The units the
/// result holds.
#[inline(never)]
fn replace(old: &[u16], new: &[u16], length: usize, buffer: &mut [u16]) -> Result<usize, TooLong> {
    let mut value = [0; LINE];
    let value = value.get_mut(..length).ok_or(TooLong)?;
    value.copy_from_slice(&buffer[..length]);
    let (old, first) = match old.split_first() {
        Some((&star, rest)) if star == u16::from(b'*') => (rest, true),
        _ => (old, false),
    };
    if old.is_empty() {
        return Ok(length);
    }
    let matches = |at: usize| {
        value
            .get(at..at + old.len())
            .is_some_and(|text| same_name(text, old))
    };
    let mut written = 0;
    let mut at = 0;
    if first {
        if let Some(found) = (0..length).find(|&at| matches(at)) {
            copy(new, buffer, &mut written)?;
            at = found + old.len();
        }
    } else {
        while at < length {
            if matches(at) {
                copy(new, buffer, &mut written)?;
                at += old.len();
            } else {
                copy(&value[at..at + 1], buffer, &mut written)?;
                at += 1;
            }
        }
    }
    copy(&value[at..], buffer, &mut written)?;
    Ok(written)
}

/// A number as C's `strtol` reads it with base 0, at the start of `text`: an optional sign, then
/// `0x` and hexadecimal digits, `0` and octal digits, or decimal digits. The number and the text
/// after it; None without a digit.
pub(crate) fn number(text: &[u16]) -> Option<(i64, &[u16])> {
    let (negative, text) = match text.split_first() {
        Some((&unit, rest)) if unit == u16::from(b'-') => (true, rest),
        Some((&unit, rest)) if unit == u16::from(b'+') => (false, rest),
        _ => (false, text),
    };
    let zero = u16::from(b'0');
    let (radix, digits) = match text {
        [first, x, rest @ ..]
            if *first == zero
                && fold(*x) == u16::from(b'X')
                && rest
                    .first()
                    .is_some_and(|&unit| hex_digit(unit, 16).is_some()) =>
        {
            (16, rest)
        }
        [first, ..] if *first == zero => (8, text),
        _ => (10, text),
    };
    let count = digits
        .iter()
        .take_while(|&&unit| hex_digit(unit, radix).is_some())
        .count();
    if count == 0 {
        return None;
    }
    let mut value: i64 = 0;
    for &unit in &digits[..count] {
        let digit = i64::from(hex_digit(unit, radix)?);
        value = value.saturating_mul(i64::from(radix)).saturating_add(digit);
    }
    Some((if negative { -value } else { value }, &digits[count..]))
}

/// `unit`'s value as a digit of `radix`: None for no such digit.
fn hex_digit(unit: u16, radix: u32) -> Option<u32> {
    char::from_u32(u32::from(unit))?.to_digit(radix)
}

/// A substring's numbers, the text after its `~`: `offset` or `offset,count`, each as
/// [`number`] reads it, nothing after them; None when they cannot be read.
fn offsets(spec: &[u16]) -> Option<(i64, Option<i64>)> {
    let (offset, rest) = number(spec)?;
    match rest.split_first() {
        None => Some((offset, None)),
        Some((&comma, rest)) if comma == u16::from(b',') => match number(rest)? {
            (count, []) => Some((offset, Some(count))),
            _ => None,
        },
        _ => None,
    }
}

/// A variable's name with a substring after it (`set /?`): `NAME:~offset` or
/// `NAME:~offset,count`, read as the name, the offset and the count (None for the rest of the
/// value), the numbers as [`number`] reads them. None for a name without one, or one whose numbers
/// cannot be read.
pub fn substring(name: &[u16]) -> Option<(&[u16], i64, Option<i64>)> {
    let colon = name.iter().position(|&unit| unit == u16::from(b':'))?;
    let spec = name[colon + 1..].strip_prefix(&[u16::from(b'~')])?;
    let (offset, count) = offsets(spec)?;
    Some((&name[..colon], offset, count))
}

/// The part of a value `length` units long that a substring keeps: from `offset` (counted from
/// the end when negative), `count` units (all but the last `-count` when negative, the rest
/// without one); what lies outside the value is left out.
pub fn cut(length: usize, offset: i64, count: Option<i64>) -> core::ops::Range<usize> {
    let whole = length as i64;
    let from_end = |n: i64| {
        if n < 0 {
            (whole + n).max(0)
        } else {
            n.min(whole)
        }
    };
    let start = from_end(offset);
    let end = match count {
        None => whole,
        Some(count) if count < 0 => (whole + count).max(start),
        Some(count) => start.saturating_add(count).min(whole),
    };
    start as usize..end.max(start) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{expanded, in_batch, wide, Fake};

    #[test]
    fn a_value_s_replacements() {
        let mut fake = Fake::new(&[("S", "one two three")]);
        assert_eq!(
            in_batch("[%S:two=2%][%S:ONE=1%][%S:*two=X%][%S:o=%]", "t", &mut fake),
            "[one 2 three][1 two three][X three][ne tw three]"
        );
        assert_eq!(
            expanded("[%S:e=EE%][%S:=x%]", 0, &mut fake),
            Ok("[onEE two thrEEEE][one two three]".to_string())
        );
        assert_eq!(
            expanded("[%S:*zz=x%]", 0, &mut fake),
            Ok("[one two three]".to_string())
        );
        // A hidden variable whose name ends with a colon still expands whole.
        let mut fake = Fake::new(&[("=C:", "C:\\x")]);
        assert_eq!(expanded("%=C:%", 0, &mut fake), Ok("C:\\x".to_string()));
    }

    #[test]
    fn substrings_at_the_value_s_edges_and_malformed() {
        let mut fake = Fake::new(&[("S", "one two three")]);
        assert_eq!(
            in_batch(
                "[%S:~0,0%][%S:~-100%][%S:~5,-100%][%S:~100%][%S:~-100,3%]",
                "t",
                &mut fake
            ),
            "[][one two three][][][one]"
        );
        // Numbers as strtol reads them, base 0; others leave the name between the percents.
        assert_eq!(
            in_batch("[%S:~0x4%][%S:~010%]", "t", &mut fake),
            "[two three][three]"
        );
        assert_eq!(
            in_batch("[%S:~a%][%S:~4x%][%S:~1,%]", "t", &mut fake),
            "[S:~a][S:~4x][S:~1,]"
        );
    }

    #[test]
    fn a_substring_s_name_offset_and_count() {
        let name = wide("CD");
        assert_eq!(substring(&wide("CD:~0,2")), Some((&name[..], 0, Some(2))));
        assert_eq!(substring(&wide("CD:~-10")), Some((&name[..], -10, None)));
        assert_eq!(
            substring(&wide("CD:~+1,-2")),
            Some((&name[..], 1, Some(-2)))
        );
        assert_eq!(substring(&wide("CD")), None);
        assert_eq!(substring(&wide("CD:a=b")), None);
        assert_eq!(substring(&wide("CD:~")), None);
        assert_eq!(substring(&wide("CD:~x")), None);
        assert_eq!(substring(&wide("CD:~1,")), None);
    }

    #[test]
    fn a_substring_s_part_of_the_value() {
        // `set /?`'s examples, on a value of 20 units.
        assert_eq!(cut(20, 10, Some(5)), 10..15);
        assert_eq!(cut(20, -10, None), 10..20);
        assert_eq!(cut(20, 0, Some(-2)), 0..18);
        assert_eq!(cut(20, 10, None), 10..20);
        // Past either end: what lies inside the value.
        assert_eq!(cut(20, 30, None), 20..20);
        assert_eq!(cut(20, -30, Some(3)), 0..3);
        assert_eq!(cut(20, 15, Some(10)), 15..20);
        assert_eq!(cut(20, 15, Some(-10)), 15..15);
        assert_eq!(cut(0, 0, Some(2)), 0..0);
    }

    #[test]
    fn a_substring_expands_at_the_prompt_and_in_a_batch() {
        let mut fake = Fake::new(&[("P", "abcdef")]);
        fake.directory = "Z:\\cmd\\batcd".to_string();
        // batcd: the drive's hidden variable's name from %CD:~0,2%.
        assert_eq!(expanded("=%CD:~0,2%", 0, &mut fake), Ok("=Z:".to_string()));
        assert_eq!(
            expanded("[%p:~1,3%][%P:~-2%][%P:~0,-1%]", 0, &mut fake),
            Ok("[bcd][ef][abcde]".to_string())
        );
        assert_eq!(
            in_batch("[%P:~2%][%errorlevel:~0,1%]", "t", &mut fake),
            "[cdef][7]"
        );
        // An undefined variable's substring: in a batch, `%NOPE:` goes and the rest is read on
        // (its closing `%`, alone, goes too); as typed at the prompt.
        assert_eq!(in_batch("[%NOPE:~0,2%]", "t", &mut fake), "[~0,2]");
        assert_eq!(in_batch("[%NOPE:a=b%]", "t", &mut fake), "[a=b]");
        assert_eq!(
            expanded("[%NOPE:~0,2%]", 0, &mut fake),
            Ok("[%NOPE:~0,2%]".to_string())
        );
    }
}
