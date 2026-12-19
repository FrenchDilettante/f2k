//! Painting: the windows' update regions, the WM_PAINT a thread's read makes for them, and
//! BeginPaint and EndPaint.
//!
//! A window's update region is a record of the window manager's ([`Updates`], beside the queues,
//! behind its one lock): the part of its client area to paint, in client coordinates, and whether
//! its background is to be erased first. The region is a true region ([`super::region`]'s y-x
//! banded rectangles, its own block when it holds more than a body keeps): an invalidation adds
//! its rectangle or region (cut to the client area), a validation takes its rectangle or region
//! out. When the pool has no room for the answer, an invalidation adds the box of what it adds and
//! a validation takes nothing out, so a window may paint more than it must, never less.
//!
//! InvalidateRect and InvalidateRgn add to the update region of a window that is shown (it and
//! every parent up to the desktop window have WS_VISIBLE; a hidden window has none, as Windows
//! 2000's has none), and to its shown children's, unless it clips its children (WS_CLIPCHILDREN,
//! RedrawWindow's rule when it names neither RDW_ALLCHILDREN nor RDW_NOCHILDREN). A window that
//! does not clip its children draws over them (its DC is not cut by them: [`visible_region`]), so
//! a child its invalidation reaches is invalidated over its whole window rectangle: its client
//! part, its erase and its frame's painting (WM_NCPAINT, which BeginPaint sends first), whatever
//! the caller asked, as the redraw capture shows. The WM_PAINT search takes a parent before its
//! children, so they paint over what it painted. ValidateRect and ValidateRgn take out the same
//! way. A window with an update region (or a frame to paint, or RedrawWindow's internal paint)
//! makes a WM_PAINT when its thread's read finds nothing before it ([`super::queue::take`]); the
//! message stays until the window is validated. BeginPaint hands out a DC whose visible region is
//! the window's cut to the update region ([`super::dc::paint_dc`]), the region's box in the
//! PAINTSTRUCT's rcPaint, and validates the window; EndPaint releases the DC. GetUpdateRgn copies
//! the region into a region object.
//!
//! The erase: Windows 2000's BeginPaint (and GetUpdateRect, asked to erase) sends WM_ERASEBKGND
//! itself. Sending is the receiving thread's own work here ([`super::queue`]), so the services
//! report the pending erase instead — PAINTSTRUCT's fErase, GetUpdateRect's [`UPDATE_ERASE`] — and
//! user32 sends WM_ERASEBKGND with the DC, fErase then saying whether the procedure left it
//! undone. The frame alike: PAINTSTRUCT's fRestore, GetUpdateRect's [`UPDATE_FRAME`], and user32
//! sends WM_NCPAINT before the erase. UpdateWindow's WM_PAINTs (the window's, then its
//! descendants') are messages the window manager sends, queued for the window's thread as the
//! others are.
//!
//! The services, user32's calls (F2K's argument lists, see [`crate::win32k`]):
//!
//! - NtUserInvalidateRect(handle Window, ptr Rect, bool Erase): the rectangle (the client area for
//!   none) added; a null window invalidates every shown top-level window of the caller's desktop;
//! - NtUserValidateRect(handle Window, ptr Rect): the rectangle taken out (the region for none); a
//!   null window invalidates every window, as its documentation says;
//! - NtUserInvalidateRgn(handle Window, handle Region, bool Erase): the region (client coordinates;
//!   the client area for a null handle) added;
//! - NtUserCallHwndParamLock's ValidateRgn ([`rtl::user::HWND_PARAM_LOCK_VALIDATE_RGN`], Windows
//!   2000's SFI_XXXVALIDATERGN): the region (all of it for a null handle) taken out
//!   ([`validate_rgn`]);
//! - NtUserGetUpdateRect(handle Window, ptr Rect, bool Erase, ptr<u32> Result): the region's
//!   rectangle (zeros for none) and the [`UPDATE_NOT_EMPTY`] and [`UPDATE_ERASE`] bits;
//! - NtUserGetUpdateRgn(handle Window, handle Region, bool Erase, ptr<u32> Result): the region
//!   object made a copy of the update region (the empty region for none), its complexity, and the
//!   [`UPDATE_ERASE`] bit as GetUpdateRect's (the result's high half);
//! - NtUserBeginPaint(handle Window, ptr Paint): the PAINTSTRUCT, its DC made;
//! - NtUserEndPaint(handle Window, ptr Paint): the PAINTSTRUCT's DC released;
//! - NtUserCallHwndLock(handle Window, u32 Routine): UpdateWindow ([`HWND_LOCK_UPDATE_WINDOW`]);
//! - NtUserRedrawWindow(handle Window, ptr Rect, handle Region, u32 Flags): RedrawWindow
//!   ([`redraw`], [`update_window`]).

use rtl::gdi::Rect;
#[cfg(doc)]
use rtl::user::HWND_LOCK_UPDATE_WINDOW;
#[cfg(target_arch = "x86")]
use rtl::user::RDW_UPDATENOW;
use rtl::user::{
    QS_PAINT,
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
    UPDATE_ERASE,
    UPDATE_FRAME,
    UPDATE_NOT_EMPTY,
    WM_ERASEBKGND,
    WM_NCPAINT,
    WM_PAINT,
    WS_CHILD,
    WS_CLIPCHILDREN,
    WS_CLIPSIBLINGS,
    WS_VISIBLE,
};

use super::queue::Filter;
use super::region::OwnedRegion;
use super::window::{Hwnd, Message, Payload, Session, WindowId, Windows};
use crate::sched::thread::ThreadId;
use crate::slots::{Id, LowestFirst, Record, Slots};

/// One window's update region.
struct Update {
    /// The window.
    window: Option<WindowId>,
    /// The window's thread, whose read makes its WM_PAINT.
    thread: ThreadId,
    /// The region, in client coordinates (its block given back when the record is cleared).
    region: OwnedRegion,
    /// The background is to be erased.
    erase: bool,
    /// The frame is to be painted: BeginPaint's WM_NCPAINT, before the erase (the part of the
    /// update region over the non-client area, which F2K keeps as this flag alone).
    frame: bool,
    /// A WM_PAINT is due even with nothing to paint (RedrawWindow's RDW_INTERNALPAINT).
    internal: bool,
}

impl Update {
    const EMPTY: Self = Update {
        window: None,
        thread: ThreadId(0),
        region: OwnedRegion::empty(),
        erase: false,
        frame: false,
        internal: false,
    };
}

// SAFETY: `write_fresh` writes a whole record.
unsafe impl Record for Update {
    unsafe fn write_fresh(at: *mut Self, _: u32) {
        // SAFETY: the caller's contract.
        unsafe { at.write(Update::EMPTY) };
    }
}

/// The update records' kind of id.
enum UpdateTag {}

/// An update record's id.
type UpdateId = Id<UpdateTag>;

/// Update records to a chunk: one page's worth.
const UPDATES_PER_CHUNK: usize = crate::slots::per_page::<Update>();

const _: () = assert!(Slots::<Update, LowestFirst<UpdateTag>, UPDATES_PER_CHUNK>::CHUNK_PAGES == 1);

/// The windows' update regions: a record a window that has one, taken lowest free first, the
/// order the WM_PAINT search goes in ([`next_paint`]), grown a page at a time.
pub struct Updates {
    records: Slots<Update, LowestFirst<UpdateTag>, UPDATES_PER_CHUNK>,
}

impl Updates {
    /// Write an empty table at `at`.
    pub fn write_empty(at: super::place::Place<'_, Updates>) {
        at.write(Updates {
            records: Slots::new(),
        });
    }

    /// The record of `window`'s update region, when it has one.
    fn find(&self, window: WindowId) -> Option<UpdateId> {
        self.records
            .iter()
            .find(|(_, u)| u.window == Some(window))
            .map(|(id, _)| id)
    }

    fn record(&self, window: WindowId) -> Option<&Update> {
        self.records.get(self.find(window)?)
    }

    fn record_mut(&mut self, window: WindowId) -> Option<&mut Update> {
        let id = self.find(window)?;
        self.records.get_mut(id)
    }

    /// The window `window` is being freed: its update region goes.
    pub fn window_gone(&mut self, window: WindowId) {
        if let Some(id) = self.find(window) {
            self.free(id);
        }
    }

    /// Free the record `id`, its region's block given back first (a freed record is not
    /// dropped).
    fn free(&mut self, id: UpdateId) {
        if let Some(record) = self.records.get_mut(id) {
            record.region = OwnedRegion::empty();
        }
        self.records.free(id);
    }

    /// The thread record `thread`'s queue ended: the update regions its reads would paint go.
    pub fn thread_gone(&mut self, thread: ThreadId) {
        for index in 0..self.records.high_water() {
            let Some(id) = self.records.id_at(index) else {
                continue;
            };
            if self.records.get(id).is_some_and(|u| u.thread == thread) {
                self.free(id);
            }
        }
    }

    /// How many windows have an update region.
    #[cfg(test)]
    fn live(&self) -> u32 {
        self.records.live()
    }
}

/// Whether the window is shown: it and each parent up to the desktop window have WS_VISIBLE. A
/// message-only window never is.
pub fn is_shown(windows: &Windows, window: WindowId) -> bool {
    let (desktop, message) = windows.desktop_roots(window);
    let mut at = Some(window);
    while let Some(w) = at {
        if Some(w) == message {
            return false;
        }
        if Some(w) == desktop {
            return true;
        }
        if windows.window_style(w) & WS_VISIBLE == 0 {
            return false;
        }
        at = windows.parent_of(w);
    }
    true
}

/// Visit `root` and its subtree, parents before children: `visit` answers whether to go down
/// into the window's children. The walk follows the links, so it takes no stack however deep the
/// tree.
fn walk(
    windows: &mut Windows,
    root: WindowId,
    mut visit: impl FnMut(&mut Windows, WindowId) -> bool,
) {
    let mut at = root;
    loop {
        if visit(windows, at) {
            if let Some(child) = windows.first_child(at) {
                at = child;
                continue;
            }
        }
        loop {
            if at == root {
                return;
            }
            if let Some(next) = windows.next_sibling(at) {
                at = next;
                break;
            }
            match windows.parent_of(at) {
                Some(parent) => at = parent,
                None => return,
            }
        }
    }
}

/// The screen area `rect` names of the window's client area (client coordinates; the whole client
/// area for none), cut to the client area.
fn screen_area(windows: &Windows, window: WindowId, rect: Option<Rect>) -> Rect {
    let client = windows.client_rect(window);
    match rect {
        None => client,
        Some(r) => r
            .saturating_offset(client.left, client.top)
            .intersect(client),
    }
}

/// Whether a walk goes down into the window's children: not when it clips them.
fn reaches_children(windows: &Windows, window: WindowId) -> bool {
    windows.window_style(window) & WS_CLIPCHILDREN == 0
}

/// The rectangles of `rect` as a region's (none when it is empty).
fn rect_rects(rect: &Rect) -> &[Rect] {
    if rect.is_empty() {
        &[]
    } else {
        core::slice::from_ref(rect)
    }
}

/// The screen region `region` names of the window's client area (client coordinates; the whole
/// client area for none), cut to the client area; its box alone when the pool has no room for it.
fn screen_region(windows: &Windows, window: WindowId, region: Option<&[Rect]>) -> OwnedRegion {
    let client = windows.client_rect(window);
    let Some(rects) = region else {
        return OwnedRegion::rect(client);
    };
    OwnedRegion::moved(rects, client.left, client.top)
        .and_then(|moved| OwnedRegion::combined(moved.rects(), rect_rects(&client), |a, b| a && b))
        .unwrap_or_else(|| {
            let bounds = super::region::bounds_of(rects);
            OwnedRegion::rect(screen_area(windows, window, Some(bounds)))
        })
}

/// The part of the screen region `area` inside the client area `client`, in client coordinates;
/// none when the pool has no room for it.
fn client_part(area: &[Rect], client: Rect) -> Option<OwnedRegion> {
    let part = OwnedRegion::combined(area, rect_rects(&client), |a, b| a && b)?;
    if part.is_empty() {
        return Some(part);
    }
    OwnedRegion::moved_back(part.rects(), client.left, client.top)
}

/// InvalidateRect over a window: `rect` (client coordinates; the client area for none) added to
/// the update region of the window, when it is shown, and of its shown children (see the module
/// notes), `erase` asking the window's background erased. Each thread given a region to paint is
/// woken.
pub fn invalidate(windows: &mut Windows, window: WindowId, rect: Option<Rect>, erase: bool) {
    match rect {
        Some(rect) => invalidate_region(windows, window, Some(rect_rects(&rect)), erase),
        None => invalidate_region(windows, window, None, erase),
    }
}

/// InvalidateRgn over a window: [`invalidate`] of the region `region` (banded rectangles, client
/// coordinates; the client area for none).
///
/// A child the area reaches is invalidated over its whole window rectangle, its frame and its
/// background included, whatever `erase` says: its parent's painting, which does not clip its
/// children, draws over all of it (the redraw capture: RedrawWindow's RDW_INVALIDATE over the whole
/// window, with or without RDW_ERASE, RDW_FRAME or RDW_NOFRAME, brings the child WM_NCPAINT,
/// WM_ERASEBKGND and WM_PAINT; a rectangle outside the child, nothing).
pub fn invalidate_region(
    windows: &mut Windows,
    window: WindowId,
    region: Option<&[Rect]>,
    erase: bool,
) {
    let flags = RDW_INVALIDATE | if erase { RDW_ERASE } else { 0 };
    redraw(windows, window, region, flags);
}

/// Whether a RedrawWindow of `flags` goes on from the window to its children: not with
/// RDW_NOCHILDREN; with RDW_ALLCHILDREN; otherwise unless the window clips its children.
fn redraw_reaches_children(windows: &Windows, window: WindowId, flags: u32) -> bool {
    flags & RDW_NOCHILDREN == 0
        && (flags & RDW_ALLCHILDREN != 0 || reaches_children(windows, window))
}

/// RedrawWindow's invalidations and validations over a window (its WM_PAINT sends, RDW_UPDATENOW,
/// and erases, RDW_ERASENOW, are the caller's): `region` (client coordinates; the client area for
/// none) and the window's children as RDW_NOCHILDREN, RDW_ALLCHILDREN and WS_CLIPCHILDREN say.
///
/// - RDW_INVALIDATE adds the area to the update region of the window, when it is shown, its erase
///   asked with RDW_ERASE, its frame's painting with RDW_FRAME over the whole window; a child the
///   area reaches is invalidated over its whole window rectangle, its frame and its erase asked
///   whatever the flags say when its parent does not clip it (see [`invalidate_region`]);
/// - RDW_INTERNALPAINT asks a WM_PAINT of each, even with nothing to paint;
/// - RDW_VALIDATE takes the area out (see [`validate_region`]), the pending erase with RDW_NOERASE,
///   the pending frame's painting with RDW_NOFRAME; RDW_NOINTERNALPAINT takes the internal paint
///   back.
///
/// The redraw capture's `redraw` block is each of these, flag by flag.
pub fn redraw(windows: &mut Windows, window: WindowId, region: Option<&[Rect]>, flags: u32) {
    if !is_shown(windows, window) {
        return;
    }
    let area = screen_region(windows, window, region);
    if flags & RDW_INVALIDATE != 0 && (!area.is_empty() || region.is_none()) {
        let whole_frame = flags & RDW_FRAME != 0 && region.is_none();
        walk(windows, window, |windows, w| {
            if w != window && windows.window_style(w) & WS_VISIBLE == 0 {
                return false;
            }
            let client = windows.client_rect(w);
            let part = client_part(area.rects(), client).unwrap_or_else(|| {
                let bounds = area.bounds().intersect(client);
                OwnedRegion::rect(bounds.saturating_offset_back(client.left, client.top))
            });
            if w == window {
                if !part.is_empty() || whole_frame {
                    add(windows, w, part, flags & RDW_ERASE != 0, whole_frame);
                }
            } else if reaches(area.rects(), windows.window_rect(w)) {
                let covered = windows
                    .parent_of(w)
                    .is_some_and(|p| reaches_children(windows, p));
                let erase = covered || flags & RDW_ERASE != 0;
                let frame = covered || flags & RDW_FRAME != 0;
                add(windows, w, part, erase, frame);
            }
            redraw_reaches_children(windows, w, flags)
        });
    }
    if flags & RDW_INTERNALPAINT != 0 {
        walk(windows, window, |windows, w| {
            if w != window && windows.window_style(w) & WS_VISIBLE == 0 {
                return false;
            }
            add(windows, w, OwnedRegion::empty(), false, false);
            if let Some(record) = windows.queues.updates.record_mut(w) {
                record.internal = true;
            }
            redraw_reaches_children(windows, w, flags)
        });
    }
    if flags & (RDW_VALIDATE | RDW_NOINTERNALPAINT) != 0 {
        walk(windows, window, |windows, w| {
            if flags & RDW_VALIDATE != 0 {
                validate_one(windows, window, w, &area, region.is_none());
                if let Some(record) = windows.queues.updates.record_mut(w) {
                    record.erase &= flags & RDW_NOERASE == 0;
                    record.frame &= flags & RDW_NOFRAME == 0;
                }
            }
            if flags & RDW_NOINTERNALPAINT != 0 {
                if let Some(record) = windows.queues.updates.record_mut(w) {
                    record.internal = false;
                }
            }
            drop_if_done(windows, w);
            redraw_reaches_children(windows, w, flags)
        });
    }
}

/// Whether the screen region `area` covers any of `rect`.
fn reaches(area: &[Rect], rect: Rect) -> bool {
    area.iter().any(|r| !r.intersect(rect).is_empty())
}

/// Whether the screen region `area` covers all of `rect` (false when the pool has no room to
/// tell).
fn covers(area: &[Rect], rect: Rect) -> bool {
    OwnedRegion::combined(rect_rects(&rect), area, |a, b| a && !b).is_some_and(|l| l.is_empty())
}

/// Add `part` (client coordinates; empty only with `frame`, or for an internal paint) to the
/// window's update region, its erase and its frame asked when `erase` and `frame` say.
///
/// A desktop root window is the exception: its thread is the window manager's own, which runs no
/// message loop, so no update region is left for it — its background is painted where it is
/// invalidated, under the lock ([`desktop::fill_desktop_background`]).
fn add(windows: &mut Windows, window: WindowId, part: OwnedRegion, erase: bool, frame: bool) {
    if desktop::is_desktop_root(windows, window) {
        desktop::fill_desktop_background(windows, window, &part);
        return;
    }
    let thread = windows.window_thread(window);
    let updates = &mut windows.queues.updates;
    let id = match updates.find(window) {
        Some(id) => id,
        None => match updates.records.allocate_or_grow(0, super::pages()) {
            Ok((id, record)) => {
                *record = Update {
                    window: Some(window),
                    thread,
                    ..Update::EMPTY
                };
                id
            }
            // No page left for the record: the window stays as it was, unpainted.
            Err(_) => return,
        },
    };
    let Some(record) = updates.records.get_mut(id) else {
        return;
    };
    if record.region.is_empty() {
        record.region = part;
    } else if !part.is_empty() {
        record.region = OwnedRegion::combined(record.region.rects(), part.rects(), |a, b| a || b)
            .unwrap_or_else(|| OwnedRegion::rect(record.region.bounds().union(part.bounds())));
    }
    record.erase |= erase;
    record.frame |= frame;
    windows.queues.wake_thread(thread, QS_PAINT);
}

/// ValidateRect over a window: `rect` (client coordinates; the whole region for none) taken out
/// of the update region of the window and of its children through their client areas (see the
/// module notes); a child whose whole window rectangle the area covers loses its frame's painting
/// too. A region left empty goes, and its erase with it.
pub fn validate(windows: &mut Windows, window: WindowId, rect: Option<Rect>) {
    match rect {
        Some(rect) => validate_region(windows, window, Some(rect_rects(&rect))),
        None => validate_region(windows, window, None),
    }
}

/// ValidateRgn over a window: [`validate`] of the region `region` (banded rectangles, client
/// coordinates; the whole update region for none).
pub fn validate_region(windows: &mut Windows, window: WindowId, region: Option<&[Rect]>) {
    let area = screen_region(windows, window, region);
    walk(windows, window, |windows, w| {
        validate_one(windows, window, w, &area, region.is_none());
        drop_if_done(windows, w);
        reaches_children(windows, w)
    });
}

/// A validation's work on one window `w` of the walk from `window`: the screen region `area` taken
/// out of its update region; all of it (its frame's painting too) for the window itself when
/// `all`, and for a child whose whole window rectangle the area covers.
fn validate_one(
    windows: &mut Windows,
    window: WindowId,
    w: WindowId,
    area: &OwnedRegion,
    all: bool,
) {
    if all && w == window || w != window && covers(area.rects(), windows.window_rect(w)) {
        take_out(windows, w, None);
    } else if let Some(cut) = client_part(area.rects(), windows.client_rect(w)) {
        take_out(windows, w, Some(cut.rects()));
    }
}

/// The window's record freed when it is left with nothing to paint: no region, no frame, no
/// internal paint.
fn drop_if_done(windows: &mut Windows, window: WindowId) {
    let updates = &mut windows.queues.updates;
    if let Some(id) = updates.find(window) {
        if updates
            .records
            .get(id)
            .is_some_and(|u| u.region.is_empty() && !u.frame && !u.internal)
        {
            updates.free(id);
        }
    }
}

/// Take `cut` (client coordinates; everything, the erase and the frame's painting included, for
/// none) out of the window's update region; when the pool has no room for what is left, nothing is
/// taken out. A record left with nothing to paint goes ([`drop_if_done`]); an internal paint stays.
fn take_out(windows: &mut Windows, window: WindowId, cut: Option<&[Rect]>) {
    let updates = &mut windows.queues.updates;
    let Some(id) = updates.find(window) else {
        return;
    };
    let Some(record) = updates.records.get_mut(id) else {
        return;
    };
    match cut {
        None => {
            record.region = OwnedRegion::empty();
            record.erase = false;
            record.frame = false;
        }
        Some([]) => return,
        Some(cut) => match OwnedRegion::combined(record.region.rects(), cut, |a, b| a && !b) {
            Some(left) => record.region = left,
            None => return,
        },
    }
    drop_if_done(windows, window);
}

/// The InvalidateRect and ValidateRect of a null window: every shown top-level window of
/// `caller`'s desktop, and their children, invalidated whole.
pub fn invalidate_all(windows: &mut Windows, caller: ThreadId, erase: bool) {
    let mut at = windows
        .thread_desktop_window(caller)
        .and_then(|desktop| windows.first_child(desktop));
    while let Some(window) = at {
        at = windows.next_sibling(window);
        invalidate(windows, window, None, erase);
    }
}

/// The screen region `area` (banded rectangles) of the shown window `window` to be painted again,
/// as Windows 2000's SetWindowPos invalidates what a move, a size or a z-order change uncovers
/// (RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN): its client part added to its
/// update region, to be erased, the children the area reaches invalidated over their whole
/// windows. Answers whether the area reaches outside the client area: the window's frame is then
/// to be painted, which the caller asks ([`invalidate_frame`], or a WM_NCPAINT sent at once).
pub fn invalidate_screen(windows: &mut Windows, window: WindowId, area: &[Rect]) -> bool {
    let flags = RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN;
    let client = windows.client_rect(window);
    match OwnedRegion::moved_back(area, client.left, client.top) {
        Some(local) if local.is_empty() => {}
        Some(local) => redraw(windows, window, Some(local.rects()), flags),
        // No room for the region: the whole client area.
        None => redraw(windows, window, None, flags & !RDW_FRAME),
    }
    !area.iter().all(|r| client.intersect(*r) == *r)
}

/// The window's frame to be painted with its next WM_PAINT (BeginPaint's fRestore, user32's
/// WM_NCPAINT), its update region left as it is.
pub fn invalidate_frame(windows: &mut Windows, window: WindowId) {
    add(windows, window, OwnedRegion::empty(), false, true);
}

/// A position change's synchronous painting of `window`: WM_NCPAINT when its frame is pending,
/// then WM_ERASEBKGND when an erase is pending over a non-empty region, as a move, size, z-order
/// change or hide sends them before the call returns. The pending flags are cleared as they are
/// sent, so the window's next WM_PAINT sends neither again and reports fErase 0.
pub fn paint_now(s: &mut dyn Session, window: WindowId) {
    let frame = {
        let windows = s.windows();
        match windows.queues.updates.record_mut(window) {
            Some(record) => core::mem::replace(&mut record.frame, false),
            None => false,
        }
    };
    if frame {
        s.send(
            window,
            &mut Message {
                message: WM_NCPAINT,
                wparam: 1,
                lparam: 0,
                payload: Payload::None,
            },
        );
    }
    if !s.windows().is_live(window) {
        return;
    }
    erase_now(s, window);
    let windows = s.windows();
    if windows.is_live(window) {
        drop_if_done(windows, window);
    }
}

/// A position change's synchronous erase of `window`: WM_ERASEBKGND when an erase is pending
/// over a non-empty region, the pending erase cleared (the window's next WM_PAINT then reports
/// fErase 0). The message carries no DC: win32k has none to hand, and the background fill is the
/// procedure's own, at its next WM_PAINT at the latest.
pub fn erase_now(s: &mut dyn Session, window: WindowId) {
    let erase = {
        let windows = s.windows();
        match windows.queues.updates.record_mut(window) {
            Some(record) if record.erase && !record.region.is_empty() => {
                record.erase = false;
                true
            }
            _ => false,
        }
    };
    if erase {
        s.send(
            window,
            &mut Message {
                message: WM_ERASEBKGND,
                wparam: 0,
                lparam: 0,
                payload: Payload::None,
            },
        );
        let windows = s.windows();
        if windows.is_live(window) {
            drop_if_done(windows, window);
        }
    }
}

/// The window's update region: its box (client coordinates) and whether an erase is pending; none
/// when it has none.
pub fn update_of(windows: &Windows, window: WindowId) -> Option<(Rect, bool)> {
    let record = windows.queues.updates.record(window)?;
    Some((record.region.bounds(), record.erase))
}

/// The window's update region (client coordinates; none when it has none).
pub fn update_region_of(windows: &Windows, window: WindowId) -> Option<&OwnedRegion> {
    Some(&windows.queues.updates.record(window)?.region)
}

/// The pending painting GetUpdateRect and GetUpdateRgn hand to a caller that asks the erase
/// (Windows 2000's sends WM_NCPAINT and WM_ERASEBKGND then): [`UPDATE_FRAME`] when the frame was to
/// be painted, [`UPDATE_ERASE`] when an erase was pending over a region not empty; neither pending
/// any more. A record left with nothing to paint goes.
fn hand_over(windows: &mut Windows, window: WindowId) -> u32 {
    let Some(record) = windows.queues.updates.record_mut(window) else {
        return 0;
    };
    let mut bits = 0;
    if record.frame {
        record.frame = false;
        bits |= UPDATE_FRAME;
    }
    if record.erase && !record.region.is_empty() {
        record.erase = false;
        bits |= UPDATE_ERASE;
    }
    drop_if_done(windows, window);
    bits
}

/// GetUpdateRgn over a window: a copy of the update region (the empty region for none), and, when
/// `erase` asks it, what [`hand_over`] hands the caller; none when the pool has no room for the
/// copy.
pub fn update_region(
    windows: &mut Windows,
    window: WindowId,
    erase: bool,
) -> Option<(OwnedRegion, u32)> {
    let Some(record) = windows.queues.updates.record(window) else {
        return Some((OwnedRegion::empty(), 0));
    };
    let copy = record.region.duplicate()?;
    let mut bits = if copy.is_empty() { 0 } else { UPDATE_NOT_EMPTY };
    if erase {
        bits |= hand_over(windows, window);
    }
    Some((copy, bits))
}

/// GetUpdateRect over a window: the region's box (zeros for none) and the answer's bits —
/// [`UPDATE_NOT_EMPTY`] when the region is not empty (a window with its frame alone to paint has
/// nothing of its client area to report), and, when `erase` asks it, what [`hand_over`] hands the
/// caller.
pub fn update_rect(windows: &mut Windows, window: WindowId, erase: bool) -> (Rect, u32) {
    let Some(record) = windows.queues.updates.record(window) else {
        return (Rect::EMPTY, 0);
    };
    let bounds = record.region.bounds();
    let mut bits = if record.region.is_empty() {
        0
    } else {
        UPDATE_NOT_EMPTY
    };
    if erase {
        bits |= hand_over(windows, window);
    }
    (bounds, bits)
}

/// The next window of `thread`'s the filter takes a WM_PAINT for: one with an update region, its
/// outermost ancestor with one of `thread`'s the filter takes before it, so that a parent paints
/// before the children its painting covers (the redraw capture: the window's WM_PAINT, then the
/// child's). Among a child's siblings, the topmost with one the filter takes comes first, however
/// their update records were taken: a sibling below another paints after it, so an opaque one
/// (a group box under its check boxes, as a dialog's controls stack) cannot erase it.
pub fn next_paint(windows: &Windows, thread: ThreadId, filter: &Filter) -> Option<Hwnd> {
    let takes = |w: WindowId| {
        windows
            .queues
            .updates
            .record(w)
            .is_some_and(|u| u.thread == thread)
            && windows.is_live(w)
            && filter.takes_window(windows.handle_of(w))
    };
    let found = windows
        .queues
        .updates
        .records
        .iter()
        .map(|(_, u)| u)
        .filter(|u| u.thread == thread)
        .filter_map(|u| u.window)
        .find(|&w| takes(w))?;
    let mut best = found;
    let mut at = windows.parent_of(found);
    while let Some(w) = at {
        if !windows.is_live(w) {
            break;
        }
        if takes(w) {
            best = w;
        }
        at = windows.parent_of(w);
    }
    // Among `best`'s siblings, the topmost one above it that takes comes first. Top-level windows
    // keep the record order: every one clips its siblings in its visible region anyway, so the
    // order between them cannot erase anything.
    if windows.window_style(best) & WS_CHILD != 0 {
        if let Some(parent) = windows.parent_of(best) {
            let mut above = windows.first_child(parent);
            while let Some(s) = above {
                if s == best {
                    break;
                }
                if takes(s) {
                    best = s;
                    break;
                }
                above = windows.next_sibling(s);
            }
        }
    }
    Some(windows.handle_of(best))
}

/// What BeginPaint paints: the region's box in client coordinates (zeros for none), whether the
/// erase is pending (never over nothing: the redraw capture's `lock`, a WM_PAINT of an empty
/// rcPaint has no WM_ERASEBKGND before it), whether the frame is to be painted first (WM_NCPAINT),
/// the update region its DC's visible region is cut to (client coordinates, within the client
/// area), the client area on the screen (the DC's origin its top left), and the window's visible
/// region the DC is cut to as well ([`visible_region`], screen coordinates).
#[derive(Debug, PartialEq, Eq)]
pub struct PaintArea {
    pub paint: Rect,
    pub erase: bool,
    pub frame: bool,
    pub update: OwnedRegion,
    pub client: Rect,
    pub visible: OwnedRegion,
}

/// BeginPaint's look at the window, before its DC is made: see [`PaintArea`]. When the pool has
/// no room for the region's copy, the DC is cut to its box.
pub fn paint_area(windows: &Windows, window: WindowId) -> PaintArea {
    let client = windows.client_rect(window);
    let local = Rect::new(0, 0, client.width(), client.height());
    let record = windows.queues.updates.record(window);
    let frame = record.is_some_and(|u| u.frame);
    let update = match update_region_of(windows, window) {
        None => OwnedRegion::empty(),
        Some(region) => OwnedRegion::combined(region.rects(), rect_rects(&local), |a, b| a && b)
            .unwrap_or_else(|| OwnedRegion::rect(region.bounds().intersect(local))),
    };
    let erase = record.is_some_and(|u| u.erase) && !update.is_empty();
    PaintArea {
        paint: update.bounds(),
        erase,
        frame,
        update,
        client,
        visible: visible_region(windows, window, Clipping::style(windows, window, false)),
    }
}

/// BeginPaint's validation: the window's own update region goes, whole, its internal paint too
/// (its children keep theirs).
pub fn begin_validate(windows: &mut Windows, window: WindowId) {
    if let Some(id) = windows.queues.updates.find(window) {
        windows.queues.updates.free(id);
    }
}

/// UpdateWindow: a WM_PAINT sent to the window when it has an update region, then to each of its
/// descendants of the same thread that has one, parents before children, through the session as
/// the window manager's sends go (the redraw capture: RDW_UPDATENOW paints the window, then the
/// child, before it returns); the window alone without `children` (RDW_NOCHILDREN). A window a
/// procedure destroys meanwhile ends the walk.
pub fn update_window(s: &mut dyn Session, window: WindowId, children: bool) {
    let thread = s.windows().window_thread(window);
    let mut at = window;
    loop {
        let windows = s.windows();
        if !windows.is_live(at) {
            return;
        }
        if update_of(windows, at).is_some() && (at == window || windows.window_thread(at) == thread)
        {
            s.send(
                at,
                &mut Message {
                    message: WM_PAINT,
                    wparam: 0,
                    lparam: 0,
                    payload: Payload::None,
                },
            );
        }
        let windows = s.windows();
        if !windows.is_live(at) || !windows.is_live(window) || !children {
            return;
        }
        // The next window, parents before children.
        if let Some(child) = windows.first_child(at) {
            at = child;
            continue;
        }
        loop {
            if at == window {
                return;
            }
            if let Some(next) = windows.next_sibling(at) {
                at = next;
                break;
            }
            match windows.parent_of(at) {
                Some(parent) => at = parent,
                None => return,
            }
        }
    }
}

/// The window's frame to be painted when it shows anew (SetWindowPos's show, size or frame
/// change): true when it is painted now, by the caller's WM_NCPAINT; false when an ancestor whose
/// painting draws over it has an update region still to paint, the frame's painting then left to
/// the window's own WM_PAINT, after that ancestor's (Windows 2000 holds back such a window's
/// synchronous painting while its parent needs painting: the parent's erase would cover it).
pub fn frame_now(windows: &mut Windows, window: WindowId) -> bool {
    let mut at = window;
    let mut covered = false;
    while let Some(parent) = windows.parent_of(at) {
        if !windows.is_live(parent) || windows.window_style(at) & WS_CHILD == 0 {
            break;
        }
        if windows.window_style(parent) & WS_CLIPCHILDREN == 0
            && update_region_of(windows, parent).is_some_and(|r| !r.is_empty())
        {
            covered = true;
            break;
        }
        at = parent;
    }
    if !covered {
        return true;
    }
    add(windows, window, OwnedRegion::empty(), false, true);
    false
}

mod desktop;
#[cfg(target_arch = "x86")]
mod services;
#[cfg(not(target_arch = "x86"))]
#[path = "services_host.rs"]
mod services;
#[cfg(test)]
mod tests;
mod visible;

pub(crate) use desktop::*;
#[cfg(target_arch = "x86")]
pub use services::validate_rgn;
pub use services::{
    begin_paint,
    call_hwnd_lock,
    end_paint,
    get_update_rect,
    get_update_rgn,
    invalidate_rect,
    invalidate_rgn,
    redraw_window,
    validate_rect,
};
pub use visible::*;
