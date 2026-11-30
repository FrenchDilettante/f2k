//! The text's block and a multiline edit's line starts, the texts messages hand in, and the undo
//! record.

use rtl::edge::{InStr, InWStr};

use super::{fixed, State, CR, ES_LOWERCASE, ES_UPPERCASE, GROW, LF};
use crate::imports;
use crate::imports::{LocalLocked, LMEM_FIXED, LMEM_MOVEABLE, LMEM_ZEROINIT};

// --- The text ------------------------------------------------------------------------------------

/// Run `f` on the edit's text, its block locked (see the module notes on the last error); none
/// when the block cannot be locked.
pub(super) fn with_text<R>(s: &State, f: impl FnOnce(&[u16]) -> R) -> Option<R> {
    let locked = LocalLocked::new(s.text)?;
    let units = locked.units();
    Some(f(&units[..(s.length as usize).min(units.len())]))
}

/// A fixed block holding `units` (0 for none); none when there is no room.
pub(super) fn keep_units(units: &[u16]) -> Option<usize> {
    if units.is_empty() {
        return Some(0);
    }
    let block = imports::local_alloc(LMEM_FIXED, 2 * units.len())?;
    let mut held = fixed::<u16>(block)?;
    held.as_mut_slice()[..units.len()].copy_from_slice(units);
    Some(block)
}

/// The starts of `text`'s lines into `out` (as many as fit): 0, then the unit after each CR LF;
/// how many lines there are.
fn line_starts(text: &[u16], out: &mut [u32]) -> usize {
    let mut count = 1;
    if let Some(first) = out.first_mut() {
        *first = 0;
    }
    let mut at = 0;
    while at + 1 < text.len() {
        if text[at] == CR && text[at + 1] == LF {
            if let Some(slot) = out.get_mut(count) {
                *slot = (at + 2) as u32;
            }
            count += 1;
            at += 2;
        } else {
            at += 1;
        }
    }
    count
}

/// A multiline edit's line starts rebuilt from its text (`text`, as it now is).
fn rebuild_lines(s: &mut State, text: &[u16]) {
    let count = line_starts(text, &mut []);
    let room = imports::local_size(s.starts) / 4;
    if count > room {
        let wanted = 4 * (count + count / 4 + 8);
        match imports::local_realloc(s.starts, wanted, LMEM_MOVEABLE | LMEM_ZEROINIT) {
            Some(block) => s.starts = block,
            None => return,
        }
    }
    if let Some(mut starts) = fixed::<u32>(s.starts) {
        line_starts(text, starts.as_mut_slice());
        s.lines = count as u32;
    }
}

/// The text's units from `start` to `end` replaced by `new`, the text's block grown as it needs
/// (locked to write: see the module notes); false when it could not grow (the text as it was).
pub(super) fn splice(s: &mut State, start: u32, end: u32, new: &[u16]) -> bool {
    if start == end && new.is_empty() {
        return true;
    }
    let (start, end, length) = (start as usize, end as usize, s.length as usize);
    let grown = length - (end - start) + new.len();
    if grown + 1 > imports::local_size(s.text) / 2 {
        let wanted = grown + grown / 4 + GROW;
        match imports::local_realloc(s.text, 2 * wanted, LMEM_MOVEABLE | LMEM_ZEROINIT) {
            Some(block) => s.text = block,
            None => return false,
        }
    }
    let Some(mut locked) = LocalLocked::new(s.text) else {
        return false;
    };
    let units = locked.units_mut();
    units.copy_within(end..length, start + new.len());
    units[start..start + new.len()].copy_from_slice(new);
    s.length = grown as u32;
    if s.multiline() {
        rebuild_lines(s, &units[..grown]);
    }
    true
}

/// The text emptied, its block not read (as WM_SETTEXT empties it: the capture's err=- for an
/// empty text).
pub(super) fn empty_text(s: &mut State) {
    s.length = 0;
    s.lines = 1;
    if let Some(mut starts) = fixed::<u32>(s.starts) {
        if let Some(first) = starts.as_mut_slice().first_mut() {
            *first = 0;
        }
    }
}

/// The start of line `line`.
pub(super) fn line_start(s: &State, line: u32) -> u32 {
    if !s.multiline() || line == 0 {
        return 0;
    }
    fixed::<u32>(s.starts)
        .and_then(|starts| starts.as_slice().get(line as usize).copied())
        .unwrap_or(s.length)
}

/// The line unit `at` is on (the last line for one past the text).
pub(super) fn line_of(s: &State, at: u32) -> u32 {
    if !s.multiline() {
        return 0;
    }
    let Some(starts) = fixed::<u32>(s.starts) else {
        return 0;
    };
    let lines = &starts.as_slice()[..(s.line_count() as usize).min(starts.as_slice().len())];
    match lines.binary_search(&at) {
        Ok(line) => line as u32,
        Err(after) => after.saturating_sub(1) as u32,
    }
}

/// The length of line `line`, its CR LF left out: the last line's needs no text (what follows its
/// start), another's is read from the text (Windows 2000's MLLine reads the line's end: the
/// capture's err=0 for every line but the last).
pub(super) fn line_length(s: &State, line: u32) -> u32 {
    if !s.multiline() {
        return s.length;
    }
    let start = line_start(s, line);
    if line + 1 >= s.line_count() {
        return s.length - start;
    }
    let next = line_start(s, line + 1);
    with_text(s, |text| {
        let end = next as usize;
        if end >= 2 && text.get(end - 2) == Some(&CR) && text.get(end - 1) == Some(&LF) {
            next - 2 - start
        } else {
            next - start
        }
    })
    .unwrap_or(next - start)
}

/// The text a message's lParam names (WM_SETTEXT's, EM_REPLACESEL's, a CREATESTRUCT's name), in the
/// narrow form for `ansi`, handed to `f` wide; the empty text for none. None when its conversion
/// found no room.
pub(super) fn with_param_text<R>(
    lparam: usize,
    ansi: bool,
    f: impl FnOnce(&[u16]) -> R,
) -> Option<R> {
    if lparam == 0 {
        return Some(f(&[]));
    }
    if ansi {
        // SAFETY: the message's lParam as its sender hands it over: a NUL-terminated string,
        // narrow in this form.
        let text = unsafe { InStr::new(lparam as *const u8) };
        return crate::with_wide(text.bytes(), f);
    }
    // SAFETY: as above, wide in this form.
    let text = unsafe { InWStr::new(lparam as *const u16) }.units();
    if let Some(units) = text.aligned() {
        return Some(f(units));
    }
    let mut block = imports::HeapBlock::new(2 * text.len())?;
    let units = block.units_mut();
    text.copy_to(units);
    Some(f(&units[..text.len()]))
}

/// Run `f` on `units` as the style folds them (ES_UPPERCASE, ES_LOWERCASE), copied when it does;
/// none when the copy found no room.
pub(super) fn with_case<R>(style: u32, units: &[u16], f: impl FnOnce(&[u16]) -> R) -> Option<R> {
    let upper = match style & (ES_UPPERCASE | ES_LOWERCASE) {
        0 => return Some(f(units)),
        ES_LOWERCASE => false,
        _ => true,
    };
    let mut block = imports::HeapBlock::new(2 * units.len())?;
    let folded = block.units_mut();
    for (slot, &unit) in folded.iter_mut().zip(units) {
        *slot = rtl::cp1252::map_case(unit, upper);
    }
    Some(f(&folded[..units.len()]))
}

// --- The undo record -----------------------------------------------------------------------------

/// The undo record emptied.
pub(super) fn empty_undo(s: &mut State) {
    if s.deleted != 0 {
        imports::local_free(s.deleted);
    }
    s.deleted = 0;
    s.deleted_length = 0;
    s.deleted_at = 0;
    s.inserted_start = 0;
    s.inserted_end = 0;
}

/// The units of the undo record's text taken out.
pub(super) fn with_deleted<R>(s: &State, f: impl FnOnce(&[u16]) -> R) -> R {
    match fixed::<u16>(s.deleted) {
        Some(held) => {
            let units = held.as_slice();
            f(&units[..(s.deleted_length as usize).min(units.len())])
        }
        None => f(&[]),
    }
}

/// An operation recorded: at `start`, the text `taken` (a fixed block of `taken_length` units, now
/// the record's or freed) taken out and `put` units put in. Typing (`coalesce`) carries the record
/// on when it continues it: an insertion where the record's insertion ends, a deletion that ends
/// (Backspace) or starts (Delete) where the record's deletion is.
pub(super) fn record(
    s: &mut State,
    start: u32,
    taken: usize,
    taken_length: u32,
    put: u32,
    coalesce: bool,
) {
    let recorded_deletion = s.inserted_start == s.inserted_end && s.deleted_length != 0;
    if coalesce && s.can_undo() {
        if taken_length == 0
            && put != 0
            && s.inserted_end > s.inserted_start
            && start == s.inserted_end
        {
            s.inserted_end += put;
            return;
        }
        if put == 0 && taken_length != 0 && recorded_deletion {
            let before = start + taken_length == s.deleted_at;
            let after = start == s.deleted_at;
            if before || after {
                let joined = with_deleted(s, |old| {
                    with_deleted(
                        &State {
                            deleted: taken,
                            deleted_length: taken_length,
                            ..*s
                        },
                        |new| join(if before { (new, old) } else { (old, new) }),
                    )
                });
                if let Some(joined) = joined {
                    imports::local_free(taken);
                    imports::local_free(s.deleted);
                    s.deleted = joined;
                    s.deleted_length += taken_length;
                    if before {
                        s.deleted_at = start;
                        s.inserted_start = start;
                        s.inserted_end = start;
                    }
                    return;
                }
            }
        }
    }
    empty_undo(s);
    s.inserted_start = start;
    s.inserted_end = start + put;
    s.deleted = taken;
    s.deleted_length = taken_length;
    s.deleted_at = if taken_length != 0 { start } else { 0 };
}

/// A fixed block holding `first` then `second`; none when there is no room.
fn join((first, second): (&[u16], &[u16])) -> Option<usize> {
    let length = first.len() + second.len();
    let block = imports::local_alloc(LMEM_FIXED, 2 * length.max(1))?;
    let mut held = fixed::<u16>(block)?;
    let units = held.as_mut_slice();
    units[..first.len()].copy_from_slice(first);
    units[first.len()..length].copy_from_slice(second);
    Some(block)
}

/// [`line_length`] from the text already read (no lock of its own).
pub(super) fn line_length_in(s: &State, line: u32, text: &[u16]) -> u32 {
    if !s.multiline() {
        return s.length;
    }
    let start = line_start(s, line);
    if line + 1 >= s.line_count() {
        return s.length - start;
    }
    let next = line_start(s, line + 1) as usize;
    if next >= 2 && text.get(next - 2) == Some(&CR) && text.get(next - 1) == Some(&LF) {
        next as u32 - 2 - start
    } else {
        next as u32 - start
    }
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide;

    use super::*;

    /// Lines start after each CR LF; a lone CR or LF is text.
    #[test]
    fn lines_break_at_cr_lf() {
        let mut starts = [0u32; 8];
        assert_eq!(
            line_starts(&wide("one\r\ntwo two\r\n\r\nfour"), &mut starts),
            4
        );
        assert_eq!(&starts[..4], &[0, 5, 14, 16]);
        assert_eq!(line_starts(&wide("a\nb"), &mut starts), 1);
        assert_eq!(line_starts(&wide("one\rnew\r\ntwo"), &mut starts), 2);
        assert_eq!(line_starts(&wide("a\r\n"), &mut starts), 2);
        assert_eq!(starts[1], 3);
        assert_eq!(line_starts(&[], &mut starts), 1);
    }

    /// Typing carries the record on; a new insertion elsewhere starts another.
    #[test]
    fn typing_is_one_record() {
        let mut s = State::default();
        record(&mut s, 5, 0, 0, 1, true);
        record(&mut s, 6, 0, 0, 1, true);
        assert_eq!((s.inserted_start, s.inserted_end, s.deleted_at), (5, 7, 0));
        record(&mut s, 0, 0, 0, 1, true);
        assert_eq!((s.inserted_start, s.inserted_end), (0, 1));
        record(&mut s, 0, 0, 0, 3, false);
        assert_eq!((s.inserted_start, s.inserted_end), (0, 3));
    }
}
