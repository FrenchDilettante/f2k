//! Changes of the text: the selection replaced (cut to the limit and, without ES_AUTOHSCROLL, to
//! the width), WM_SETTEXT, deletions, EM_UNDO, and the notifications each sends.

use super::text::{
    empty_text,
    empty_undo,
    keep_units,
    record,
    splice,
    with_case,
    with_deleted,
    with_text,
};
use super::view::{invalidate, notify, style, update_view, visible_lines, Layout, Measure};
use super::{
    load,
    store,
    State,
    CR,
    EN_CHANGE,
    EN_ERRSPACE,
    EN_MAXTEXT,
    EN_UPDATE,
    ES_AUTOHSCROLL,
    ES_AUTOVSCROLL,
    LF,
    MODIFIED,
};
use crate::imports;

/// The notifications of a change, sent once the state is stored: EN_MAXTEXT when it was cut, then
/// (when anything changed) EN_UPDATE, the view brought up to date, EN_CHANGE.
pub(super) fn changed(window: usize, change: Change) {
    if change.cut {
        notify(window, EN_MAXTEXT);
    }
    if change.done {
        notify(window, EN_UPDATE);
        update_view(window);
        notify(window, EN_CHANGE);
    }
    if change.refused {
        notify(window, EN_MAXTEXT);
    }
}

/// What a change did: whether it was cut short (EN_MAXTEXT), whether it changed the text, whether
/// it was undone for taking more lines than show (EN_MAXTEXT after EN_CHANGE).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Change {
    pub(super) cut: bool,
    pub(super) done: bool,
    pub(super) refused: bool,
}

/// How many of `new`'s units fit in place of `taken` units of a text `length` long under `limit`
/// (a CR LF kept whole).
fn fitting(new: &[u16], length: u32, taken: u32, limit: u32) -> usize {
    let base = length - taken;
    let room = limit.saturating_sub(base) as usize;
    let mut fit = new.len().min(room);
    if fit < new.len() && fit > 0 && new[fit - 1] == CR && new[fit] == LF {
        fit -= 1;
    }
    fit
}

/// The selection replaced by `new`, cut to the limit (and, for a single-line edit without
/// ES_AUTOHSCROLL, to its width), recorded for EM_UNDO when `undoable` (`coalesce`: typing) and
/// the record emptied otherwise, the caret after what went in, the edit modified.
pub(super) fn replace(
    window: usize,
    s: &mut State,
    new: &[u16],
    undoable: bool,
    coalesce: bool,
) -> Change {
    let (start, end) = (s.sel_min, s.sel_max);
    let mut fit = fitting(new, s.length, end - start, s.limit);
    if !s.multiline() && style(window) & ES_AUTOHSCROLL == 0 && fit > 0 {
        fit = fitting_width(window, s, start, end, &new[..fit]);
    }
    let cut = fit < new.len();
    if start == end && fit == 0 {
        return Change {
            cut,
            ..Change::default()
        };
    }
    let taken = if end > start {
        match with_text(s, |text| keep_units(&text[start as usize..end as usize])).flatten() {
            Some(block) => block,
            None => {
                return Change {
                    cut,
                    ..Change::default()
                }
            }
        }
    } else {
        0
    };
    if !splice(s, start, end, &new[..fit]) {
        if taken != 0 {
            imports::local_free(taken);
        }
        notify(window, EN_ERRSPACE);
        return Change {
            cut,
            ..Change::default()
        };
    }
    if fit > 0
        && s.multiline()
        && style(window) & ES_AUTOVSCROLL == 0
        && visible_lines(window, s).is_some_and(|shown| s.line_count() > shown)
    {
        // Without ES_AUTOVSCROLL an insertion leaves no more lines than show: the change undone,
        // the undo record emptied.
        let held = State {
            deleted: taken,
            deleted_length: end - start,
            ..*s
        };
        with_deleted(&held, |old| splice(s, start, start + fit as u32, old));
        if taken != 0 {
            imports::local_free(taken);
        }
        empty_undo(s);
        return Change {
            cut,
            done: true,
            refused: true,
        };
    }
    if undoable {
        record(s, start, taken, end - start, fit as u32, coalesce);
    } else {
        if taken != 0 {
            imports::local_free(taken);
        }
        empty_undo(s);
    }
    let at = start + fit as u32;
    s.sel_min = at;
    s.sel_max = at;
    s.caret = at;
    s.flags |= MODIFIED;
    Change {
        cut,
        done: true,
        refused: false,
    }
}

/// How many of `new`'s units fit the single-line edit's width in place of its text from `start` to
/// `end`.
fn fitting_width(window: usize, s: &State, start: u32, end: u32, new: &[u16]) -> usize {
    let Some(measure) = Measure::new(window, s.font) else {
        return new.len();
    };
    let room = Layout::of(window, s, &measure).width();
    let kept = with_text(s, |text| {
        measure.width(s, &text[..start as usize]) + measure.width(s, &text[end as usize..])
    })
    .unwrap_or(0);
    let mut fit = new.len();
    while fit > 0 && kept + measure.width(s, &new[..fit]) > room {
        fit -= 1;
    }
    fit
}

/// The edit's text set (WM_SETTEXT, the creation's title): `units`, folded as the style asks, in
/// place of the whole text, the undo record and the modify flag emptied, the selection at 0;
/// EN_UPDATE and EN_CHANGE for a single-line edit. TRUE; FALSE (EN_ERRSPACE) when there is no
/// room for it.
pub(super) fn set_text(window: usize, units: &[u16]) -> bool {
    let Some(mut s) = load(window) else {
        return false;
    };
    let style = style(window);
    empty_text(&mut s);
    empty_undo(&mut s);
    s.flags &= !MODIFIED;
    s.sel_min = 0;
    s.sel_max = 0;
    s.caret = 0;
    s.scroll_x = 0;
    s.top_line = 0;
    let set = units.is_empty()
        || with_case(style, units, |units| splice(&mut s, 0, 0, units)).unwrap_or(false);
    store(window, &s);
    if !set {
        notify(window, EN_ERRSPACE);
        return false;
    }
    if !s.multiline() {
        notify(window, EN_UPDATE);
    }
    if s.focused() {
        update_view(window);
    } else {
        invalidate(window);
    }
    if !s.multiline() {
        notify(window, EN_CHANGE);
    }
    true
}

/// EM_REPLACESEL (and a paste): `units`, folded as the style asks, in place of the selection.
pub(super) fn replace_selection(window: usize, units: &[u16], undoable: bool) {
    let Some(mut s) = load(window) else {
        return;
    };
    let style = style(window);
    let change = with_case(style, units, |units| {
        replace(window, &mut s, units, undoable, false)
    })
    .unwrap_or_default();
    store(window, &s);
    changed(window, change);
}

/// The units from `start` to `end` taken out (Backspace, Delete, WM_CLEAR, WM_CUT), recorded
/// (`coalesce`: a key's).
pub(super) fn delete(window: usize, start: u32, end: u32, coalesce: bool) {
    let Some(mut s) = load(window) else {
        return;
    };
    if start >= end {
        return;
    }
    s.sel_min = start;
    s.sel_max = end;
    let change = replace(window, &mut s, &[], true, coalesce);
    store(window, &s);
    changed(window, change);
}

/// EM_UNDO and WM_UNDO: the record undone (see the module notes), what it put back selected;
/// TRUE for a single-line edit, whether a multiline one undid anything.
pub(super) fn undo(window: usize) -> i32 {
    let Some(mut s) = load(window) else {
        return 0;
    };
    if !s.can_undo() {
        return !s.multiline() as i32;
    }
    let (start, end) = (s.inserted_start, s.inserted_end.min(s.length));
    let removed = if end > start {
        match with_text(&s, |text| keep_units(&text[start as usize..end as usize])).flatten() {
            Some(block) => block,
            None => return 0,
        }
    } else {
        0
    };
    let at = s.deleted_at.min(s.length - (end - start));
    let put_back = s.deleted_length;
    let done = splice(&mut s, start, end, &[])
        && with_deleted(&s.clone(), |deleted| splice(&mut s, at, at, deleted));
    if s.deleted != 0 {
        imports::local_free(s.deleted);
    }
    s.inserted_start = at;
    s.inserted_end = at + put_back;
    s.deleted = removed;
    s.deleted_length = end - start;
    s.deleted_at = if end > start { start } else { 0 };
    s.sel_min = s.inserted_start;
    s.sel_max = s.inserted_end;
    s.caret = s.inserted_end;
    s.flags |= MODIFIED;
    store(window, &s);
    if !done {
        notify(window, EN_ERRSPACE);
    }
    changed(
        window,
        Change {
            done: true,
            ..Change::default()
        },
    );
    1
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide;

    use super::*;
    use crate::edit::keys::select;
    use crate::edit::testkit::{edit_with, text_of};
    use crate::edit::wndproc::destroy;
    use crate::edit::MULTI_MOST;

    /// What fits the limit: the room the selection leaves, a CR LF kept whole.
    #[test]
    fn the_limit_cuts_what_goes_in() {
        assert_eq!(fitting(&wide("XYZW"), 3, 0, 5), 2);
        assert_eq!(fitting(&wide("123"), 5, 1, 5), 1);
        assert_eq!(fitting(&wide("z"), 11, 0, 3), 0);
        assert_eq!(fitting(&[CR, LF], 7, 0, 8), 0, "a CR LF is not split");
        assert_eq!(fitting(&[CR, LF], 6, 0, 8), 2);
        assert_eq!(fitting(&wide("abc"), 0, 0, MULTI_MOST), 3);
    }

    /// EM_REPLACESEL's insertion undone leaves the selection at 0; the undo redone selects what it
    /// put back, and a replacement without undo empties the record (the editctl capture's undo
    /// block).
    #[test]
    fn undo_undoes_and_redoes() {
        let window = 0x7_0010;
        edit_with(window, "Hello");
        let mut s = load(window).unwrap();
        select(&mut s, 5, 5);
        store(window, &s);
        replace_selection(window, &wide(" world"), true);
        assert_eq!(text_of(window), "Hello world");
        assert!(load(window).unwrap().can_undo());
        assert_eq!(undo(window), 1);
        assert_eq!(text_of(window), "Hello");
        let s = load(window).unwrap();
        assert_eq!((s.sel_min, s.sel_max), (0, 0));
        assert_eq!(undo(window), 1);
        assert_eq!(text_of(window), "Hello world");
        let s = load(window).unwrap();
        assert_eq!((s.sel_min, s.sel_max), (5, 11));
        replace_selection(window, &wide("!"), false);
        assert_eq!(text_of(window), "Hello!");
        assert!(!load(window).unwrap().can_undo());
        destroy(window);
        assert!(load(window).is_none());
    }
}
