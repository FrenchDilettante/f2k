//! The pointer's host tests: the images' masks, the pointer drawn and its save-under put back
//! exactly, cut at the screen's edges, the exclusion of drawings (touching it or not, a move
//! during one), and what the window manager makes it look like.

use rtl::icon::{RT_CURSOR, STOCK_CURSORS};
use rtl::user::{WS_POPUP, WS_VISIBLE};

use super::*;
use crate::sched::thread::ThreadId;
use crate::win32k::focus::set_foreground_window;
use crate::win32k::queue::rig::{manager, thread, window_at};
use crate::win32k::queue::{show_cursor, QueueSession};

/// A screen of its own: `width` by `height` pixels of `0xRRGGBB`.
struct Screen {
    width: i32,
    height: i32,
    pixels: Vec<u32>,
}

impl Screen {
    /// A screen of a pattern no two neighbouring pixels share.
    fn patterned(width: i32, height: i32) -> Screen {
        let pixels = (0..width * height)
            .map(|at| (at as u32).wrapping_mul(0x9E37_79B9) >> 8)
            .collect();
        Screen {
            width,
            height,
            pixels,
        }
    }

    fn at(&self, x: i32, y: i32) -> u32 {
        self.pixels[(y * self.width + x) as usize]
    }
}

impl Surface for Screen {
    fn extent(&self) -> (i32, i32) {
        (self.width, self.height)
    }

    fn format(&self) -> FormatKey {
        super::super::raster::SCREEN_FORMAT
    }

    fn load(&mut self, x: i32, y: i32) -> u32 {
        self.at(x, y)
    }

    fn store(&mut self, x: i32, y: i32, pixel: u32) {
        self.pixels[(y * self.width + x) as usize] = pixel & 0xFF_FFFF;
    }

    fn rgb(&self, pixel: u32) -> u32 {
        pixel
    }

    fn pixel(&self, rgb: u32) -> u32 {
        rgb & 0xFF_FFFF
    }
}

/// The pixels of `screen` that differ from `before`'s, as (x, y).
fn changed(before: &Screen, screen: &Screen) -> Vec<(i32, i32)> {
    (0..screen.height)
        .flat_map(|y| (0..screen.width).map(move |x| (x, y)))
        .filter(|&(x, y)| before.at(x, y) != screen.at(x, y))
        .collect()
}

fn look(shape: &Shape, x: i32, y: i32) -> Option<Look> {
    Some(Look {
        shape: *shape,
        at: Point { x, y },
    })
}

/// The drawings parse into Windows' masks: `.` AND 1 XOR 0, `#` AND 0 XOR 0, `o` AND 0 XOR 1,
/// `~` AND 1 XOR 1; what is not drawn is transparent. Each gives its color over the screen.
#[test]
fn the_drawings_are_and_and_xor_masks() {
    let shape = Shape::drawn((1, 2), &[".#o~"]);
    assert_eq!(shape.hotspot, (1, 2));
    assert_eq!(shape.and[0], 0x9FFF_FFFF);
    assert_eq!(shape.xor[0], 0x3000_0000);
    assert!(shape.and[1..].iter().all(|&row| row == u32::MAX));
    assert!(shape.xor[1..].iter().all(|&row| row == 0));
    let under = 0x12_3456;
    assert_eq!(shape.over(0, 0, under), under, "transparent");
    assert_eq!(shape.over(1, 0, under), 0, "black");
    assert_eq!(shape.over(2, 0, under), 0xFF_FFFF, "white");
    assert_eq!(shape.over(3, 0, under), 0xED_CBA9, "inverted");
    assert_eq!(shape.over(31, 31, under), under, "past the drawing");
}

/// Every stock cursor (IDC_*) has an image, its hotspot on it, something drawn; an id of no stock
/// cursor has none.
#[test]
fn every_stock_cursor_has_an_image() {
    for &id in &STOCK_CURSORS {
        let shape = shapes::stock(u32::from(id)).unwrap_or_else(|| panic!("IDC {id}"));
        let (x, y) = shape.hotspot;
        assert!((0..32).contains(&x) && (0..32).contains(&y), "IDC {id}");
        assert!(
            shape.and.iter().any(|&row| row != u32::MAX) || shape.xor.iter().any(|&row| row != 0),
            "IDC {id} draws something"
        );
    }
    assert!(shapes::stock(32767).is_none());
    assert!(core::ptr::eq(shapes::stock(32512).unwrap(), &shapes::ARROW));
    assert_eq!(shapes::ARROW.hotspot, (0, 0), "the arrow's tip");
}

/// Shown, the pointer draws its image with its hotspot at its place and changes nothing else;
/// moved, the old place is put back exactly; hidden, the screen is as it was.
#[test]
fn the_save_under_puts_the_screen_back() {
    let before = Screen::patterned(100, 80);
    let mut screen = Screen::patterned(100, 80);
    let mut pointer = Pointer::new();
    pointer.set(look(&shapes::IBEAM, 40, 30), Some(&mut screen));
    let rect = Rect::new(24, 14, 56, 46);
    assert_eq!(pointer.shown(), Some(rect));
    let drawn = changed(&before, &screen);
    assert!(!drawn.is_empty());
    assert!(drawn.iter().all(|&(x, y)| rect.contains(x, y)));
    let (hx, hy) = (40, 30);
    assert_eq!(
        screen.at(hx, hy),
        before.at(hx, hy) ^ 0xFF_FFFF,
        "the I-beam inverts"
    );

    pointer.set(look(&shapes::IBEAM, 70, 50), Some(&mut screen));
    let moved = changed(&before, &screen);
    assert!(moved
        .iter()
        .all(|&(x, y)| Rect::new(54, 34, 86, 66).contains(x, y)));

    pointer.set(look(&shapes::ARROW, 70, 50), Some(&mut screen));
    assert_eq!(screen.at(70, 50), 0, "the arrow's tip is black");
    assert_eq!(screen.at(71, 52), 0xFF_FFFF, "its inside white");

    pointer.set(None, Some(&mut screen));
    assert_eq!(pointer.shown(), None);
    assert!(changed(&before, &screen).is_empty());
}

/// At the screen's edges the image is cut: only its pixels on the screen are drawn and kept.
#[test]
fn the_image_is_cut_at_the_screens_edges() {
    let before = Screen::patterned(64, 48);
    let mut screen = Screen::patterned(64, 48);
    let mut pointer = Pointer::new();
    pointer.set(look(&shapes::ARROW, 60, 40), Some(&mut screen));
    assert_eq!(pointer.shown(), Some(Rect::new(60, 40, 64, 48)));
    pointer.set(look(&shapes::CROSS, 0, 0), Some(&mut screen));
    assert_eq!(pointer.shown(), Some(Rect::new(0, 0, 16, 16)));
    pointer.set(None, Some(&mut screen));
    assert!(changed(&before, &screen).is_empty());
}

/// With no screen yet (no graphics mode) nothing is drawn; the first screen draws it.
#[test]
fn no_screen_draws_nothing_until_there_is_one() {
    let mut pointer = Pointer::new();
    pointer.set(look(&shapes::ARROW, 5, 5), None);
    assert_eq!(pointer.shown(), None);
    let mut screen = Screen::patterned(64, 48);
    pointer.set(look(&shapes::ARROW, 5, 5), Some(&mut screen));
    assert_eq!(pointer.shown(), Some(Rect::new(5, 5, 37, 37)));
}

/// A drawing away from the pointer leaves it drawn; one that touches its pixels hides it first,
/// so it reads the screen without the pointer and draws under none, and the pointer is drawn
/// again over what it drew, which its save-under then holds.
#[test]
fn drawings_exclude_the_pointer() {
    let cell = LevelCell::<Dispatch, Pointer>::new(Pointer::new());
    let mut screen = Screen::patterned(100, 80);
    let before = Screen::patterned(100, 80);
    raised::<Dispatch, _>(|d| {
        cell.get(d)
            .set(look(&shapes::ARROW, 10, 10), Some(&mut screen))
    });
    let tip = screen.at(10, 10);
    assert_eq!(tip, 0);

    excluding(&cell, &mut screen, |surface| {
        surface.store(90, 70, 0x11_1111);
    });
    assert_eq!(screen.at(10, 10), 0, "still drawn");
    assert_eq!(screen.at(90, 70), 0x11_1111);

    let read = excluding(&cell, &mut screen, |surface| {
        let read = surface.load(10, 10);
        for y in 0..30 {
            for x in 0..30 {
                surface.store(x, y, 0x00_8000);
            }
        }
        read
    });
    assert_eq!(read, before.at(10, 10), "the drawing reads the save-under");
    assert_eq!(screen.at(10, 10), 0, "drawn again over the drawing");
    assert_eq!(screen.at(11, 12), 0xFF_FFFF);
    assert_eq!(
        screen.at(25, 5),
        0x00_8000,
        "the drawing's, beside the image"
    );

    raised::<Dispatch, _>(|d| cell.get(d).set(None, Some(&mut screen)));
    assert!((0..30).all(|y| (0..30).all(|x| screen.at(x, y) == 0x00_8000)));
}

/// A move while a drawing runs hides the pointer and leaves it hidden; the drawing's end shows it
/// at its new place. A drawing that began with it shown and touches its old place finds it gone.
#[test]
fn a_move_during_a_drawing_waits_for_its_end() {
    let cell = LevelCell::<Dispatch, Pointer>::new(Pointer::new());
    let mut screen = Screen::patterned(100, 80);
    let before = Screen::patterned(100, 80);
    raised::<Dispatch, _>(|d| {
        cell.get(d)
            .set(look(&shapes::ARROW, 10, 10), Some(&mut screen))
    });
    let shown = raised::<Dispatch, _>(|d| cell.get(d).enter());
    assert_eq!(shown, Some(Rect::new(10, 10, 42, 42)));
    raised::<Dispatch, _>(|d| {
        cell.get(d)
            .set(look(&shapes::ARROW, 60, 40), Some(&mut screen))
    });
    assert!(changed(&before, &screen).is_empty(), "hidden meanwhile");
    excluding(&cell, &mut screen, |surface| {
        surface.store(12, 12, 0x22_2222);
    });
    assert!(
        raised::<Dispatch, _>(|d| cell.get(d).shown()).is_none(),
        "not drawn while the first drawing runs"
    );
    raised::<Dispatch, _>(|d| cell.get(d).leave(&mut screen));
    assert_eq!(
        raised::<Dispatch, _>(|d| cell.get(d).shown()),
        Some(Rect::new(60, 40, 92, 72))
    );
    assert_eq!(screen.at(12, 12), 0x22_2222);
}

/// A window manager with a visible popup at (100, 100), 200 by 150, of its own thread, the
/// foreground window: the manager and the thread.
fn foreground_popup() -> (&'static mut WindowManager, ThreadId) {
    let (m, atom) = manager();
    let t = thread(m, 1, 0x40);
    let window = window_at(m, atom, t, WS_POPUP | WS_VISIBLE, 0, 100, 100, 200, 150);
    let id = m.windows.window_from_handle(window).unwrap();
    let WindowManager {
        windows, classes, ..
    } = &mut *m;
    assert!(set_foreground_window(
        &mut QueueSession::new(windows, classes),
        t,
        id
    ));
    (m, t)
}

/// The window manager's pointer: hidden while the queue under the cursor counts below 0 (every
/// queue starts at -1, no mouse); once its program shows it, the cursor SetCursor set at the
/// cursor's place, a stock one's own image; over the bare desktop, the desktop thread's count
/// rules: hidden without a mouse, shown with one.
#[test]
fn the_window_manager_says_what_it_looks_like() {
    const SCREEN: Rect = Rect::new(0, 0, 640, 480);
    let (m, t) = foreground_popup();
    assert!(m.classes.cursors.make_stock(&mut m.windows.handles));
    let stock = |m: &WindowManager, id: u32| {
        let kind = u32::from(RT_CURSOR);
        m.classes
            .cursors
            .find_existing(0, 0, id, 32, 32, kind)
            .unwrap()
    };
    let set = |m: &mut WindowManager, cursor: u32| {
        crate::win32k::queue::set_queue_cursor(&mut m.windows, t, cursor);
    };
    set(m, stock(m, 32512));
    crate::win32k::mouse::set_cursor_pos(&mut m.windows, 150, 120, SCREEN, 0);
    assert_eq!(look_of(m, SCREEN), None, "the count starts at -1");

    assert_eq!(show_cursor(&mut m.windows, t, true), 0);
    assert_eq!(look_of(m, SCREEN), look(&shapes::ARROW, 150, 120));
    set(m, stock(m, 32513));
    assert_eq!(look_of(m, SCREEN), look(&shapes::IBEAM, 150, 120));
    set(m, 0);
    assert_eq!(look_of(m, SCREEN), None, "no cursor set");

    set(m, stock(m, 32649));
    assert_eq!(look_of(m, SCREEN), look(&shapes::HAND, 150, 120));
    crate::win32k::mouse::set_cursor_pos(&mut m.windows, 500, 400, SCREEN, 0);
    assert_eq!(look_of(m, SCREEN), None, "over the desktop, no mouse");
    assert_eq!(
        look_with(m, SCREEN, 0),
        look(&shapes::ARROW, 500, 400),
        "over the desktop, whose thread's count starts at 0 with a mouse, its arrow"
    );
    assert_eq!(look_with(m, SCREEN, -1), None);
    crate::win32k::mouse::set_cursor_pos(&mut m.windows, 150, 120, SCREEN, 0);
    assert_eq!(show_cursor(&mut m.windows, t, false), -1);
    assert_eq!(
        look_with(m, SCREEN, 0),
        None,
        "over the program's window, its own count rules"
    );
}

/// A cursor of the program's own draws its own bits, its hotspot at the cursor's place; one with
/// none draws as the arrow; a new queue's cursor is the hourglass.
#[test]
fn a_programs_cursor_draws_its_own_bits() {
    const SCREEN: Rect = Rect::new(0, 0, 640, 480);
    let (m, t) = foreground_popup();
    crate::win32k::mouse::set_cursor_pos(&mut m.windows, 150, 120, SCREEN, 0);
    assert_eq!(look_with(m, SCREEN, 0), None, "the count starts at -1");
    assert_eq!(show_cursor(&mut m.windows, t, true), 0);
    assert_eq!(
        look_of(m, SCREEN),
        look(&shapes::WAIT, 150, 120),
        "a queue starts with the hourglass"
    );
    let owner = 0;
    let handle = m
        .classes
        .cursors
        .create_empty(&mut m.windows.handles, owner)
        .unwrap();
    let data = rtl::icon::CursorData {
        width: 32,
        height: 32,
        hotspot_x: 3,
        hotspot_y: 4,
        ..rtl::icon::CursorData::default()
    };
    let image_of = crate::win32k::icon::image_of;
    let mut bits = rtl::icon::CursorBits::CLEAR;
    bits.and[0] = 0;
    bits.xor[0] = 0xF0F0_F0F0;
    let cursors = &mut m.classes.cursors;
    cursors
        .set_data(
            &m.windows.handles,
            owner,
            handle,
            &data,
            Some(image_of(&bits)),
        )
        .unwrap();
    crate::win32k::queue::set_queue_cursor(&mut m.windows, t, handle);
    let own = Shape {
        hotspot: (3, 4),
        and: bits.and,
        xor: bits.xor,
    };
    assert_eq!(look_of(m, SCREEN), look(&own, 150, 120));
    let plain = m
        .classes
        .cursors
        .create_empty(&mut m.windows.handles, owner)
        .unwrap();
    crate::win32k::queue::set_queue_cursor(&mut m.windows, t, plain);
    assert_eq!(look_of(m, SCREEN), look(&shapes::ARROW, 150, 120));
    let id = m
        .classes
        .cursors
        .validate(&m.windows.handles, handle)
        .unwrap();
    m.classes
        .cursors
        .destroy_by(&mut m.windows.handles, owner, id);
    crate::win32k::queue::set_queue_cursor(&mut m.windows, t, handle);
    assert_eq!(look_of(m, SCREEN), None, "a destroyed cursor shows nothing");
}
