//! Adding, removing and finding items.

use rtl::winerror::ERROR_INVALID_INDEX;

use super::consts::{LBN_ERRSPACE, LB_ERR, LB_ERRSPACE};
use super::draw::invalidate_from;
use super::geometry::{most_top, update_scroll};
use super::items::{
    compare,
    equals,
    free_item,
    insert_slot,
    item,
    keep_units,
    put_item,
    remove_slot,
    starts_with,
    with_item_text,
};
use super::owner::{compare_items, delete_item_message, measure, notify};
use super::state::{fixed, load, store, Item, OwnerDraw, State};
use crate::imports;

/// Where LB_ADDSTRING puts `text` (`data` without strings) in a sorted list box: after the items
/// sorting before or equal to it.
fn sorted_place(window: usize, s: &State, text: &[u16], data: usize) -> u32 {
    let (mut low, mut high) = (0u32, s.count);
    while low < high {
        let middle = low + (high - low) / 2;
        let Some(value) = item(s, middle) else {
            break;
        };
        let order = if s.has_strings() {
            with_item_text(&value, |units| compare(s.locale, text, units))
        } else {
            compare_items(window, data, middle, value.data)
        };
        if order == core::cmp::Ordering::Less {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    low
}

/// An item put in at `index` (none: LB_ADDSTRING's place, sorted for LBS_SORT; -1: the end) from
/// lParam (`text` its string, wide): its index, LB_ERR (ERROR_INVALID_INDEX) past the end, or
/// LB_ERRSPACE (LBN_ERRSPACE sent) for no room. LBS_OWNERDRAWVARIABLE measures it.
pub(super) fn insert(window: usize, index: Option<i32>, text: &[u16], lparam: i32) -> i32 {
    let Some(s) = load(window) else {
        return LB_ERR;
    };
    if s.no_data() {
        return LB_ERR;
    }
    let data = if s.has_strings() {
        0
    } else {
        lparam as u32 as usize
    };
    let at = match index {
        None if s.sorted() => sorted_place(window, &s, text, data),
        None | Some(-1) => s.count,
        Some(at) if at < 0 || at as u32 > s.count => {
            imports::set_last_error(ERROR_INVALID_INDEX);
            return LB_ERR;
        }
        Some(at) => at as u32,
    };
    // WM_COMPAREITEM may have changed the items.
    let Some(mut fresh) = load(window) else {
        return LB_ERR;
    };
    let at = at.min(fresh.count);
    let Some(block) = (if fresh.has_strings() {
        keep_units(text)
    } else {
        Some(0)
    }) else {
        notify(window, LBN_ERRSPACE);
        return LB_ERRSPACE;
    };
    let value = Item {
        text: block,
        data,
        length: if fresh.has_strings() {
            text.len() as u32
        } else {
            0
        },
        height: fresh.item_height,
        ..Item::default()
    };
    let old_count = fresh.count;
    if !insert_slot(&mut fresh, at, value) {
        free_item(&value);
        notify(window, LBN_ERRSPACE);
        return LB_ERRSPACE;
    }
    if fresh.selection >= at as i32 {
        fresh.selection += 1;
    }
    if old_count > 0 && fresh.caret >= at as i32 {
        fresh.caret += 1;
    }
    if fresh.anchor >= at as i32 {
        fresh.anchor += 1;
    }
    store(window, &fresh);
    let s = fresh;
    if s.owner_draw() == OwnerDraw::Variable {
        let given = if s.has_strings() {
            lparam as u32 as usize
        } else {
            data
        };
        let height = measure(window, at, given);
        if let Some(s) = load(window) {
            if let Some(mut value) = item(&s, at) {
                value.height = height;
                put_item(&s, at, value);
            }
        }
    }
    invalidate_from(window, at);
    update_scroll(window);
    at as i32
}

/// The item `index` removed (WM_DELETEITEM first): the items left, or LB_ERR (ERROR_INVALID_INDEX).
pub(super) fn delete(window: usize, index: u32) -> i32 {
    let Some(s) = load(window) else {
        return LB_ERR;
    };
    let Some(value) = item(&s, index) else {
        imports::set_last_error(ERROR_INVALID_INDEX);
        return LB_ERR;
    };
    if !s.no_data() {
        delete_item_message(window, index, value.data);
    }
    let Some(mut s) = load(window) else {
        return LB_ERR;
    };
    if index >= s.count {
        return s.count as i32;
    }
    let Some(taken) = remove_slot(&mut s, index) else {
        return LB_ERR;
    };
    free_item(&taken);
    let at = index as i32;
    if s.selection == at {
        s.selection = -1;
    } else if s.selection > at {
        s.selection -= 1;
    }
    if s.caret > at || (s.caret == at && s.caret >= s.count as i32) {
        s.caret = (s.caret - 1).max(0);
    }
    if s.anchor > at {
        s.anchor -= 1;
    } else if s.anchor == at {
        s.anchor = -1;
    }
    s.top = s.top.min(most_top(window, &s));
    store(window, &s);
    invalidate_from(window, index.min(s.top));
    update_scroll(window);
    s.count as i32
}

/// Every item removed (owner-drawn: WM_DELETEITEM for each, the last first), the selection, the
/// caret and the top index reset.
pub(super) fn remove_all(window: usize) {
    let Some(s) = load(window) else {
        return;
    };
    if s.owner_draw() != OwnerDraw::None && !s.no_data() {
        let mut index = s.count;
        while index > 0 {
            index -= 1;
            let Some(s) = load(window) else {
                return;
            };
            if let Some(value) = item(&s, index) {
                delete_item_message(window, index, value.data);
            }
        }
    }
    let Some(mut s) = load(window) else {
        return;
    };
    for index in 0..s.count {
        if let Some(value) = item(&s, index) {
            free_item(&value);
        }
    }
    if let Some(mut items) = fixed::<Item>(s.items) {
        items.as_mut_slice().fill(Item::default());
    }
    s.count = 0;
    s.top = 0;
    s.selection = -1;
    s.caret = 0;
    s.anchor = -1;
    store(window, &s);
}

/// The first item after `start` (-1 or past the items: from the first), round the end, that
/// `matches`: its index, or LB_ERR.
fn find_from(s: &State, start: i32, mut matches: impl FnMut(u32, &Item) -> bool) -> i32 {
    if s.count == 0 {
        return LB_ERR;
    }
    let first = if start < 0 || start as u32 >= s.count {
        0
    } else {
        (start as u32 + 1) % s.count
    };
    for step in 0..s.count {
        let index = (first + step) % s.count;
        if let Some(value) = item(s, index) {
            if matches(index, &value) {
                return index as i32;
            }
        }
    }
    LB_ERR
}

/// LB_FINDSTRING and (`exact`) LB_FINDSTRINGEXACT: the item whose text starts with (is) `text`;
/// without strings, whose value is lParam.
pub(super) fn find(window: usize, start: i32, text: &[u16], lparam: i32, exact: bool) -> i32 {
    let Some(s) = load(window) else {
        return LB_ERR;
    };
    if !s.has_strings() {
        let wanted = lparam as u32 as usize;
        return find_from(&s, start, |_, value| value.data == wanted);
    }
    find_from(&s, start, |_, value| {
        with_item_text(value, |units| {
            if exact {
                equals(s.locale, units, text)
            } else {
                starts_with(s.locale, units, text)
            }
        })
    })
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide;

    use super::*;
    use crate::imports::{LMEM_FIXED, LMEM_ZEROINIT};
    use crate::listbox::consts::LBS_SORT;
    use crate::listbox::lifecycle::destroy;
    use crate::listbox::state::{kept, NO_REDRAW};

    /// A list box's state of `style` with no window behind it (the items' handling needs none).
    fn list_with(window: usize, style: u32) {
        let block = imports::local_alloc(LMEM_FIXED | LMEM_ZEROINIT, core::mem::size_of::<State>())
            .unwrap();
        assert!(kept::keep(window, block));
        store(
            window,
            &State {
                selection: -1,
                anchor: -1,
                item_height: 16,
                flags: NO_REDRAW,
                locale: 0x0409,
                style,
                ..State::default()
            },
        );
    }

    fn texts(window: usize) -> std::vec::Vec<std::string::String> {
        let s = load(window).unwrap();
        (0..s.count)
            .map(|index| {
                with_item_text(&item(&s, index).unwrap(), |units| {
                    std::string::String::from_utf16(units).unwrap()
                })
            })
            .collect()
    }

    /// LBS_SORT puts LB_ADDSTRING's strings in order (ignoring case), LB_INSERTSTRING where it is
    /// told; an index past the end is refused.
    #[test]
    fn sorted_strings_go_in_order() {
        let window = 0x7_1010;
        list_with(window, LBS_SORT);
        for (text, at) in [
            ("pear", 0),
            ("apple", 0),
            ("Banana", 1),
            ("cherry", 2),
            ("apricot", 1),
        ] {
            assert_eq!(insert(window, None, &wide(text), 0), at, "{text}");
        }
        assert_eq!(insert(window, Some(0), &wide("zebra"), 0), 0);
        assert_eq!(insert(window, Some(-1), &wide("aardvark"), 0), 6);
        assert_eq!(insert(window, Some(9), &wide("fig"), 0), LB_ERR);
        assert_eq!(
            texts(window),
            ["zebra", "apple", "apricot", "Banana", "cherry", "pear", "aardvark"]
        );
        destroy(window);
    }

    /// LB_FINDSTRING searches from the item after its start, round the end, by prefix; the exact
    /// form matches whole strings.
    #[test]
    fn finding_wraps_round_the_end() {
        let window = 0x7_1020;
        list_with(window, 0);
        for text in ["pear", "cherry", "apple", "banana", "Blueberry"] {
            insert(window, None, &wide(text), 0);
        }
        assert_eq!(find(window, -1, &wide("b"), 0, false), 3);
        assert_eq!(find(window, 3, &wide("b"), 0, false), 4);
        assert_eq!(find(window, 4, &wide("b"), 0, false), 3);
        assert_eq!(find(window, -1, &wide("APP"), 0, false), 2);
        assert_eq!(find(window, -1, &wide("kiwi"), 0, false), LB_ERR);
        assert_eq!(find(window, -1, &wide("BANANA"), 0, true), 3);
        assert_eq!(find(window, -1, &wide("ban"), 0, true), LB_ERR);
        destroy(window);
    }

    /// Deleting an item moves the selection and the caret after it back.
    #[test]
    fn deleting_moves_the_selection_back() {
        let window = 0x7_1030;
        list_with(window, 0);
        for text in ["a", "b", "c"] {
            insert(window, None, &wide(text), 0);
        }
        let mut s = load(window).unwrap();
        s.selection = 2;
        s.caret = 2;
        store(window, &s);
        assert_eq!(delete(window, 0), 2);
        let s = load(window).unwrap();
        assert_eq!((s.selection, s.caret), (1, 1));
        assert_eq!(delete(window, 5), LB_ERR);
        assert_eq!(texts(window), ["b", "c"]);
        destroy(window);
    }
}
