//! A list box's state and its items' records, kept by window.

use rtl::pod::Pod;

use super::consts::{
    LBS_EXTENDEDSEL,
    LBS_HASSTRINGS,
    LBS_MULTICOLUMN,
    LBS_MULTIPLESEL,
    LBS_NODATA,
    LBS_NOTIFY,
    LBS_OWNERDRAWFIXED,
    LBS_OWNERDRAWVARIABLE,
    LBS_SORT,
};
use crate::imports::LocalFixed;

/// The cases logged in this process: a message, a style.
static LOGGED: rtl::stub::Logged<16> = rtl::stub::Logged::new();

/// The control's procedure, as its log lines name it.
const LISTBOX_PROC: rtl::stub::Entry = crate::stub::procedure("ListBoxWndProc");

/// [`State::flags`]: focused, holding the capture (tracking a press), drawing nothing
/// (WM_SETREDRAW FALSE, LBS_NOREDRAW), cutting itself to whole items, tracking a double click.
pub(super) const FOCUSED: u32 = 0x1;
pub(super) const CAPTURED: u32 = 0x2;
pub(super) const NO_REDRAW: u32 = 0x4;
pub(super) const SIZING: u32 = 0x8;
pub(super) const DOUBLE: u32 = 0x10;

/// A list box's state (Windows 2000's LBIV, F2K's layout).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct State {
    /// The items: a fixed local block of [`Item`] records, `count` of them used (0: none yet).
    pub(super) items: usize,
    /// WM_SETFONT's font (0: the System font).
    pub(super) font: usize,
    /// Where its notifications and owner-draw messages go: its parent (a combo box's list: the
    /// combo box).
    pub(super) owner: usize,
    pub(super) count: u32,
    /// The first item shown (a column's first in an LBS_MULTICOLUMN list box).
    pub(super) top: u32,
    /// A single-selection list box's selected item (-1: none).
    pub(super) selection: i32,
    /// The caret's item (the focus rectangle's), and LBS_EXTENDEDSEL's anchor (-1: none).
    pub(super) caret: i32,
    pub(super) anchor: i32,
    /// The items' height (one for all but in an LBS_OWNERDRAWVARIABLE list box).
    pub(super) item_height: u32,
    pub(super) flags: u32,
    /// The control's id, as its creation gave it (its notifications' when its window is gone).
    pub(super) id: u32,
    /// LBS_MULTICOLUMN's columns' width, LB_SETHORIZONTALEXTENT's extent.
    pub(super) column_width: u32,
    pub(super) extent: u32,
    /// The locale its strings sort and compare in (LB_SETLOCALE).
    pub(super) locale: u32,
    /// Its style at its creation: its kind ([`State::owner_draw`], [`State::multiple`]...).
    pub(super) style: u32,
}

// SAFETY: integers only, no padding: three words, then twelve 32-bit fields (an even count, ending
// on a word boundary).
unsafe impl Pod for State {}

/// The kinds of owner-draw list box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OwnerDraw {
    None,
    Fixed,
    Variable,
}

/// The kinds of selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Selection {
    Single,
    Multiple,
    Extended,
}

impl State {
    pub(super) fn owner_draw(&self) -> OwnerDraw {
        if self.style & LBS_OWNERDRAWVARIABLE != 0 && self.style & LBS_MULTICOLUMN == 0 {
            OwnerDraw::Variable
        } else if self.style & (LBS_OWNERDRAWFIXED | LBS_OWNERDRAWVARIABLE) != 0 {
            OwnerDraw::Fixed
        } else {
            OwnerDraw::None
        }
    }

    /// Whether its items are strings (else each a value).
    pub(super) fn has_strings(&self) -> bool {
        self.owner_draw() == OwnerDraw::None
            || (self.style & LBS_HASSTRINGS != 0 && self.style & LBS_NODATA == 0)
    }

    pub(super) fn no_data(&self) -> bool {
        self.style & LBS_NODATA != 0
    }

    pub(super) fn multiple(&self) -> Selection {
        if self.style & LBS_EXTENDEDSEL != 0 {
            Selection::Extended
        } else if self.style & LBS_MULTIPLESEL != 0 {
            Selection::Multiple
        } else {
            Selection::Single
        }
    }

    pub(super) fn single(&self) -> bool {
        self.multiple() == Selection::Single
    }

    pub(super) fn sorted(&self) -> bool {
        self.style & LBS_SORT != 0 && !self.no_data()
    }

    pub(super) fn notifies(&self) -> bool {
        self.style & LBS_NOTIFY != 0
    }

    pub(super) fn multicolumn(&self) -> bool {
        self.style & LBS_MULTICOLUMN != 0
    }

    pub(super) fn focused(&self) -> bool {
        self.flags & FOCUSED != 0
    }

    pub(super) fn height(&self) -> i32 {
        self.item_height.max(1) as i32
    }

    pub(super) fn column(&self) -> i32 {
        self.column_width.max(1) as i32
    }
}

/// An item (Windows 2000's LBItem, F2K's layout).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Item {
    /// Its text: a fixed local block of `length` units and a terminator (0: none, or empty).
    pub(super) text: usize,
    /// Its value: LB_SETITEMDATA's, or an owner-drawn list box's item itself.
    pub(super) data: usize,
    pub(super) length: u32,
    /// Its height in an LBS_OWNERDRAWVARIABLE list box.
    pub(super) height: u32,
    /// Whether it is selected in a multiple-selection list box.
    pub(super) selected: u32,
    pub(super) reserved: u32,
}

// SAFETY: integers only, with no padding: two words, then four 32-bit fields.
unsafe impl Pod for Item {}

/// The list boxes' state blocks, by window: the process's table (see the module notes).
pub(super) mod kept {
    use crate::records::Table;

    /// Each list box's record: its window, its state block.
    static LIST_BOXES: Table<2> = Table::new();

    /// The state block `block` kept for `window`; false when the heap has no room for its record.
    pub fn keep(window: usize, block: usize) -> bool {
        LIST_BOXES.with(|boxes| boxes.set([window, block]))
    }

    /// The state block of `window`.
    pub fn block(window: usize) -> Option<usize> {
        LIST_BOXES
            .with(|boxes| boxes.get(window))
            .map(|[_, block]| block)
    }

    /// The state block of `window`, no longer kept.
    pub fn forget(window: usize) -> Option<usize> {
        LIST_BOXES
            .with(|boxes| boxes.take(window))
            .map(|[_, block]| block)
    }
}

/// The fixed block `block` (the state, the items, an item's text) as values of `T`; none for 0.
pub(super) fn fixed<T: Pod>(block: usize) -> Option<LocalFixed<T>> {
    // SAFETY: the state block and the blocks it names are the list box's own fixed blocks, made
    // LMEM_ZEROINIT or written whole before being read, freed only once nothing names them; the
    // value is used and dropped within one step, which sends no message meanwhile, so no other
    // value names the block.
    unsafe { LocalFixed::new(block) }
}

/// The state of the list box `window`; none for a window with no state kept.
pub(super) fn load(window: usize) -> Option<State> {
    fixed::<State>(kept::block(window)?)?
        .as_slice()
        .first()
        .copied()
}

/// The state of the list box `window` written back.
pub(super) fn store(window: usize, state: &State) {
    if let Some(mut block) = kept::block(window).and_then(fixed::<State>) {
        if let Some(slot) = block.as_mut_slice().first_mut() {
            *slot = *state;
        }
    }
}

/// Whether `window` is a list box of this process's (a combo box's list too).
pub fn is_list_box(window: usize) -> bool {
    kept::block(window).is_some()
}

/// Whether the list box `window` holds strings, so a narrow caller's string messages reach it
/// converted (an owner-drawn list box's values are not strings).
pub fn holds_strings(window: usize) -> bool {
    load(window).is_some_and(|s| s.has_strings())
}

/// The list box `window`'s notifications sent to `owner` from now on: a combo box's list's.
pub fn set_owner(window: usize, owner: usize) {
    if let Some(mut s) = load(window) {
        s.owner = owner;
        store(window, &s);
    }
}

/// The window the list box `window`'s notifications go to (0 for none, or no list box).
pub fn owner_of(window: usize) -> usize {
    load(window).map_or(0, |s| s.owner)
}

/// A case the control does not serve, logged once for the message it came with.
pub(super) fn unserved(key: u32, what: &str, call: (usize, u32, u32, i32)) {
    crate::stub::message_once(&LOGGED, key, &LISTBOX_PROC, what, call);
}
