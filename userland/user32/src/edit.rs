//! The Edit control: the class user32 registers in every process
//! ([`crate::class::register_system_classes`]), its procedure here in its two forms
//! ([`edit_proc_w`], [`edit_proc_a`]), as Windows 2000's user32 runs it, single-line and
//! ES_MULTILINE.
//!
//! An edit's state is a fixed local block of its own ([`State`], Windows 2000's PED), found by its
//! window in a table of the process's that grows with its edits ([`kept`], over
//! [`crate::records`]): F2K's window manager can free a window before its WM_NCDESTROY reaches the
//! procedure (another thread's), so the window's extra bytes cannot name it then. Its text is
//! a movable local block of UTF-16 units (Windows 2000's hText; an ANSI edit's text is kept wide
//! too, converted where a narrow message reads or writes it), locked for each step that reads it;
//! as kernel32's LocalUnlock leaves the last error NO_ERROR when the last lock goes, each such step
//! leaves it so, as Windows 2000's do (the editctl capture's err=0 after a text was read or
//! written). A multiline edit keeps its lines' starts in a fixed block, rebuilt with each change of
//! the text; a line ends at CR LF (a lone CR or LF is text). Its undo record (the text an operation
//! put in, and the text it took out, kept in a fixed block) is undone by EM_UNDO, which records
//! its own undoing: a second EM_UNDO redoes.
//!
//! As the editctl capture shows Windows 2000's:
//!
//! - WS_BORDER becomes WS_EX_CLIENTEDGE at WM_NCCREATE (the style read back has no WS_BORDER);
//!   WM_GETDLGCODE is DLGC_WANTCHARS | DLGC_HASSETSEL | DLGC_WANTARROWS, DLGC_WANTALLKEYS added for
//!   a multiline edit; the text limit is 30000 units, EM_LIMITTEXT(0) 0x7FFFFFFE for a single-line
//!   edit and 0xFFFFFFFF for a multiline one;
//! - WM_SETTEXT replaces the text whatever the limit, empties the undo record and the modify flag,
//!   and notifies EN_UPDATE then EN_CHANGE for a single-line edit (an empty or unchanged text too),
//!   nothing for a multiline one; creation sets a nonempty title the same way;
//! - EM_SETSEL orders its ends, takes -1 for the end as the text's end and -1 for the start as no
//!   selection (at the caret), clamps both to the text, and puts the caret at its end argument;
//!   EM_GETSEL answers both ends in one word and through its two pointers;
//! - EM_REPLACESEL puts its text in place of the selection, the caret after it, cut to the limit
//!   (EN_MAXTEXT first, then EN_UPDATE and EN_CHANGE if anything changed); its undo flag FALSE
//!   empties the undo record; it works on a read-only edit;
//! - typing (WM_CHAR) inserts a character in place of the selection, EN_UPDATE then EN_CHANGE for
//!   each; one past the limit is refused with EN_MAXTEXT; Enter puts CR LF in a multiline edit (two
//!   units against the limit); Backspace takes the selection or the character before the caret; a
//!   read-only edit takes nothing; ES_NUMBER takes digits alone; ES_UPPERCASE and ES_LOWERCASE fold
//!   typed text, WM_SETTEXT's and EM_REPLACESEL's (the style read at each);
//! - EM_UNDO takes out what the record put in and puts back what it took out, selecting what it put
//!   back (an insertion undone leaves the selection at 0: its record holds no deletion); a
//!   single-line edit answers TRUE whether or not there was anything to undo; consecutive typing is
//!   one record;
//! - EM_GETLINE copies a line with no terminator, a single-line edit's with one when there is room,
//!   and answers 0 with ERROR_INVALID_PARAMETER for a line past the last, as EM_LINEINDEX answers
//!   -1; EM_LINELENGTH(-1) is the length of the caret's line less the selection's part of it, or
//!   for a selection over several lines what its first and last lines hold outside it;
//! - a multiline edit IsDialogMessage asked WM_GETDLGCODE of is in a dialog: without ES_WANTRETURN
//!   its Enter gives the dialog's default button the focus (WM_NEXTDLGCTL) and the key, and a typed
//!   CR is ignored (WM_CHAR answers 1);
//! - a multiline edit without ES_AUTOVSCROLL takes no more lines than it shows whole: a change past
//!   them is undone (EN_UPDATE, EN_CHANGE, then EN_MAXTEXT) and the undo record emptied;
//!   WM_SETTEXT's text is taken whole;
//! - EM_SETMARGINS sets the margins its flags name (EC_USEFONTINFO: the system font's, none),
//!   answering 0; EM_LINESCROLL and EM_SCROLL scroll a multiline edit's lines, its first line shown
//!   kept from 0 to the one that shows the last line at the bottom (a page is the lines shown less
//!   one), EM_SCROLL answering TRUE in the high word and the lines moved in the low; a single-line
//!   edit answers 0 to both;
//! - EM_SETPASSWORDCHAR sets ES_PASSWORD with a character and clears it with 0, a multiline edit's
//!   too (which shows its text as it is); EM_GETPASSWORDCHAR answers the character unconverted;
//! - EM_GETHANDLE answers 0 for a single-line edit; an ANSI edit's (one whose procedure is the
//!   narrow one) is a block of its own holding the text narrow, written anew at each EM_GETHANDLE
//!   (what is written into it is not read back).
//!
//! The caret is the thread's ([`crate::caret`]): made at WM_SETFOCUS (a border's width, a line's
//! height) and shown, destroyed at WM_KILLFOCUS, then EN_SETFOCUS or EN_KILLFOCUS. Each change of
//! the text or the selection hides it, moves it (when the edit has the focus), redraws the control
//! and shows it again: an edit without the focus calls HideCaret and ShowCaret for nothing, which
//! fail (ERROR_ACCESS_DENIED) when the thread has no caret, as the capture's err=5 shows Windows
//! 2000's do. WM_SETTEXT moves no caret of an edit without the focus.
//!
//! The control paints in WM_PAINT: its background with the brush its parent's WM_CTLCOLOREDIT
//! answers (WM_CTLCOLORSTATIC for a read-only or disabled edit), its text in its font (WM_SETFONT;
//! the system font without one) from a one-pixel margin, ES_RIGHT and ES_CENTER lines aligned, the
//! selection in COLOR_HIGHLIGHT and COLOR_HIGHLIGHTTEXT while the edit has the focus (or
//! ES_NOHIDESEL), ES_PASSWORD's text as its password character, disabled text in COLOR_GRAYTEXT.
//! A line longer than the edit scrolls sideways to keep the caret in view (ES_AUTOHSCROLL), a
//! multiline edit's lines up and down; a single-line edit without ES_AUTOHSCROLL takes no more text
//! than its width shows (EN_MAXTEXT).
//!
//! The arrows, Home and End move the caret (Shift extends the selection, Ctrl moves by words and to
//! the text's ends), Delete takes the selection or the character after the caret; Ctrl+Z undoes;
//! WM_CUT, WM_COPY and WM_PASTE (Ctrl+X, Ctrl+C, Ctrl+V, Shift+Delete, Ctrl+Insert, Shift+Insert)
//! go through the clipboard's CF_UNICODETEXT. The mouse places the caret, drags and double-clicks
//! selections, and turns a multiline edit's lines with the wheel ([`mouse`]). What is not served
//! logs through the debug port and answers 0: the scroll bars (WS_HSCROLL, WS_VSCROLL), a multiline
//! edit's word wrap (one without ES_AUTOHSCROLL), EM_LINESCROLL's sideways scroll, the EM_ messages
//! not listed here, IME.

use core::ffi::CStr;

use rtl::pod::Pod;

use crate::imports::{self, LocalFixed};

mod change;
mod clip;
mod draw;
mod keys;
mod messages;
mod mouse;
#[cfg(test)]
mod testkit;
mod text;
mod view;
mod wndproc;

/// The edit messages (winuser.h's EM_*).
pub const EM_GETSEL: u32 = 0x00B0;
pub const EM_SETSEL: u32 = 0x00B1;
pub const EM_GETRECT: u32 = 0x00B2;
pub const EM_SCROLL: u32 = 0x00B5;
pub const EM_LINESCROLL: u32 = 0x00B6;
pub const EM_SCROLLCARET: u32 = 0x00B7;
pub const EM_GETMODIFY: u32 = 0x00B8;
pub const EM_SETMODIFY: u32 = 0x00B9;
pub const EM_GETLINECOUNT: u32 = 0x00BA;
pub const EM_LINEINDEX: u32 = 0x00BB;
pub const EM_GETHANDLE: u32 = 0x00BD;
pub const EM_LINELENGTH: u32 = 0x00C1;
pub const EM_REPLACESEL: u32 = 0x00C2;
pub const EM_GETLINE: u32 = 0x00C4;
pub const EM_LIMITTEXT: u32 = 0x00C5;
pub const EM_CANUNDO: u32 = 0x00C6;
pub const EM_UNDO: u32 = 0x00C7;
pub const EM_LINEFROMCHAR: u32 = 0x00C9;
pub const EM_SETPASSWORDCHAR: u32 = 0x00CC;
pub const EM_EMPTYUNDOBUFFER: u32 = 0x00CD;
pub const EM_GETFIRSTVISIBLELINE: u32 = 0x00CE;
pub const EM_SETREADONLY: u32 = 0x00CF;
pub const EM_GETPASSWORDCHAR: u32 = 0x00D2;
pub const EM_SETMARGINS: u32 = 0x00D3;
pub const EM_GETMARGINS: u32 = 0x00D4;
pub const EM_GETLIMITTEXT: u32 = 0x00D5;
pub const EM_POSFROMCHAR: u32 = 0x00D6;
pub const EM_CHARFROMPOS: u32 = 0x00D7;
/// The edit messages' range, EM_GETSEL to EM_GETIMESTATUS: one not served is logged.
const EM_FIRST: u32 = 0x00B0;
const EM_LAST: u32 = 0x00DA;

/// The edit styles (winuser.h's ES_*).
pub const ES_LEFT: u32 = 0x0000;
pub const ES_CENTER: u32 = 0x0001;
pub const ES_RIGHT: u32 = 0x0002;
pub const ES_MULTILINE: u32 = 0x0004;
pub const ES_UPPERCASE: u32 = 0x0008;
pub const ES_LOWERCASE: u32 = 0x0010;
pub const ES_PASSWORD: u32 = 0x0020;
pub const ES_AUTOVSCROLL: u32 = 0x0040;
pub const ES_AUTOHSCROLL: u32 = 0x0080;
pub const ES_NOHIDESEL: u32 = 0x0100;
pub const ES_READONLY: u32 = 0x0800;
pub const ES_WANTRETURN: u32 = 0x1000;
pub const ES_NUMBER: u32 = 0x2000;
const ES_ALIGN: u32 = ES_CENTER | ES_RIGHT;

/// The edit notifications (winuser.h's EN_*), WM_COMMAND's code to the parent.
pub const EN_SETFOCUS: u32 = 0x0100;
pub const EN_KILLFOCUS: u32 = 0x0200;
pub const EN_CHANGE: u32 = 0x0300;
pub const EN_UPDATE: u32 = 0x0400;
pub const EN_ERRSPACE: u32 = 0x0500;
pub const EN_MAXTEXT: u32 = 0x0501;

/// EM_SETMARGINS's flags (winuser.h's EC_*).
const EC_LEFTMARGIN: u32 = 0x1;
const EC_RIGHTMARGIN: u32 = 0x2;

/// EM_SCROLL's commands (winuser.h's SB_*).
const SB_LINEUP: u32 = 0;
const SB_LINEDOWN: u32 = 1;
const SB_PAGEUP: u32 = 2;
const SB_PAGEDOWN: u32 = 3;

/// The text limit an edit starts with, and EM_LIMITTEXT(0)'s for each kind (the capture's).
const DEFAULT_LIMIT: u32 = 30000;
const SINGLE_MOST: u32 = 0x7FFF_FFFE;
const MULTI_MOST: u32 = 0xFFFF_FFFF;

/// The units the text block grows by beyond what a change needs.
const GROW: usize = 32;

/// The character ES_PASSWORD shows in place of each of the text's.
const PASSWORD_CHAR: u32 = 0x2A;

/// The margin, in pixels, between the client area's edges and the text.
const MARGIN: i32 = 1;

const CR: u16 = 0x0D;
const LF: u16 = 0x0A;
const TAB: u16 = 0x09;
const SPACE: u16 = 0x20;

/// The clipboard's Unicode text format, and the global memory it is handed in.
const GMEM_MOVEABLE: u32 = 0x0002;

/// SetWindowPos's flags for a frame change alone.
const SWP_FRAME_ONLY: u32 = 0x0001 | 0x0002 | 0x0004 | 0x0010 | 0x0020;

// --- The state -----------------------------------------------------------------------------------

/// [`State::flags`]: the edit is multiline (its style at creation), has the focus, was modified,
/// is in a dialog (IsDialogMessage asked its WM_GETDLGCODE).
const MULTILINE: u32 = 0x1;
const FOCUSED: u32 = 0x2;
const MODIFIED: u32 = 0x4;
const IN_DIALOG: u32 = 0x8;
/// The left button went down on the edit and holds the capture ([`mouse`]); the press was a
/// double-click's, selecting by words; the auto-scroll timer runs.
const MOUSE_DOWN: u32 = 0x10;
const WORDS: u32 = 0x20;
const SCROLLING: u32 = 0x40;

/// An edit's state (Windows 2000's PED, F2K's layout).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct State {
    /// The text: a movable local block of UTF-16 units, `length` of them used.
    text: usize,
    /// A multiline edit's line starts: a fixed local block of u32, `lines` of them used.
    starts: usize,
    /// The undo record's text taken out: a fixed local block of `deleted_length` units (0: none).
    deleted: usize,
    /// WM_SETFONT's font (0: the system font).
    font: usize,
    /// An ANSI edit's EM_GETHANDLE block: a movable local block of its text narrow (0: none yet).
    narrow: usize,
    length: u32,
    lines: u32,
    /// The selection, and the end of it the caret is at.
    sel_min: u32,
    sel_max: u32,
    caret: u32,
    limit: u32,
    flags: u32,
    /// The character ES_PASSWORD shows (0: the text as it is); a multiline edit keeps one but
    /// shows its text.
    password: u32,
    /// EM_SETMARGINS's margins, in pixels.
    left_margin: u32,
    right_margin: u32,
    /// How far the lines are scrolled sideways, in pixels, and the first line shown.
    scroll_x: i32,
    top_line: u32,
    /// The undo record: what it put in (`inserted_start` to `inserted_end`), and where what it
    /// took out was (`deleted_at`; 0 when it took nothing out).
    inserted_start: u32,
    inserted_end: u32,
    deleted_at: u32,
    deleted_length: u32,
    /// A double-click's word, which a drag by words keeps selected (Windows 2000's ichStartMinSel
    /// and ichStartMaxSel).
    word_min: u32,
    word_max: u32,
    /// The press's last point (a mouse message's lParam), which the auto-scroll timer moves to
    /// again; the wheel's turn not yet a notch (Windows 2000's gcWheelDelta), toward the user
    /// positive.
    mouse: u32,
    wheel_rest: i32,
}

// SAFETY: integers only, with no padding: the five words first, then twenty 32-bit fields (an even
// count, which ends at a word's boundary).
unsafe impl Pod for State {}

impl State {
    fn multiline(&self) -> bool {
        self.flags & MULTILINE != 0
    }

    fn focused(&self) -> bool {
        self.flags & FOCUSED != 0
    }

    /// The character the text shows as (0: itself).
    fn mask(&self) -> u32 {
        if self.multiline() {
            0
        } else {
            self.password
        }
    }

    fn can_undo(&self) -> bool {
        self.inserted_start != self.inserted_end || self.deleted_length != 0
    }

    /// The lines it has.
    fn line_count(&self) -> u32 {
        if self.multiline() {
            self.lines.max(1)
        } else {
            1
        }
    }
}

/// The edits' state blocks, by window: the process's table (see the module notes).
mod kept {
    use crate::records::Table;

    /// Each edit's record: its window, its state block.
    static EDITS: Table<2> = Table::new();

    /// The state block `block` kept for `window`; false when the heap has no room for its record.
    pub fn keep(window: usize, block: usize) -> bool {
        EDITS.with(|edits| edits.set([window, block]))
    }

    /// The state block of `window`.
    pub fn block(window: usize) -> Option<usize> {
        EDITS
            .with(|edits| edits.get(window))
            .map(|[_, block]| block)
    }

    /// The state block of `window`, no longer kept.
    pub fn forget(window: usize) -> Option<usize> {
        EDITS
            .with(|edits| edits.take(window))
            .map(|[_, block]| block)
    }

    /// How many edits the process keeps state for.
    #[cfg(test)]
    pub fn count() -> usize {
        EDITS.with(|edits| edits.len())
    }
}

/// The fixed block `block` (one of an edit's: its state, its line starts, its undo text) as values
/// of `T`; none for no block.
fn fixed<T: Pod>(block: usize) -> Option<LocalFixed<T>> {
    // SAFETY: the blocks an edit's state names, and the state block its window's record names, are
    // its own fixed blocks, made LMEM_ZEROINIT or written whole before they are read, freed only
    // once nothing names them; the value returned is read or written and dropped within one step of
    // the edit's, which sends no message meanwhile, so no other value names the block.
    unsafe { LocalFixed::new(block) }
}

/// The state of the edit `window`; none for a window this procedure keeps none for.
fn load(window: usize) -> Option<State> {
    fixed::<State>(kept::block(window)?)?
        .as_slice()
        .first()
        .copied()
}

/// The state of the edit `window` written back.
fn store(window: usize, state: &State) {
    if let Some(mut block) = kept::block(window).and_then(fixed::<State>) {
        if let Some(slot) = block.as_mut_slice().first_mut() {
            *slot = *state;
        }
    }
}

/// A line to the debug port for a path the control does not serve (as the stub routine's lines,
/// with no export to name).
fn unsupported(what: &CStr) {
    imports::debug_print(what);
}

/// EditWndProcW: the Edit class's procedure for a wide message.
pub extern "system" fn edit_proc_w(window: usize, message: u32, wparam: u32, lparam: i32) -> i32 {
    wndproc::edit_control(window, message, wparam, lparam, false)
}

/// EditWndProcA: the Edit class's procedure for a narrow message.
pub extern "system" fn edit_proc_a(window: usize, message: u32, wparam: u32, lparam: i32) -> i32 {
    wndproc::edit_control(window, message, wparam, lparam, true)
}
