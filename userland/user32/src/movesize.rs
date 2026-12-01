//! The default window procedure's SC_MOVE and SC_SIZE: the modal loop that moves or sizes a window
//! by the mouse or the keyboard, as Windows 2000's xxxMoveSize runs it in win32k. F2K's win32k
//! calls no user-mode code, so the loop runs here, on the window's thread, as the menu loop does.
//!
//! - Begun: WM_GETMINMAXINFO for the tracking sizes (the window manager's defaults in it: the
//!   smallest window, the screen with a border and an edge each side, the work area for the
//!   maximized place), the window takes the capture, WM_ENTERSIZEMOVE.
//! - The mouse: a press on the caption (SC_MOVE | HTCAPTION) moves the window by as much as the
//!   pointer moves; a press on a sizing border (SC_SIZE + WMSZ_*) moves that side, or the two sides
//!   of a corner, the size kept within the tracking sizes (the opposite side stays). The release
//!   ends the loop.
//! - The keyboard: SC_MOVE or SC_SIZE with no hit-test code in its low bits (the system menu's Move
//!   and Size) places the pointer at the caption's middle (the window's for a size) and takes the
//!   arrows: each moves the pointer [`KEY_STEP`] pixels (an assumption: no public document gives
//!   Windows 2000's step). A size's first arrow picks the side it moves, an arrow of the other axis
//!   then adds a second side (a corner). Enter, or a mouse button, ends it; the mouse moves it too.
//! - Each change: WM_MOVING (or WM_SIZING, its WMSZ_* edge in wParam) with the new window rectangle
//!   on the screen, which the procedure may change, then the window moved or sized to it at once,
//!   its contents shown as it goes (SPI_GETDRAGFULLWINDOWS on, Windows 2000's default:
//!   WM_WINDOWPOSCHANGING, WM_WINDOWPOSCHANGED, WM_MOVE, WM_SIZE).
//! - Esc, or the capture lost (WM_CANCELMODE), puts the window back where it was.
//! - The end: the capture released (WM_CAPTURECHANGED), WM_EXITSIZEMOVE.
//!
//! The other messages are dispatched meanwhile (the window's paints, its timers); the keys the loop
//! does not take are dropped, as Windows 2000's loop eats them. A maximized window is not moved or
//! sized, nor is a window without a sizing border sized.

use rtl::display::COLOR_DESKTOP;
use rtl::gdi::{Point, Rect};
use rtl::nonclient::{
    HTBOTTOM,
    HTBOTTOMLEFT,
    HTBOTTOMRIGHT,
    HTCAPTION,
    HTLEFT,
    HTRIGHT,
    HTTOP,
    HTTOPLEFT,
    HTTOPRIGHT,
};
use rtl::user::{
    MinMaxInfo,
    Msg,
    RDW_ALLCHILDREN,
    RDW_ERASE,
    RDW_FRAME,
    RDW_INVALIDATE,
    SC_MOVE,
    VK_DOWN,
    VK_ESCAPE,
    VK_LEFT,
    VK_RETURN,
    VK_RIGHT,
    VK_UP,
    WM_CHAR,
    WM_ENTERSIZEMOVE,
    WM_EXITSIZEMOVE,
    WM_GETMINMAXINFO,
    WM_KEYDOWN,
    WM_KEYUP,
    WM_LBUTTONDOWN,
    WM_LBUTTONUP,
    WM_MOUSEMOVE,
    WM_MOVING,
    WM_RBUTTONDOWN,
    WM_SIZING,
    WM_SYSCHAR,
    WM_SYSKEYDOWN,
    WM_SYSKEYUP,
    WS_CHILD,
    WS_MAXIMIZE,
    WS_THICKFRAME,
};
use rtl::window::{SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER};

use crate::nonclient::Framed;
use crate::{message, mouse, window};

/// How far an arrow key moves the pointer in the keyboard's move or size, in pixels.
pub const KEY_STEP: i32 = 8;

/// The sides a size moves: a sizing border's hit-test code as bits.
const LEFT: u32 = 1;
const RIGHT: u32 = 2;
const TOP: u32 = 4;
const BOTTOM: u32 = 8;

/// The sides of a sizing border's hit-test code (HTLEFT to HTBOTTOMRIGHT); none for another code.
pub fn sides(hit: u32) -> u32 {
    match hit {
        HTLEFT => LEFT,
        HTRIGHT => RIGHT,
        HTTOP => TOP,
        HTTOPLEFT => TOP | LEFT,
        HTTOPRIGHT => TOP | RIGHT,
        HTBOTTOM => BOTTOM,
        HTBOTTOMLEFT => BOTTOM | LEFT,
        HTBOTTOMRIGHT => BOTTOM | RIGHT,
        _ => 0,
    }
}

/// The sizing border's hit-test code of `sides`; HTCAPTION for none.
fn hit_of(sides: u32) -> u32 {
    match sides {
        LEFT => HTLEFT,
        RIGHT => HTRIGHT,
        TOP => HTTOP,
        s if s == TOP | LEFT => HTTOPLEFT,
        s if s == TOP | RIGHT => HTTOPRIGHT,
        BOTTOM => HTBOTTOM,
        s if s == BOTTOM | LEFT => HTBOTTOMLEFT,
        s if s == BOTTOM | RIGHT => HTBOTTOMRIGHT,
        _ => HTCAPTION,
    }
}

/// WM_SIZING's wParam (winuser.h's WMSZ_LEFT 1 to WMSZ_BOTTOMRIGHT 8) for a sizing border's code:
/// the code less HTLEFT, plus one. SC_SIZE carries the same number in its low bits.
pub fn wmsz(hit: u32) -> u32 {
    hit - HTLEFT + 1
}

/// The rectangle a drag by (`dx`, `dy`) gives `start`: moved whole for HTCAPTION; for a sizing
/// border, the sides it names moved and the size kept within `min` and `max` (the opposite side
/// stays where it was).
pub fn tracked(start: Rect, hit: u32, dx: i32, dy: i32, min: Point, max: Point) -> Rect {
    let sides = sides(hit);
    if sides == 0 {
        return start.offset(dx, dy);
    }
    let clamp = |size: i32, low: i32, high: i32| size.min(high).max(low);
    let mut rect = start;
    if sides & LEFT != 0 {
        let width = clamp(start.right - (start.left + dx), min.x, max.x);
        rect.left = start.right - width;
    } else if sides & RIGHT != 0 {
        let width = clamp(start.right + dx - start.left, min.x, max.x);
        rect.right = start.left + width;
    }
    if sides & TOP != 0 {
        let height = clamp(start.bottom - (start.top + dy), min.y, max.y);
        rect.top = start.bottom - height;
    } else if sides & BOTTOM != 0 {
        let height = clamp(start.bottom + dy - start.top, min.y, max.y);
        rect.bottom = start.top + height;
    }
    rect
}

/// The pointer's place on the side or sides `sides` of `rect` (the middle of a side, a corner),
/// the keyboard's size moving it there once it picks them.
fn on_sides(rect: Rect, sides: u32) -> Point {
    let x = if sides & LEFT != 0 {
        rect.left
    } else if sides & RIGHT != 0 {
        rect.right - 1
    } else {
        (rect.left + rect.right) / 2
    };
    let y = if sides & TOP != 0 {
        rect.top
    } else if sides & BOTTOM != 0 {
        rect.bottom - 1
    } else {
        (rect.top + rect.bottom) / 2
    };
    Point { x, y }
}

/// The sides a keyboard size moves after the arrow `vk`: the first arrow picks one, an arrow of the
/// other axis adds one (a corner), one of an axis already picked changes nothing.
pub fn key_sides(sides: u32, vk: u32) -> u32 {
    let (side, axis) = match vk {
        VK_LEFT => (LEFT, LEFT | RIGHT),
        VK_RIGHT => (RIGHT, LEFT | RIGHT),
        VK_UP => (TOP, TOP | BOTTOM),
        VK_DOWN => (BOTTOM, TOP | BOTTOM),
        _ => return sides,
    };
    if sides & axis != 0 {
        sides
    } else {
        sides | side
    }
}

/// The pointer moved by the arrow `vk`: [`KEY_STEP`] pixels its way.
fn key_step(at: Point, vk: u32) -> Point {
    match vk {
        VK_LEFT => Point {
            x: at.x - KEY_STEP,
            ..at
        },
        VK_RIGHT => Point {
            x: at.x + KEY_STEP,
            ..at
        },
        VK_UP => Point {
            y: at.y - KEY_STEP,
            ..at
        },
        VK_DOWN => Point {
            y: at.y + KEY_STEP,
            ..at
        },
        _ => at,
    }
}

/// A WM_SYSCOMMAND lParam's screen point.
pub fn point_of(lparam: i32) -> Point {
    Point {
        x: i32::from(lparam as u16 as i16),
        y: i32::from((lparam >> 16) as u16 as i16),
    }
}

/// The parts of `old` that `new` does not cover: up to four bands (above, below, left, right).
pub fn uncovered(old: Rect, new: Rect) -> [Rect; 4] {
    let common = old.intersect(new);
    if common.is_empty() {
        return [old, Rect::EMPTY, Rect::EMPTY, Rect::EMPTY];
    }
    [
        Rect {
            bottom: common.top,
            ..old
        },
        Rect {
            top: common.bottom,
            ..old
        },
        Rect {
            top: common.top,
            bottom: common.bottom,
            right: common.left,
            ..old
        },
        Rect {
            top: common.top,
            bottom: common.bottom,
            left: common.right,
            ..old
        },
    ]
}

/// The screen's `parts` filled with the desktop's color (COLOR_DESKTOP).
fn fill_desktop(parts: [Rect; 4]) {
    let Ok(dc) = crate::imports::get_dc(0) else {
        return;
    };
    let brush = crate::display::get_sys_color_brush(COLOR_DESKTOP as i32);
    for part in parts.into_iter().filter(|part| !part.is_empty()) {
        crate::draw::fill(dc as usize, part, brush);
    }
    let _ = crate::imports::delete_dc(dc as usize);
}

/// The window manager's tracking sizes for `framed` sent in WM_GETMINMAXINFO, as the procedure
/// leaves them: the smallest and largest sizes (SM_CXMINTRACK..., SM_CXMAXTRACK...), the work area
/// with the window's border outside it as the maximized place.
fn min_max_info(framed: &Framed) -> MinMaxInfo {
    let metric = crate::display::get_system_metrics;
    let border = framed.frame().border_width;
    let area = crate::display::work_area();
    let mut info = MinMaxInfo {
        reserved: Point::default(),
        max_size: Point {
            x: area.right - area.left + 2 * border,
            y: area.bottom - area.top + 2 * border,
        },
        max_position: Point {
            x: area.left - border,
            y: area.top - border,
        },
        min_track: Point {
            x: metric(34),
            y: metric(35),
        },
        max_track: Point {
            x: metric(59),
            y: metric(60),
        },
    };
    let _ = message::send(
        framed.handle,
        WM_GETMINMAXINFO,
        0,
        &raw mut info as usize as i32,
    );
    info
}

/// A move or size under way.
struct Drag {
    window: usize,
    /// HTCAPTION for a move, a sizing border's code for a size (HTCAPTION until the keyboard's
    /// first arrow picks one).
    hit: u32,
    sizing: bool,
    keyboard: bool,
    /// The window's rectangle at the start, on the screen, and its parent's client origin.
    start: Rect,
    origin: Point,
    /// The parent of a child window, 0 for a top-level one (the desktop's).
    parent: usize,
    /// The pointer's place the drag counts from, and where it is.
    anchor: Point,
    pointer: Point,
    /// The window's rectangle now.
    now: Rect,
    min: Point,
    max: Point,
}

impl Drag {
    /// The pointer at `pt`: the rectangle it gives offered to the procedure (WM_MOVING or
    /// WM_SIZING) and the window moved or sized to the procedure's answer.
    fn track(&mut self, pt: Point) {
        self.pointer = pt;
        if self.sizing && sides(self.hit) == 0 {
            return;
        }
        let (dx, dy) = (pt.x - self.anchor.x, pt.y - self.anchor.y);
        let mut rect = tracked(self.start, self.hit, dx, dy, self.min, self.max);
        if rect == self.now {
            return;
        }
        let (message, edge) = if self.sizing {
            (WM_SIZING, wmsz(self.hit))
        } else {
            (WM_MOVING, 0)
        };
        #[cfg(test)]
        OFFERED.with(|offered| offered.borrow_mut().push(rect));
        let _ = message::send(self.window, message, edge, &raw mut rect as usize as i32);
        self.place(rect);
    }

    /// The window put at `rect` (on the screen).
    fn place(&mut self, rect: Rect) {
        if rect == self.now {
            return;
        }
        let mut flags = SWP_NOZORDER | SWP_NOACTIVATE;
        if !self.sizing {
            flags |= SWP_NOSIZE;
        }
        window::set_window_pos(
            self.window,
            0,
            rect.left - self.origin.x,
            rect.top - self.origin.y,
            rect.right - rect.left,
            rect.bottom - rect.top,
            flags,
        );
        let old = self.now;
        self.now = window::window_info(self.window).map_or(rect, |info| info.window);
        if self.now != old {
            self.repaint(old);
        }
    }

    /// The window shown at its new place with its contents (SPI_GETDRAGFULLWINDOWS on): what it
    /// left at `old` (on the screen) repainted, and itself repainted whole, frame and children
    /// (F2K's window manager keeps no window's bits to copy, as Windows 2000's SetWindowPos does).
    /// A child's parent repaints what it left. A top-level window leaves the desktop's color, which
    /// the loop fills in itself (F2K's desktop window has no procedure to paint it), and the other
    /// top-level windows over that area repaint themselves.
    fn repaint(&self, old: Rect) {
        if window::is_window_visible(self.window) == 0 {
            return;
        }
        let flags = RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN;
        if self.parent != 0 {
            let under = old.offset(-self.origin.x, -self.origin.y);
            crate::paint::redraw_window(self.parent, &raw const under, 0, flags);
        } else {
            fill_desktop(uncovered(old, self.now));
            let desktop = window::get_desktop_window();
            for other in window::children(desktop) {
                let over = window::window_info(other)
                    .is_ok_and(|info| !info.window.intersect(old).is_empty());
                if other != self.window && over && window::is_window_visible(other) != 0 {
                    crate::paint::redraw_window(other, core::ptr::null(), 0, flags);
                }
            }
        }
        crate::paint::redraw_window(self.window, core::ptr::null(), 0, flags);
    }

    /// An arrow of the keyboard's move or size.
    fn arrow(&mut self, vk: u32) {
        if self.sizing {
            let picked = key_sides(sides(self.hit), vk);
            if picked != sides(self.hit) {
                self.hit = hit_of(picked);
                self.start = self.now;
                self.anchor = on_sides(self.now, picked);
                self.pointer = self.anchor;
                mouse::set_cursor(mouse::cursor_for(self.hit));
                mouse::set_cursor_pos(self.anchor.x, self.anchor.y);
                return;
            }
        }
        let to = key_step(self.pointer, vk);
        mouse::set_cursor_pos(to.x, to.y);
        self.track(to);
    }
}

#[cfg(test)]
std::thread_local! {
    /// The rectangles WM_MOVING and WM_SIZING offered (the host's procedures cannot read them
    /// through the 32-bit lParam).
    pub(crate) static OFFERED: core::cell::RefCell<std::vec::Vec<Rect>> = const { core::cell::RefCell::new(std::vec::Vec::new()) };
}

/// How a loop ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    Running,
    Done,
    Cancelled,
}

/// The default procedure's SC_MOVE and SC_SIZE (`command`: the WM_SYSCOMMAND's wParam, its hit-test
/// code or WMSZ_* edge in its low bits, none from the keyboard; `lparam` the press's screen point):
/// the loop run to its end, as the module describes it.
pub fn move_size(window: usize, command: u32, lparam: i32) {
    let Some(framed) = Framed::of(window) else {
        return;
    };
    let sizing = command & 0xFFF0 != SC_MOVE;
    let low = command & 0xF;
    if framed.style & WS_MAXIMIZE != 0 || (sizing && framed.style & WS_THICKFRAME == 0) {
        return;
    }
    let keyboard = low == 0;
    let hit = match (sizing, keyboard) {
        (false, _) => HTCAPTION,
        (true, false) if low <= 8 => low + HTLEFT - 1,
        (true, false) => return,
        (true, true) => HTCAPTION,
    };
    let parent = if framed.style & WS_CHILD != 0 {
        window::links(window).map_or(0, |links| links.parent as usize)
    } else {
        0
    };
    let origin = window::window_info(parent)
        .ok()
        .filter(|_| parent != 0)
        .map_or(Point::default(), |parent| Point {
            x: parent.client.left,
            y: parent.client.top,
        });
    let start = framed.rect;
    let anchor = if !keyboard {
        point_of(lparam)
    } else if sizing {
        on_sides(start, 0)
    } else {
        let caption = framed.frame().caption_bar(start).unwrap_or(start);
        on_sides(caption, 0)
    };
    let info = min_max_info(&framed);
    let mut drag = Drag {
        window,
        hit,
        sizing,
        keyboard,
        start,
        origin,
        parent,
        anchor,
        pointer: anchor,
        now: start,
        min: info.min_track,
        max: info.max_track,
    };
    mouse::set_capture(window);
    let _ = message::send(window, WM_ENTERSIZEMOVE, 0, 0);
    if keyboard {
        mouse::set_cursor(mouse::size_all_cursor());
        mouse::set_cursor_pos(anchor.x, anchor.y);
    } else if sizing {
        mouse::set_cursor(mouse::cursor_for(hit));
    }
    let (end, quit) = run(&mut drag);
    if end == End::Cancelled {
        drag.place(start);
    }
    mouse::cancel_capture(window);
    let _ = message::send(window, WM_EXITSIZEMOVE, 0, 0);
    if let Some(code) = quit {
        message::post_quit_message(code as i32);
    }
}

/// The loop's reading: each message taken until the drag ends; how it ended, and the exit code
/// of a WM_QUIT it read, for the caller to post again.
fn run(drag: &mut Drag) -> (End, Option<u32>) {
    let mut end = End::Running;
    let mut quit = None;
    while end == End::Running {
        let mut msg = Msg::default();
        match message::next_message(&mut msg) {
            None => end = End::Cancelled,
            Some(false) => {
                quit = Some(msg.wparam);
                end = End::Cancelled;
            }
            Some(true) => end = drag.take(&msg),
        }
        if end == End::Running && mouse::get_capture() != drag.window {
            end = End::Cancelled;
        }
    }
    (end, quit)
}

impl Drag {
    /// A message the loop read: the mouse's and the keys' taken, the others dispatched.
    fn take(&mut self, msg: &Msg) -> End {
        match msg.message {
            WM_MOUSEMOVE => self.track(msg.pt),
            WM_LBUTTONUP if !self.keyboard => {
                self.track(msg.pt);
                return End::Done;
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN if self.keyboard => return End::Done,
            WM_KEYDOWN | WM_SYSKEYDOWN => match msg.wparam {
                VK_ESCAPE => return End::Cancelled,
                VK_RETURN => return End::Done,
                VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN => self.arrow(msg.wparam),
                _ => {}
            },
            WM_KEYUP | WM_SYSKEYUP | WM_CHAR | WM_SYSCHAR => {}
            _ if crate::menumouse::is_mouse(msg.message) => {}
            _ => {
                message::dispatch(msg, false);
            }
        }
        End::Running
    }
}

#[cfg(test)]
mod tests {
    use rtl::nonclient::{HTBORDER, HTCLIENT};
    use rtl::user::{WM_CAPTURECHANGED, WM_KEYDOWN, WM_NCLBUTTONDOWN, WM_SYSCOMMAND};

    use super::*;
    use crate::ncmouse::tests::*;

    const MIN: Point = Point { x: 112, y: 27 };
    const MAX: Point = Point { x: 652, y: 492 };

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> Rect {
        Rect::new(left, top, right, bottom)
    }

    /// The sizing codes' sides and WMSZ_* edges; a code that sizes nothing has none.
    #[test]
    fn the_sizing_codes() {
        assert_eq!((sides(HTLEFT), wmsz(HTLEFT)), (LEFT, 1));
        assert_eq!((sides(HTRIGHT), wmsz(HTRIGHT)), (RIGHT, 2));
        assert_eq!((sides(HTTOP), wmsz(HTTOP)), (TOP, 3));
        assert_eq!((sides(HTTOPLEFT), wmsz(HTTOPLEFT)), (TOP | LEFT, 4));
        assert_eq!((sides(HTTOPRIGHT), wmsz(HTTOPRIGHT)), (TOP | RIGHT, 5));
        assert_eq!((sides(HTBOTTOM), wmsz(HTBOTTOM)), (BOTTOM, 6));
        assert_eq!(
            (sides(HTBOTTOMLEFT), wmsz(HTBOTTOMLEFT)),
            (BOTTOM | LEFT, 7)
        );
        assert_eq!(
            (sides(HTBOTTOMRIGHT), wmsz(HTBOTTOMRIGHT)),
            (BOTTOM | RIGHT, 8)
        );
        for hit in [HTCAPTION, HTCLIENT, HTBORDER] {
            assert_eq!(sides(hit), 0);
        }
        for hit in HTLEFT..=HTBOTTOMRIGHT {
            assert_eq!(hit_of(sides(hit)), hit);
        }
    }

    /// A move offsets the whole rectangle; a size moves the sides its code names, within the
    /// tracking sizes, the opposite side staying.
    #[test]
    fn the_rectangle_a_drag_gives() {
        let start = rect(100, 80, 400, 280);
        assert_eq!(
            tracked(start, HTCAPTION, 20, -10, MIN, MAX),
            rect(120, 70, 420, 270)
        );
        assert_eq!(
            tracked(start, HTRIGHT, 30, 99, MIN, MAX),
            rect(100, 80, 430, 280)
        );
        assert_eq!(
            tracked(start, HTLEFT, -30, 99, MIN, MAX),
            rect(70, 80, 400, 280)
        );
        assert_eq!(
            tracked(start, HTTOPLEFT, 10, 20, MIN, MAX),
            rect(110, 100, 400, 280)
        );
        assert_eq!(
            tracked(start, HTBOTTOMRIGHT, -5, 7, MIN, MAX),
            rect(100, 80, 395, 287)
        );
        // The smallest size: the right side stops 112 pixels from the left, the left side 112
        // from the right, the top 27 from the bottom.
        assert_eq!(
            tracked(start, HTRIGHT, -300, 0, MIN, MAX),
            rect(100, 80, 212, 280)
        );
        assert_eq!(
            tracked(start, HTLEFT, 300, 0, MIN, MAX),
            rect(288, 80, 400, 280)
        );
        assert_eq!(
            tracked(start, HTTOP, 0, 500, MIN, MAX),
            rect(100, 253, 400, 280)
        );
        // The largest.
        assert_eq!(
            tracked(start, HTBOTTOMRIGHT, 1000, 1000, MIN, MAX),
            rect(100, 80, 752, 572)
        );
    }

    /// What a move leaves of the old rectangle: the bands the new one does not cover, the whole
    /// old one when they do not meet.
    #[test]
    fn what_a_move_uncovers() {
        let old = rect(100, 80, 400, 280);
        let parts = uncovered(old, rect(140, 100, 440, 300));
        assert_eq!(
            parts,
            [
                rect(100, 80, 400, 100),
                rect(100, 280, 400, 280),
                rect(100, 100, 140, 280),
                rect(400, 100, 400, 280),
            ]
        );
        assert!(parts[1].is_empty() && parts[3].is_empty());
        let far = rect(500, 500, 600, 600);
        assert_eq!(uncovered(old, far)[0], old);
    }

    /// The keyboard's size: the first arrow picks a side, one of the other axis adds a second,
    /// one of an axis picked changes nothing; each arrow steps the pointer.
    #[test]
    fn the_keyboards_sides_and_steps() {
        assert_eq!(key_sides(0, VK_RIGHT), RIGHT);
        assert_eq!(key_sides(RIGHT, VK_LEFT), RIGHT);
        assert_eq!(key_sides(RIGHT, VK_DOWN), RIGHT | BOTTOM);
        assert_eq!(key_sides(RIGHT | BOTTOM, VK_UP), RIGHT | BOTTOM);
        assert_eq!(key_sides(0, VK_UP), TOP);
        assert_eq!(key_sides(TOP, VK_RETURN), TOP);
        let at = Point { x: 10, y: 20 };
        assert_eq!(key_step(at, VK_LEFT), Point { x: 2, y: 20 });
        assert_eq!(key_step(at, VK_DOWN), Point { x: 10, y: 28 });
        assert_eq!(
            on_sides(rect(0, 0, 100, 50), RIGHT | BOTTOM),
            Point { x: 99, y: 49 }
        );
        assert_eq!(on_sides(rect(0, 0, 100, 50), 0), Point { x: 50, y: 25 });
    }

    fn window_rect(window: usize) -> Rect {
        window::window_info(window).unwrap().window
    }

    /// A press on the caption moves the window with the pointer: SC_MOVE | HTCAPTION,
    /// WM_GETMINMAXINFO, WM_ENTERSIZEMOVE, a WM_MOVING for each move that changes the place (none
    /// for a move back to where it is), and at the release the capture released and
    /// WM_EXITSIZEMOVE.
    ///
    /// Pins: user32.DefWindowProcA
    #[test]
    fn a_caption_drag_moves_the_window() {
        let window = framed(OVERLAPPED);
        let (x, y) = CAPTION;
        post_at(window, &[WM_MOUSEMOVE], x + 20, y + 10, 0);
        post_at(window, &[WM_MOUSEMOVE], x + 20, y + 10, 0);
        post_at(window, &[WM_MOUSEMOVE, WM_LBUTTONUP], x + 40, y + 20, 0);
        nc(window, WM_NCLBUTTONDOWN, HTCAPTION, x, y);
        assert_eq!(
            seen(),
            [
                (WM_SYSCOMMAND, SC_MOVE | HTCAPTION, at(x, y)),
                (WM_GETMINMAXINFO, 0, 0),
                (WM_ENTERSIZEMOVE, 0, 0),
                (WM_MOVING, 0, 0),
                (WM_MOVING, 0, 0),
                (WM_CAPTURECHANGED, 0, 0),
                (WM_EXITSIZEMOVE, 0, 0),
            ]
        );
        assert_eq!(
            OFFERED.with(|offered| offered.take()),
            [rect(120, 90, 420, 290), rect(140, 100, 440, 300)]
        );
        assert_eq!(window_rect(window), rect(140, 100, 440, 300));
        assert_eq!(mouse::get_capture(), 0);
    }

    /// Esc during a move puts the window back where it was.
    ///
    /// Pins: user32.DefWindowProcA
    #[test]
    fn escape_cancels_a_move() {
        let window = framed(OVERLAPPED);
        let (x, y) = CAPTION;
        post_at(window, &[WM_MOUSEMOVE], x + 30, y + 30, 0);
        let _ = crate::imports::post_message(window, WM_KEYDOWN, VK_ESCAPE, 0);
        nc(window, WM_NCLBUTTONDOWN, HTCAPTION, x, y);
        let seen = seen();
        assert_eq!(seen[3], (WM_MOVING, 0, 0));
        assert_eq!(
            seen[4..],
            [(WM_CAPTURECHANGED, 0, 0), (WM_EXITSIZEMOVE, 0, 0)]
        );
        assert_eq!(window_rect(window), rect(100, 80, 400, 280));
    }

    /// A press on the right border sizes the window: SC_SIZE + WMSZ_RIGHT, WM_SIZING (wParam
    /// WMSZ_RIGHT) with the new rectangle, the width kept to the smallest tracking size (112).
    ///
    /// Pins: user32.DefWindowProcA
    #[test]
    fn a_border_drag_sizes_the_window() {
        let window = framed(OVERLAPPED);
        let (x, y) = (398, 180);
        assert_eq!(crate::nonclient::hit_test(window, at(x, y)) as u32, HTRIGHT);
        post_at(window, &[WM_MOUSEMOVE], x + 30, y, 0);
        post_at(window, &[WM_MOUSEMOVE, WM_LBUTTONUP], x - 290, y, 0);
        nc(window, WM_NCLBUTTONDOWN, HTRIGHT, x, y);
        assert_eq!(
            seen(),
            [
                (WM_SYSCOMMAND, 0xF002, at(x, y)),
                (WM_GETMINMAXINFO, 0, 0),
                (WM_ENTERSIZEMOVE, 0, 0),
                (WM_SIZING, 2, 0),
                (WM_SIZING, 2, 0),
                (WM_CAPTURECHANGED, 0, 0),
                (WM_EXITSIZEMOVE, 0, 0),
            ]
        );
        assert_eq!(
            OFFERED.with(|offered| offered.take()),
            [rect(100, 80, 430, 280), rect(100, 80, 212, 280)]
        );
        assert_eq!(window_rect(window), rect(100, 80, 212, 280));
    }

    /// A window without a sizing border is not sized, a maximized one not moved: no loop.
    ///
    /// Pins: user32.DefWindowProcA
    #[test]
    fn fixed_and_maximized_windows_stay() {
        let window = framed(0x00CA_0000);
        let _ = message::send(window, WM_SYSCOMMAND, 0xF002, at(398, 180));
        assert_eq!(seen(), [(WM_SYSCOMMAND, 0xF002, at(398, 180))]);
        let window = framed(OVERLAPPED | WS_MAXIMIZE);
        let _ = message::send(window, WM_SYSCOMMAND, 0xF012, at(250, 92));
        assert_eq!(seen(), [(WM_SYSCOMMAND, 0xF012, at(250, 92))]);
    }

    /// The keyboard's move (SC_MOVE alone, the system menu's Move): each arrow moves the window
    /// [`KEY_STEP`] pixels, Enter ends it. Its size (SC_SIZE alone): Right picks the right side,
    /// Down adds the bottom, each further arrow sizes by a step.
    ///
    /// Pins: user32.DefWindowProcA
    #[test]
    fn the_keyboards_move_and_size() {
        let window = framed(OVERLAPPED);
        for vk in [VK_RIGHT, VK_RIGHT, VK_DOWN, VK_RETURN] {
            let _ = crate::imports::post_message(window, WM_KEYDOWN, vk, 0);
        }
        let _ = message::send(window, WM_SYSCOMMAND, SC_MOVE, 0);
        assert_eq!(window_rect(window), rect(116, 88, 416, 288));
        for vk in [VK_RIGHT, VK_RIGHT, VK_DOWN, VK_DOWN, VK_RETURN] {
            let _ = crate::imports::post_message(window, WM_KEYDOWN, vk, 0);
        }
        let _ = message::send(window, WM_SYSCOMMAND, rtl::user::SC_SIZE, 0);
        assert_eq!(window_rect(window), rect(116, 88, 424, 296));
        let sizing: std::vec::Vec<_> = seen()
            .into_iter()
            .filter(|seen| seen.0 == WM_SIZING)
            .collect();
        assert_eq!(sizing, [(WM_SIZING, 2, 0), (WM_SIZING, 8, 0)]);
    }
}
