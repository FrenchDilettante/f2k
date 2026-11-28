//! The items' block, their text, and the string comparisons.

use rtl::edge::{InStr, InWStr, OutBuf};
use rtl::winerror::ERROR_NOT_ENOUGH_MEMORY;

use super::consts::{GROW, LB_ERR, NORM_IGNORECASE};
use super::state::{fixed, Item, State};
use crate::imports::{self, LMEM_FIXED, LMEM_MOVEABLE, LMEM_ZEROINIT};
use crate::procedure;

/// The item at `index`; none past the items.
pub(super) fn item(s: &State, index: u32) -> Option<Item> {
    if index >= s.count {
        return None;
    }
    fixed::<Item>(s.items)?
        .as_slice()
        .get(index as usize)
        .copied()
}

/// The item at `index` written.
pub(super) fn put_item(s: &State, index: u32, value: Item) {
    if index >= s.count {
        return;
    }
    if let Some(mut items) = fixed::<Item>(s.items) {
        if let Some(slot) = items.as_mut_slice().get_mut(index as usize) {
            *slot = value;
        }
    }
}

/// How many items the block holds.
pub(super) fn capacity(s: &State) -> usize {
    if s.items == 0 {
        0
    } else {
        imports::local_size(s.items) / core::mem::size_of::<Item>()
    }
}

/// The block grown to hold `more` items beyond the count; false (ERROR_NOT_ENOUGH_MEMORY) when it
/// cannot be.
pub(super) fn reserve(s: &mut State, more: usize) -> bool {
    let Some(wanted) = (s.count as usize).checked_add(more) else {
        imports::set_last_error(ERROR_NOT_ENOUGH_MEMORY);
        return false;
    };
    let room = capacity(s);
    if wanted <= room {
        return true;
    }
    let grown = wanted.max(room + room / 2).max(GROW);
    let Some(bytes) = grown
        .checked_mul(core::mem::size_of::<Item>())
        .filter(|&bytes| bytes <= i32::MAX as usize)
    else {
        imports::set_last_error(ERROR_NOT_ENOUGH_MEMORY);
        return false;
    };
    let block = if s.items == 0 {
        imports::local_alloc(LMEM_FIXED | LMEM_ZEROINIT, bytes)
    } else {
        imports::local_realloc(s.items, bytes, LMEM_MOVEABLE | LMEM_ZEROINIT)
    };
    match block {
        Some(block) => {
            s.items = block;
            true
        }
        None => {
            imports::set_last_error(ERROR_NOT_ENOUGH_MEMORY);
            false
        }
    }
}

/// `value` put in at `index` (at most the count), the items after it moved on; false for no room.
pub(super) fn insert_slot(s: &mut State, index: u32, value: Item) -> bool {
    if !reserve(s, 1) {
        return false;
    }
    let Some(mut items) = fixed::<Item>(s.items) else {
        return false;
    };
    let slots = items.as_mut_slice();
    let (at, end) = (index as usize, s.count as usize);
    slots.copy_within(at..end, at + 1);
    slots[at] = value;
    s.count += 1;
    true
}

/// The item at `index` taken out, the items after it moved back.
pub(super) fn remove_slot(s: &mut State, index: u32) -> Option<Item> {
    let taken = item(s, index)?;
    let mut items = fixed::<Item>(s.items)?;
    let slots = items.as_mut_slice();
    let (at, end) = (index as usize, s.count as usize);
    slots.copy_within(at + 1..end, at);
    slots[end - 1] = Item::default();
    s.count -= 1;
    Some(taken)
}

/// A fixed block holding `units` and a terminator (0 for an empty string); none for no room.
pub(super) fn keep_units(units: &[u16]) -> Option<usize> {
    if units.is_empty() {
        return Some(0);
    }
    let block = imports::local_alloc(LMEM_FIXED | LMEM_ZEROINIT, 2 * (units.len() + 1))?;
    let mut held = fixed::<u16>(block)?;
    held.as_mut_slice()[..units.len()].copy_from_slice(units);
    Some(block)
}

/// Run `f` on the item's text (empty for none).
pub(super) fn with_item_text<R>(value: &Item, f: impl FnOnce(&[u16]) -> R) -> R {
    match fixed::<u16>(value.text) {
        Some(units) => {
            let units = units.as_slice();
            f(&units[..(value.length as usize).min(units.len())])
        }
        None => f(&[]),
    }
}

/// The item's text block freed.
pub(super) fn free_item(value: &Item) {
    if value.text != 0 {
        imports::local_free(value.text);
    }
}

/// The string a message's lParam names (narrow for `ansi`) handed to `f` wide; none when its
/// conversion found no room.
pub(super) fn with_param_text<R>(
    lparam: i32,
    ansi: bool,
    f: impl FnOnce(&[u16]) -> R,
) -> Option<R> {
    if lparam == 0 {
        return Some(f(&[]));
    }
    if ansi {
        // SAFETY: the message's lParam as its sender hands it over: a NUL-terminated string,
        // narrow in this form.
        let text = unsafe { InStr::new(lparam as usize as *const u8) };
        return crate::with_wide(text.bytes(), f);
    }
    // SAFETY: as above, wide in this form.
    let text = unsafe { InWStr::new(lparam as usize as *const u16) }.units();
    if let Some(units) = text.aligned() {
        return Some(f(units));
    }
    let mut block = imports::HeapBlock::new(2 * text.len())?;
    let units = block.units_mut();
    text.copy_to(units);
    Some(f(&units[..text.len()]))
}

/// `units` written terminated into `buffer` (narrow for `ansi`), which LB_GETTEXTLEN sized: the
/// units (bytes) before the terminator.
pub(super) fn put_text(buffer: i32, ansi: bool, units: &[u16]) -> i32 {
    if buffer == 0 {
        return LB_ERR;
    }
    if ansi {
        let length = procedure::narrow_length(units);
        // SAFETY: LB_GETTEXT's lParam as its sender hands it over: a buffer that holds the item's
        // text and its terminator.
        let mut out = unsafe { OutBuf::new(buffer as usize as *mut u8, length + 1) };
        return procedure::put_narrow(&mut out, units) as i32;
    }
    // SAFETY: as above, wide in this form.
    let mut out = unsafe { OutBuf::new(buffer as usize as *mut u16, units.len() + 1) };
    out.put(units);
    out.set(units.len(), 0);
    units.len() as i32
}

/// Two strings' order as Windows 2000's list box compares them: CompareStringW over the shorter's
/// length, ignoring case, in the list box's locale; then by length.
pub(super) fn compare(locale: u32, a: &[u16], b: &[u16]) -> core::cmp::Ordering {
    use core::cmp::Ordering;
    let shorter = a.len().min(b.len());
    match imports::compare_string(locale, NORM_IGNORECASE, &a[..shorter], &b[..shorter]) {
        1 => Ordering::Less,
        3 => Ordering::Greater,
        _ => a.len().cmp(&b.len()),
    }
}

/// Whether `text` starts with `prefix` (ignoring case, in the list box's locale).
pub(super) fn starts_with(locale: u32, text: &[u16], prefix: &[u16]) -> bool {
    text.len() >= prefix.len()
        && imports::compare_string(locale, NORM_IGNORECASE, &text[..prefix.len()], prefix) == 2
}

/// Whether `text` is `whole` (ignoring case, in the list box's locale).
pub(super) fn equals(locale: u32, text: &[u16], whole: &[u16]) -> bool {
    imports::compare_string(locale, NORM_IGNORECASE, text, whole) == 2
}
