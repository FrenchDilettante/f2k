//! The painting layer's tests.

use rtl::gdi::COMPLEXREGION;
use rtl::user::{WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_POPUP};

use super::*;
use crate::win32k::class;
use crate::win32k::queue::rig::*;
use crate::win32k::queue::{QueueSession, Taken};
use crate::win32k::window::WindowManager;

/// A shown 320x200 popup at (`x`, `y`): its id and handle, its creation messages delivered.
pub(super) fn shown(
    m: &mut WindowManager,
    atom: class::Atom,
    t: ThreadId,
    x: i32,
    y: i32,
) -> (WindowId, Hwnd) {
    let h = window_at(m, atom, t, WS_POPUP, 0, x, y, 320, 200);
    deliver(m, t);
    let w = m.windows.window_from_handle(h).unwrap();
    m.windows.set_visible_for_tests(w, true);
    (w, h)
}

/// More windows with update regions than the old fixed table's 256: each keeps its region,
/// and the WM_PAINT search goes in the order the regions' records were taken, a freed record
/// taken again before any other, as the table took them.
#[test]
fn update_regions_grow_past_the_old_table() {
    let (m, atom) = manager();
    let t = thread(m, 1, 0x100);
    let windows: Vec<_> = (0..300).map(|i| shown(m, atom, t, i, 0)).collect();
    for &(w, _) in windows.iter().rev() {
        invalidate(&mut m.windows, w, None, false);
    }
    assert_eq!(m.windows.queues.updates.live(), 300);
    assert!(windows
        .iter()
        .all(|&(w, _)| update_of(&m.windows, w).is_some()));
    assert_eq!(next_paint(&m.windows, t, &all()), Some(windows[299].1));
    // The first record and one in the middle go; the next region takes the first.
    validate(&mut m.windows, windows[299].0, None);
    validate(&mut m.windows, windows[10].0, None);
    assert_eq!(next_paint(&m.windows, t, &all()), Some(windows[298].1));
    invalidate(&mut m.windows, windows[10].0, None, false);
    assert_eq!(next_paint(&m.windows, t, &all()), Some(windows[10].1));
    assert_eq!(m.windows.queues.updates.live(), 299);
}

/// The invalidate, subrect and beginend captures: a hidden window takes no update region —
/// GetUpdateRect then answers none with a zero rectangle, and BeginPaint's PAINTSTRUCT has no
/// erase and a zero rcPaint; its visible region is empty too, so its DC answers CLR_INVALID
/// everywhere.
#[test]
fn a_hidden_window_has_no_update_region() {
    let (m, atom) = manager();
    let t = thread(m, 1, 0x100);
    let h = popup(m, atom, t);
    deliver(m, t);
    let w = m.windows.window_from_handle(h).unwrap();
    invalidate(&mut m.windows, w, None, true);
    invalidate(&mut m.windows, w, Some(Rect::new(10, 10, 50, 40)), true);
    assert_eq!(update_rect(&mut m.windows, w, false), (Rect::EMPTY, 0));
    validate(&mut m.windows, w, None);
    assert_eq!(
        paint_area(&m.windows, w),
        PaintArea {
            paint: Rect::EMPTY,
            erase: false,
            frame: false,
            update: OwnedRegion::empty(),
            client: m.windows.client_rect(w),
            visible: OwnedRegion::empty(),
        }
    );
    assert_eq!(read(m, t, &all(), 0), Taken::Nothing { due: None });
}

/// guimsg `redraw`: WM_SETREDRAW FALSE clears the window's WS_VISIBLE, and an invalidation then
/// adds nothing (UpdateWindow sends no WM_PAINT); TRUE sets it again and invalidates nothing,
/// so only a new invalidation makes a WM_PAINT.
#[test]
fn a_window_whose_redraw_is_off_takes_no_update_region() {
    let (m, atom) = manager();
    let t = thread(m, 1, 0x100);
    let (w, h) = shown(m, atom, t, 0, 0);
    m.windows.set_redraw(w, false);
    assert!(!m.windows.is_window_visible(w));
    invalidate(&mut m.windows, w, None, true);
    assert_eq!(update_rect(&mut m.windows, w, false), (Rect::EMPTY, 0));
    m.windows.set_redraw(w, true);
    assert!(m.windows.is_window_visible(w));
    assert_eq!(update_rect(&mut m.windows, w, false), (Rect::EMPTY, 0));
    assert_eq!(read(m, t, &all(), 0), Taken::Nothing { due: None });
    invalidate(&mut m.windows, w, None, true);
    let paint = msg_of(read(m, t, &all(), 0));
    assert_eq!((paint.hwnd, paint.message), (h, WM_PAINT));
}

/// The paint capture's path: a shown window's whole client area invalidated with the erase
/// makes a WM_PAINT; GetUpdateRect reports the client area (its erase handed to the caller once
/// when asked); BeginPaint's area is the client area, its erase pending, its clip the client
/// area on the screen; once validated, nothing is left.
#[test]
fn a_shown_windows_invalidation_makes_a_wm_paint() {
    let (m, atom) = manager();
    let t = thread(m, 1, 0x100);
    let (w, h) = shown(m, atom, t, 30, 40);
    m.windows.queues.take_wakes();
    invalidate(&mut m.windows, w, None, true);
    assert!(m.windows.queues.take_wakes().contains(t));
    assert_eq!(
        update_rect(&mut m.windows, w, false),
        (Rect::new(0, 0, 320, 200), UPDATE_NOT_EMPTY)
    );
    let paint = msg_of(read(m, t, &all(), 0));
    assert_eq!((paint.hwnd, paint.message), (h, WM_PAINT));
    let again = msg_of(read(m, t, &all(), 0));
    assert_eq!(
        again.message, WM_PAINT,
        "it stays until the window is validated"
    );
    assert_eq!(
        paint_area(&m.windows, w),
        PaintArea {
            paint: Rect::new(0, 0, 320, 200),
            erase: true,
            frame: false,
            update: OwnedRegion::rect(Rect::new(0, 0, 320, 200)),
            client: Rect::new(30, 40, 350, 240),
            visible: OwnedRegion::rect(Rect::new(30, 40, 350, 240)),
        }
    );
    assert_eq!(
        update_rect(&mut m.windows, w, true),
        (Rect::new(0, 0, 320, 200), UPDATE_NOT_EMPTY | UPDATE_ERASE)
    );
    assert_eq!(
        update_rect(&mut m.windows, w, true),
        (Rect::new(0, 0, 320, 200), UPDATE_NOT_EMPTY),
        "the erase is handed out once"
    );
    begin_validate(&mut m.windows, w);
    assert_eq!(update_rect(&mut m.windows, w, false), (Rect::EMPTY, 0));
    assert_eq!(read(m, t, &all(), 0), Taken::Nothing { due: None });
}

/// The subrect capture's rectangle on a shown window: the update region is the rectangle; a
/// validation of it leaves none; two rectangles make a region of both, not their box, and a
/// validation takes out exactly what it covers (the box shrinks to what is left; a hole in
/// the middle leaves the box whole); an invalidation outside the client area adds nothing.
#[test]
fn a_subrectangle_is_added_and_taken_out() {
    let (m, atom) = manager();
    let t = thread(m, 1, 0x100);
    let (w, _) = shown(m, atom, t, 0, 0);
    let sub = Rect::new(10, 10, 50, 40);
    invalidate(&mut m.windows, w, Some(sub), false);
    assert_eq!(
        update_rect(&mut m.windows, w, true),
        (sub, UPDATE_NOT_EMPTY)
    );
    validate(&mut m.windows, w, Some(sub));
    assert_eq!(update_rect(&mut m.windows, w, false), (Rect::EMPTY, 0));

    invalidate(&mut m.windows, w, Some(sub), false);
    invalidate(
        &mut m.windows,
        w,
        Some(Rect::new(100, 100, 120, 110)),
        false,
    );
    assert_eq!(
        update_rect(&mut m.windows, w, false).0,
        Rect::new(10, 10, 120, 110)
    );
    assert_eq!(
        update_region_of(&m.windows, w).unwrap().rects(),
        [sub, Rect::new(100, 100, 120, 110)]
    );
    validate(&mut m.windows, w, Some(Rect::new(0, 0, 60, 200)));
    assert_eq!(
        update_rect(&mut m.windows, w, false).0,
        Rect::new(100, 100, 120, 110)
    );
    validate(&mut m.windows, w, Some(Rect::new(105, 102, 110, 104)));
    assert_eq!(
        update_rect(&mut m.windows, w, false).0,
        Rect::new(100, 100, 120, 110)
    );
    assert_eq!(
        update_region_of(&m.windows, w).unwrap().complexity(),
        COMPLEXREGION
    );
    validate(&mut m.windows, w, None);

    invalidate(&mut m.windows, w, Some(Rect::new(400, 0, 500, 50)), false);
    assert_eq!(update_rect(&mut m.windows, w, false), (Rect::EMPTY, 0));
    invalidate(&mut m.windows, w, Some(Rect::new(-10, -10, 5, 5)), false);
    assert_eq!(
        update_rect(&mut m.windows, w, false).0,
        Rect::new(0, 0, 5, 5),
        "cut to the client area"
    );
}

/// The children: an invalidation reaches a shown child through its client area, unless the
/// parent clips its children; a hidden child takes none; a validation takes out the same way;
/// BeginPaint validates the window alone.
#[test]
fn children_share_their_parents_invalidation() {
    let (m, atom) = manager();
    let t = thread(m, 1, 0x100);
    let (parent, ph) = shown(m, atom, t, 0, 0);
    let child_h = window_at(m, atom, t, WS_CHILD, ph, 100, 50, 40, 30);
    let hidden_h = window_at(m, atom, t, WS_CHILD, ph, 0, 0, 40, 30);
    deliver(m, t);
    let child = m.windows.window_from_handle(child_h).unwrap();
    let hidden = m.windows.window_from_handle(hidden_h).unwrap();
    m.windows.set_visible_for_tests(child, true);
    invalidate(
        &mut m.windows,
        parent,
        Some(Rect::new(110, 60, 300, 200)),
        true,
    );
    assert_eq!(
        update_rect(&mut m.windows, child, false).0,
        Rect::new(10, 10, 40, 30)
    );
    assert_eq!(update_rect(&mut m.windows, hidden, false), (Rect::EMPTY, 0));
    begin_validate(&mut m.windows, parent);
    assert_eq!(
        update_rect(&mut m.windows, child, false).1,
        UPDATE_NOT_EMPTY
    );
    validate(&mut m.windows, parent, None);
    assert_eq!(update_rect(&mut m.windows, child, false), (Rect::EMPTY, 0));

    let clipping = window_at(m, atom, t, WS_POPUP | WS_CLIPCHILDREN, 0, 0, 0, 100, 100);
    let inner_h = window_at(m, atom, t, WS_CHILD, clipping, 0, 0, 10, 10);
    deliver(m, t);
    let clipping = m.windows.window_from_handle(clipping).unwrap();
    let inner = m.windows.window_from_handle(inner_h).unwrap();
    m.windows.set_visible_for_tests(clipping, true);
    m.windows.set_visible_for_tests(inner, true);
    invalidate(&mut m.windows, clipping, None, false);
    assert_eq!(
        update_rect(&mut m.windows, clipping, false).1,
        UPDATE_NOT_EMPTY
    );
    assert_eq!(update_rect(&mut m.windows, inner, false), (Rect::EMPTY, 0));
    assert!(is_shown(&m.windows, inner));
    m.windows.set_visible_for_tests(clipping, false);
    assert!(
        !is_shown(&m.windows, inner),
        "a hidden parent hides its children"
    );
}

/// UpdateWindow sends WM_PAINT (queued for the window's thread, as the window manager's sends
/// are) when the update region is not empty, nothing otherwise.
#[test]
fn update_window_sends_wm_paint_when_there_is_something_to_paint() {
    let (m, atom) = manager();
    let t = thread(m, 1, 0x100);
    let (w, h) = shown(m, atom, t, 0, 0);
    let mut update = |m: &mut WindowManager| {
        let WindowManager {
            windows, classes, ..
        } = m;
        update_window(&mut QueueSession::new(windows, classes), w, true);
    };
    update(m);
    assert_eq!(deliver(m, t), vec![]);
    invalidate(&mut m.windows, w, None, true);
    update(m);
    assert_eq!(deliver(m, t), vec![(h, WM_PAINT)]);
}

/// A window's update region goes with the window; a WM_PAINT is made only for the filter's
/// window. The window under the one destroyed is uncovered: its whole client area is to be
/// painted, and only it.
#[test]
fn the_update_region_goes_with_the_window() {
    let (m, atom) = manager();
    let t = thread(m, 1, 0x100);
    // Made last, `w` is above `other`.
    let (other, _) = shown(m, atom, t, 0, 0);
    let (w, h) = shown(m, atom, t, 0, 0);
    invalidate(&mut m.windows, w, None, false);
    let filter = crate::win32k::queue::Filter::new(m.windows.handle_of(other), 0, 0, 0);
    assert_eq!(read(m, t, &filter, 0), Taken::Nothing { due: None });
    let WindowManager {
        windows, classes, ..
    } = &mut *m;
    Windows::destroy_window_handle(&mut QueueSession::new(windows, classes), t, h).unwrap();
    deliver(m, t);
    // The uncovered window's erase was sent at once with the destroy's position change, so it is
    // no longer pending.
    assert_eq!(
        update_of(&m.windows, other),
        Some((Rect::new(0, 0, 320, 200), false))
    );
    validate(&mut m.windows, other, None);
    assert_eq!(read(m, t, &all(), 0), Taken::Nothing { due: None });
}

/// The null window's invalidation: every shown top-level window of the caller's desktop.
#[test]
fn a_null_window_invalidates_every_shown_window() {
    let (m, atom) = manager();
    let t = thread(m, 1, 0x100);
    let (a, _) = shown(m, atom, t, 0, 0);
    let hidden = popup(m, atom, t);
    deliver(m, t);
    let hidden = m.windows.window_from_handle(hidden).unwrap();
    invalidate_all(&mut m.windows, t, true);
    assert_eq!(
        update_rect(&mut m.windows, a, true),
        (Rect::new(0, 0, 320, 200), UPDATE_NOT_EMPTY | UPDATE_ERASE)
    );
    assert_eq!(update_rect(&mut m.windows, hidden, false), (Rect::EMPTY, 0));
}

/// InvalidateRect of a rectangle at i32's end, of a window away from the screen's origin:
/// the rectangle, moved onto the screen saturated, is outside the client area; nothing is
/// invalid.
#[test]
fn a_rectangle_at_i32s_end_invalidates_nothing() {
    let (m, atom) = manager();
    let t = thread(m, 1, 0x100);
    let (w, _) = shown(m, atom, t, 30, 40);
    let far = Rect::new(i32::MAX - 10, i32::MAX - 10, i32::MAX, i32::MAX);
    invalidate(&mut m.windows, w, Some(far), true);
    assert_eq!(update_rect(&mut m.windows, w, false), (Rect::EMPTY, 0));
    validate(&mut m.windows, w, Some(far));
}

/// A window moved to i32's start invalidated whole: its update region is its client area, in
/// its own coordinates, exact.
#[test]
fn a_window_at_i32s_start_is_invalidated_whole() {
    let (m, atom) = manager();
    let t = thread(m, 1, 0x100);
    let (w, h) = shown(m, atom, t, 0, 0);
    let min = i32::MIN;
    assert_eq!(
        WindowManager::move_window(
            &mut QueueSession::new(&mut m.windows, &mut m.classes),
            h,
            min,
            min,
            320,
            200,
            false
        ),
        Ok(())
    );
    invalidate(&mut m.windows, w, None, true);
    assert_eq!(
        update_rect(&mut m.windows, w, false),
        (Rect::new(0, 0, 320, 200), UPDATE_NOT_EMPTY)
    );
    validate(&mut m.windows, w, Some(Rect::new(0, 0, 320, 100)));
    assert_eq!(
        update_rect(&mut m.windows, w, false),
        (Rect::new(0, 100, 320, 200), UPDATE_NOT_EMPTY)
    );
}

/// The regions capture's `update` section on a 64x48 window: a region invalidated is the
/// update region; a second one makes the union (COMPLEXREGION); one past the client area is
/// cut to it; NULL is the client area; an empty region adds nothing (no WM_PAINT); a region
/// validated comes out exactly; BeginPaint's area is the region, its rcPaint the box.
#[test]
fn regions_invalidate_and_validate_exactly() {
    let (m, atom) = manager();
    let t = thread(m, 1, 0x100);
    let h = window_at(m, atom, t, WS_POPUP, 0, 0, 0, 64, 48);
    deliver(m, t);
    let w = m.windows.window_from_handle(h).unwrap();
    m.windows.set_visible_for_tests(w, true);
    let rects = |m: &WindowManager| update_region_of(&m.windows, w).map(|r| r.rects().to_vec());

    let a = [Rect::new(4, 4, 20, 12)];
    invalidate_region(&mut m.windows, w, Some(&a), false);
    assert_eq!(rects(m), Some(a.to_vec()));
    invalidate_region(&mut m.windows, w, Some(&[Rect::new(10, 8, 30, 30)]), false);
    let union = std::vec![
        Rect::new(4, 4, 20, 8),
        Rect::new(4, 8, 30, 12),
        Rect::new(10, 12, 30, 30),
    ];
    assert_eq!(rects(m), Some(union.clone()));
    let paint = paint_area(&m.windows, w);
    assert_eq!(paint.paint, Rect::new(4, 4, 30, 30));
    assert_eq!(paint.update.rects(), union.as_slice());

    validate_region(&mut m.windows, w, Some(&[Rect::new(4, 4, 20, 12)]));
    assert_eq!(
        rects(m),
        Some(std::vec![
            Rect::new(20, 8, 30, 12),
            Rect::new(10, 12, 30, 30)
        ])
    );
    validate(&mut m.windows, w, None);
    assert_eq!(rects(m), None);

    invalidate_region(&mut m.windows, w, Some(&[Rect::new(50, 40, 80, 60)]), false);
    assert_eq!(rects(m), Some(std::vec![Rect::new(50, 40, 64, 48)]));
    validate_region(&mut m.windows, w, None);
    invalidate_region(&mut m.windows, w, None, false);
    assert_eq!(rects(m), Some(std::vec![Rect::new(0, 0, 64, 48)]));
    validate(&mut m.windows, w, None);
    let _ = read(m, t, &all(), 0);
    invalidate_region(&mut m.windows, w, Some(&[]), false);
    assert_eq!(rects(m), None);
    assert_eq!(read(m, t, &all(), 0), Taken::Nothing { due: None });
    assert_eq!(
        update_region(&mut m.windows, w, false).map(|(r, bits)| (r.complexity(), bits)),
        Some((rtl::gdi::NULLREGION, 0))
    );
}

/// A shown child of `parent` (a handle) at (`x`, `y`) in its client area, `cx` by `cy`, with
/// `style` besides WS_CHILD and a frame `inset` wide: its id.
#[allow(clippy::too_many_arguments)]
pub(super) fn child_of(
    m: &mut WindowManager,
    atom: class::Atom,
    t: ThreadId,
    parent: Hwnd,
    style: u32,
    (x, y, cx, cy): (i32, i32, i32, i32),
    inset: i32,
) -> WindowId {
    let h = window_at(m, atom, t, WS_CHILD | style, parent, x, y, cx, cy);
    deliver(m, t);
    let w = m.windows.window_from_handle(h).unwrap();
    m.windows.set_visible_for_tests(w, true);
    m.windows.set_frame_for_tests(w, inset);
    w
}

/// The redraw capture's `redraw`: an invalidation of the parent that reaches a child brings
/// the child its frame's painting and its erase whatever the parent's erase says
/// (RDW_INVALIDATE alone: the child's WM_NCPAINT, WM_ERASEBKGND, WM_PAINT); a rectangle outside
/// the child reaches nothing; one over the child's frame alone leaves the child a WM_PAINT with
/// an empty rcPaint, no erase, its frame painted, and GetUpdateRect and GetUpdateRgn see
/// nothing.
#[test]
fn a_parents_invalidation_paints_its_childrens_frames() {
    let (m, atom) = manager();
    let t = thread(m, 1, 0x100);
    let (parent, ph) = shown(m, atom, t, 0, 0);
    let child = child_of(m, atom, t, ph, 0, (100, 50, 40, 30), 2);
    let child_h = m.windows.handle_of(child);

    invalidate(
        &mut m.windows,
        parent,
        Some(Rect::new(200, 100, 300, 200)),
        false,
    );
    assert_eq!(
        update_of(&m.windows, child),
        None,
        "a rectangle outside the child"
    );
    assert_eq!(
        update_of(&m.windows, parent),
        Some((Rect::new(200, 100, 300, 200), false))
    );
    validate(&mut m.windows, parent, None);

    invalidate(&mut m.windows, parent, None, false);
    let area = paint_area(&m.windows, child);
    assert_eq!(
        (area.paint, area.erase, area.frame),
        (Rect::new(0, 0, 36, 26), true, true)
    );
    assert!(
        !paint_area(&m.windows, parent).frame,
        "the parent's own frame is not asked"
    );
    validate(&mut m.windows, parent, None);
    assert_eq!(
        update_of(&m.windows, child),
        None,
        "the parent's validation takes it all"
    );

    // The child's frame alone: its top-left corner, the frame's two pixels.
    invalidate(
        &mut m.windows,
        parent,
        Some(Rect::new(90, 40, 101, 51)),
        true,
    );
    assert_eq!(update_rect(&mut m.windows, child, false), (Rect::EMPTY, 0));
    assert_eq!(
        update_region(&mut m.windows, child, false).map(|(r, b)| (r.is_empty(), b)),
        Some((true, 0))
    );
    let area = paint_area(&m.windows, child);
    assert_eq!(
        (area.paint, area.erase, area.frame),
        (Rect::EMPTY, false, true)
    );
    begin_validate(&mut m.windows, parent);
    let paint = msg_of(read(m, t, &all(), 0));
    assert_eq!((paint.hwnd, paint.message), (child_h, WM_PAINT));
    begin_validate(&mut m.windows, child);
    assert_eq!(read(m, t, &all(), 0), Taken::Nothing { due: None });

    // GetUpdateRect asked to erase hands the frame over (WM_NCPAINT, as Windows 2000's sends
    // it), and the erase only over a region not empty; nothing is left to paint then.
    invalidate(
        &mut m.windows,
        parent,
        Some(Rect::new(90, 40, 101, 51)),
        true,
    );
    assert_eq!(
        update_rect(&mut m.windows, child, true),
        (Rect::EMPTY, UPDATE_FRAME)
    );
    assert_eq!(update_of(&m.windows, child), None);
    invalidate(&mut m.windows, parent, None, false);
    assert_eq!(
        update_rect(&mut m.windows, child, true),
        (
            Rect::new(0, 0, 36, 26),
            UPDATE_NOT_EMPTY | UPDATE_ERASE | UPDATE_FRAME
        )
    );
    assert_eq!(
        update_of(&m.windows, child),
        Some((Rect::new(0, 0, 36, 26), false))
    );
}

/// The WM_PAINT search takes a parent before its child, however their records were taken (the
/// redraw capture: the window's WM_PAINT, then the child's).
#[test]
fn a_parent_paints_before_its_child() {
    let (m, atom) = manager();
    let t = thread(m, 1, 0x100);
    let (parent, ph) = shown(m, atom, t, 0, 0);
    let child = child_of(m, atom, t, ph, 0, (10, 10, 40, 30), 0);
    invalidate(&mut m.windows, child, None, true);
    invalidate(&mut m.windows, parent, None, true);
    assert_eq!(next_paint(&m.windows, t, &all()), Some(ph));
    begin_validate(&mut m.windows, parent);
    assert_eq!(
        next_paint(&m.windows, t, &all()),
        Some(m.windows.handle_of(child))
    );
}

/// A child shown while its parent, which does not clip its children, has an update region:
/// its frame is left to its WM_PAINT, after the parent's; with WS_CLIPCHILDREN, or nothing for
/// the parent to paint, it is painted at once.
#[test]
fn a_childs_frame_waits_for_its_parents_painting() {
    let (m, atom) = manager();
    let t = thread(m, 1, 0x100);
    let (parent, ph) = shown(m, atom, t, 0, 0);
    let child = child_of(m, atom, t, ph, 0, (10, 10, 40, 30), 2);
    assert!(
        frame_now(&mut m.windows, child),
        "nothing for the parent to paint"
    );
    invalidate(&mut m.windows, parent, Some(Rect::new(0, 0, 5, 5)), true);
    assert!(!frame_now(&mut m.windows, child));
    assert!(paint_area(&m.windows, child).frame);

    let ch = window_at(m, atom, t, WS_POPUP | WS_CLIPCHILDREN, 0, 0, 0, 320, 200);
    deliver(m, t);
    let clipping = m.windows.window_from_handle(ch).unwrap();
    m.windows.set_visible_for_tests(clipping, true);
    let inner = child_of(m, atom, t, ch, 0, (10, 10, 40, 30), 2);
    invalidate(&mut m.windows, clipping, None, true);
    assert!(frame_now(&mut m.windows, inner));
    assert_eq!(update_of(&m.windows, inner), None);
}

/// The redraw capture's `redraw` block on the update records (its popup with a border, its
/// child 40x30 at (10, 10) without one): each RDW_* flag's erase, frame and internal paint for
/// the window and its child.
#[test]
fn redraw_window_flags_as_captured() {
    use rtl::user::{
        RDW_ALLCHILDREN,
        RDW_ERASE,
        RDW_FRAME,
        RDW_INTERNALPAINT,
        RDW_INVALIDATE,
        RDW_NOCHILDREN,
        RDW_NOERASE,
        RDW_NOFRAME,
        RDW_NOINTERNALPAINT,
        RDW_VALIDATE,
    };
    let (m, atom) = manager();
    let t = thread(m, 1, 0x100);
    let (top, th) = shown(m, atom, t, 0, 0);
    m.windows.set_frame_for_tests(top, 1);
    let child = child_of(m, atom, t, th, 0, (10, 10, 40, 30), 0);
    // (region's box, erase, frame) of each, after `flags`; then everything validated.
    let state = |m: &WindowManager, w| {
        let a = paint_area(&m.windows, w);
        let pending = m
            .windows
            .queues
            .updates
            .record(w)
            .map(|u| (u.erase, u.internal));
        (a.paint, pending, a.frame)
    };
    let mut check =
        |m: &mut WindowManager, rect: Option<Rect>, flags: u32, want_top, want_child| {
            let rects = rect.map(|r| std::vec![r]);
            redraw(&mut m.windows, top, rects.as_deref(), flags);
            assert_eq!(
                (state(m, top), state(m, child)),
                (want_top, want_child),
                "flags {flags:#x}"
            );
            redraw(
                &mut m.windows,
                top,
                None,
                RDW_VALIDATE | RDW_NOINTERNALPAINT | RDW_ALLCHILDREN,
            );
            assert_eq!(
                m.windows.queues.updates.live(),
                0,
                "flags {flags:#x}: all validated"
            );
        };
    let client = Rect::new(0, 0, 318, 198);
    let child_client = Rect::new(0, 0, 40, 30);
    let none = (Rect::EMPTY, None, false);
    // A rectangle outside the child: the window alone, no erase.
    check(
        m,
        Some(Rect::new(60, 40, 80, 60)),
        RDW_INVALIDATE,
        (Rect::new(60, 40, 80, 60), Some((false, false)), false),
        none,
    );
    // The whole window: the child's frame and erase whatever the flags say.
    let child_all = (child_client, Some((true, false)), true);
    check(
        m,
        None,
        RDW_INVALIDATE | RDW_ERASE,
        (client, Some((true, false)), false),
        child_all,
    );
    check(
        m,
        None,
        RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
        (client, Some((true, false)), false),
        child_all,
    );
    check(
        m,
        None,
        RDW_INVALIDATE | RDW_NOCHILDREN,
        (client, Some((false, false)), false),
        none,
    );
    check(
        m,
        None,
        RDW_INVALIDATE | RDW_FRAME,
        (client, Some((false, false)), true),
        child_all,
    );
    check(
        m,
        None,
        RDW_INVALIDATE | RDW_NOFRAME,
        (client, Some((false, false)), false),
        child_all,
    );
    // An internal paint: a WM_PAINT for each, nothing to paint.
    let internal = (Rect::EMPTY, Some((false, true)), false);
    check(m, None, RDW_INTERNALPAINT, internal, internal);
    // A validation of a rectangle leaves the rest; RDW_NOERASE and RDW_NOFRAME take the
    // pending erase and frame back.
    redraw(
        &mut m.windows,
        top,
        None,
        RDW_INVALIDATE | RDW_ERASE | RDW_FRAME,
    );
    redraw(
        &mut m.windows,
        top,
        Some(&[Rect::new(60, 40, 80, 60)]),
        RDW_VALIDATE,
    );
    assert_eq!(
        update_region_of(&m.windows, top).unwrap().complexity(),
        COMPLEXREGION
    );
    assert_eq!(state(m, child), child_all, "the rectangle misses the child");
    redraw(
        &mut m.windows,
        top,
        Some(&[Rect::new(60, 40, 80, 60)]),
        RDW_VALIDATE | RDW_NOERASE | RDW_NOFRAME | RDW_NOCHILDREN,
    );
    assert_eq!(state(m, top), (client, Some((false, false)), false));
    assert_eq!(state(m, child), child_all, "RDW_NOCHILDREN");
}

/// Two overlapping children of a shown parent, the first created above the second (child
/// creation puts each at the bottom of the z-order): their ids, upper first.
fn overlapping_siblings(
    m: &mut WindowManager,
    atom: class::Atom,
    t: ThreadId,
    parent: Hwnd,
) -> (WindowId, WindowId) {
    let upper = child_of(m, atom, t, parent, 0, (10, 10, 40, 30), 0);
    let lower = child_of(m, atom, t, parent, 0, (20, 15, 60, 45), 0);
    (upper, lower)
}

/// A shown sibling above another: the lower one's BeginPaint visible region is cut by the upper
/// one's rectangle only with WS_CLIPSIBLINGS on the lower one. Without the style the lower one
/// paints over the upper one's area when its WM_PAINT is dispatched after it (and the WM_PAINT
/// search takes the siblings topmost first, so the upper one paints again over it after).
#[test]
fn a_lower_siblings_paint_dc_is_cut_by_the_shown_sibling_above_it_only_with_clipsiblings() {
    let (m, atom) = manager();
    let t = thread(m, 1, 0x100);
    let (_parent, ph) = shown(m, atom, t, 0, 0);
    let (upper, lower) = overlapping_siblings(m, atom, t, ph);
    invalidate(&mut m.windows, upper, None, false);
    invalidate(&mut m.windows, lower, None, false);
    let area = paint_area(&m.windows, lower);
    assert!(
        super::super::region::contains(area.visible.rects(), 25, 20),
        "without WS_CLIPSIBLINGS the lower sibling's paint DC is not cut: vis {:?}",
        area.visible.bounds()
    );
    // With WS_CLIPSIBLINGS on the lower sibling, the shown sibling above cuts its paint DC.
    let (m, atom) = manager();
    let t = thread(m, 1, 0x100);
    let (_parent, ph) = shown(m, atom, t, 0, 0);
    let upper = child_of(m, atom, t, ph, 0, (10, 10, 40, 30), 0);
    let lower = child_of(m, atom, t, ph, WS_CLIPSIBLINGS, (20, 15, 60, 45), 0);
    invalidate(&mut m.windows, upper, None, false);
    invalidate(&mut m.windows, lower, None, false);
    let area = paint_area(&m.windows, lower);
    assert!(
        !super::super::region::contains(area.visible.rects(), 25, 20),
        "with WS_CLIPSIBLINGS the lower sibling's paint DC is cut: vis {:?}",
        area.visible.bounds()
    );
}

/// The WM_PAINT search takes siblings in z-order, the topmost first, however their update
/// records were taken (as it takes a parent before its children).
#[test]
fn the_wm_paint_search_takes_siblings_topmost_first() {
    let (m, atom) = manager();
    let t = thread(m, 1, 0x100);
    let (_parent, ph) = shown(m, atom, t, 0, 0);
    let (upper, lower) = overlapping_siblings(m, atom, t, ph);
    invalidate(&mut m.windows, lower, None, false);
    invalidate(&mut m.windows, upper, None, false);
    assert_eq!(
        next_paint(&m.windows, t, &all()),
        Some(m.windows.handle_of(upper)),
        "the topmost sibling's WM_PAINT comes first"
    );
}
