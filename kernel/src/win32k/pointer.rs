//! The pointer: the cursor drawn on the screen, as Windows 2000's GDI draws a software pointer for
//! a display driver with no hardware one (VGA, a plain framebuffer).
//!
//! The pointer is a cursor's image ([`Shape`]: 32 by 32 pixels, an AND mask and an XOR mask, a
//! hotspot) drawn with its hotspot at the cursor's place. Each pixel is the screen's ANDed with the
//! AND mask, then XORed with the XOR mask: AND 0 XOR 0 is black, AND 0 XOR 1 white, AND 1 XOR 0
//! the screen as it is, AND 1 XOR 1 the screen inverted. The pixels under it are kept (the
//! save-under) and put back when it moves away or hides.
//!
//! What it looks like ([`Look`]) follows the window manager ([`follow`], at the end of each of its
//! sessions, under its lock): none while the queue the cursor is over (the window under it, or the
//! capture's: Windows 2000's gpqCursor) has a ShowCursor display count below 0, or no cursor is
//! set; otherwise the cursor that queue's thread set (SetCursor's, [`super::mouse::shown`]) at the
//! cursor's place. Over the bare desktop (no window of a program's under it, or no program in the
//! foreground yet) the queue is the desktop thread's, as on Windows 2000, whose count is never
//! shown or hidden: it stays where every queue starts, and whose cursor is the arrow
//! ([`super::mouse::Cursor::shape`]). A cursor draws its own bits when it was given an image
//! ([`super::icon::CursorTable::image`]: a program's own, CreateCursor's or a module's, or a stock
//! cursor SetSystemCursor changed); a stock cursor otherwise its id's image ([`shapes`]), and any
//! other the arrow. The cursor is the arrow from the boot on, at the screen's
//! centre.
//!
//! Every queue's count starts at 0 when the system has a mouse and at -1 without one, as Windows
//! 2000's CreateQueue starts it (queue::cursor_level_start): with a mouse the pointer shows from
//! the boot on, over the desktop and every program; without one only once a program shows it
//! (ShowCursor(TRUE)). The test harness boots without a mouse (the kernel option `nomouse`) unless
//! a test drives it, so the screens it keeps show no pointer.
//!
//! # Pointer exclusion
//!
//! Drawing reaches the screen at one place, [`with_screen`], the screen DC's surface (GDI's
//! drawing, the blits, ScrollWindowEx's moves, the caret). Any drawing that touches the pointer's
//! pixels hides it first (its save-under put back) and shows it after (a new save-under taken, the
//! image drawn again), as Windows 2000's GDI excludes its software pointer from a drawing's
//! rectangle; a drawing elsewhere leaves it alone. The exclusion is found pixel by pixel: the
//! surface handed to the drawing ([`Excluding`]) hides the pointer at the first pixel the drawing
//! reads or writes under it, so the drawing never sees the pointer's pixels and never draws under
//! a pointer still shown.
//!
//! # Locking
//!
//! The pointer's state is one dispatch-level cell ([`POINTER`]), a leaf: its holder touches the
//! screen's pixels and takes no other lock. A drawing does not hold it while it draws, so drawings
//! on several processors run side by side: each counts itself in ([`Pointer::enter`]) and out
//! ([`Pointer::leave`]). While any drawing runs, the pointer is never drawn anew: a move or a
//! change hides it and leaves it hidden, and the last drawing out shows it again. So a drawing's
//! view of where the pointer is (taken as it enters) can only grow stale towards "hidden", which
//! its first touch of those pixels checks under the cell's lock.

use rtl::gdi::Rect;
use rtl::user::Point;

use super::raster::{FormatKey, Surface};
use super::window::WindowManager;
use crate::level::{raised, Dispatch, LevelCell};

pub mod shapes;

/// A cursor's width and height: SM_CXCURSOR and SM_CYCURSOR.
pub const SIZE: usize = 32;

/// A cursor's image: its AND and XOR masks, a row each to a `u32` (bit 31 the leftmost pixel), and
/// its hotspot, the pixel that sits at the cursor's place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    pub hotspot: (i32, i32),
    pub and: [u32; SIZE],
    pub xor: [u32; SIZE],
}

impl Shape {
    /// A transparent image.
    pub const CLEAR: Shape = Shape {
        hotspot: (0, 0),
        and: [u32::MAX; SIZE],
        xor: [0; SIZE],
    };

    /// The image drawn by `rows` (see [`shapes`]: `.` transparent, `#` black, `o` white, `~`
    /// inverted), rows and columns past the drawing transparent. A row longer than 32 or another
    /// character fails the build.
    pub const fn drawn(hotspot: (i32, i32), rows: &[&str]) -> Shape {
        let mut and = [u32::MAX; SIZE];
        let mut xor = [0; SIZE];
        assert!(rows.len() <= SIZE, "a cursor has 32 rows");
        let mut y = 0;
        while y < rows.len() {
            let row = rows[y].as_bytes();
            assert!(row.len() <= SIZE, "a cursor has 32 columns");
            let mut x = 0;
            while x < row.len() {
                let bit = 1 << (31 - x);
                match row[x] {
                    b'.' => {}
                    b'#' => and[y] &= !bit,
                    b'o' => {
                        and[y] &= !bit;
                        xor[y] |= bit;
                    }
                    b'~' => xor[y] |= bit,
                    _ => panic!("a cursor's pixel is one of . # o ~"),
                }
                x += 1;
            }
            y += 1;
        }
        Shape { hotspot, and, xor }
    }

    /// The `0xRRGGBB` color its pixel (`x`, `y`) gives over the screen's `under`.
    pub fn over(&self, x: usize, y: usize, under: u32) -> u32 {
        let bit = 1 << (31 - x);
        let keep = if self.and[y] & bit != 0 { 0xFF_FFFF } else { 0 };
        let flip = if self.xor[y] & bit != 0 { 0xFF_FFFF } else { 0 };
        (under & keep) ^ flip
    }
}

/// What the pointer shows: an image, its hotspot at `at` (screen coordinates).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    pub shape: Shape,
    pub at: Point,
}

/// The pointer's state: what it should look like, where it is drawn and the pixels under it, and
/// how many drawings are running.
pub struct Pointer {
    /// What it should show; none: hidden.
    look: Option<Look>,
    /// Where it is drawn (its image's rectangle, cut to the screen), the save-under holding the
    /// pixels there; none while it is not drawn.
    shown: Option<Rect>,
    /// The extent of the screen it was drawn on: a screen of another extent (a new mode) has
    /// another picture, which the save-under does not belong to.
    extent: (i32, i32),
    /// The drawings running ([`with_screen`]): while any is, the pointer is not drawn anew.
    drawers: u32,
    /// The save-under: the pixels under `shown`, row by row, [`SIZE`] to a row.
    under: [u32; SIZE * SIZE],
}

impl Pointer {
    /// A hidden pointer.
    pub const fn new() -> Pointer {
        Pointer {
            look: None,
            shown: None,
            extent: (0, 0),
            drawers: 0,
            under: [0; SIZE * SIZE],
        }
    }

    /// Where it is drawn, if it is (the tests read this).
    #[cfg(test)]
    pub fn shown(&self) -> Option<Rect> {
        self.shown
    }

    /// Make it look like `look` on `screen` (none: no screen to draw on yet): drawn again where it
    /// changed, unless a drawing is running, which leaves it hidden until the last one ends.
    pub fn set(&mut self, look: Option<Look>, screen: Option<&mut dyn Surface>) {
        if look == self.look && (self.shown.is_some() || look.is_none() || self.drawers > 0) {
            return;
        }
        self.look = look;
        let Some(screen) = screen else {
            self.shown = None;
            return;
        };
        self.hide(screen);
        if self.drawers == 0 {
            self.show(screen);
        }
    }

    /// Put the save-under back, when it is drawn: the pointer hidden.
    pub fn hide(&mut self, screen: &mut dyn Surface) {
        let Some(rect) = self.shown.take() else {
            return;
        };
        if screen.extent() != self.extent {
            return;
        }
        for y in rect.top..rect.bottom {
            for x in rect.left..rect.right {
                let saved = self.under[(y - rect.top) as usize * SIZE + (x - rect.left) as usize];
                let pixel = screen.pixel(saved);
                screen.store(x, y, pixel);
            }
        }
    }

    /// Draw it as it should look, when it is not drawn: the pixels under its image kept, the image
    /// drawn over them.
    fn show(&mut self, screen: &mut dyn Surface) {
        let Some(look) = self.look.filter(|_| self.shown.is_none()) else {
            return;
        };
        let origin = (
            look.at.x - look.shape.hotspot.0,
            look.at.y - look.shape.hotspot.1,
        );
        let image = Rect::new(
            origin.0,
            origin.1,
            origin.0 + SIZE as i32,
            origin.1 + SIZE as i32,
        );
        let rect = image.intersect(screen.bounds());
        if rect.is_empty() {
            return;
        }
        for y in rect.top..rect.bottom {
            for x in rect.left..rect.right {
                let pixel = screen.load(x, y);
                let rgb = screen.rgb(pixel);
                self.under[(y - rect.top) as usize * SIZE + (x - rect.left) as usize] = rgb;
                let (column, row) = ((x - origin.0) as usize, (y - origin.1) as usize);
                let drawn = screen.pixel(look.shape.over(column, row, rgb));
                screen.store(x, y, drawn);
            }
        }
        self.shown = Some(rect);
        self.extent = screen.extent();
    }

    /// A drawing begins: counted in; where the pointer is drawn as it begins.
    pub fn enter(&mut self) -> Option<Rect> {
        self.drawers += 1;
        self.shown
    }

    /// A drawing ends on `screen`: counted out; the last one out shows the pointer again.
    pub fn leave(&mut self, screen: &mut dyn Surface) {
        self.drawers = self.drawers.saturating_sub(1);
        if self.drawers == 0 {
            self.show(screen);
        }
    }
}

impl Default for Pointer {
    fn default() -> Pointer {
        Pointer::new()
    }
}

/// The pointer: the window manager's sessions set it ([`follow`]), the drawings exclude it
/// ([`with_screen`]).
static POINTER: LevelCell<Dispatch, Pointer> = LevelCell::new(Pointer::new());

/// The screen as a drawing sees it: its pixels, the pointer hidden at the first one the drawing
/// touches under it (see the module's description).
pub struct Excluding<'a, S: ?Sized> {
    screen: &'a mut S,
    pointer: &'a LevelCell<Dispatch, Pointer>,
    /// Where the pointer was drawn as the drawing began; none once this drawing has hidden it (or
    /// found it hidden).
    shown: Option<Rect>,
}

impl<'a, S: Surface + ?Sized> Excluding<'a, S> {
    /// The pixel (`x`, `y`) is about to be read or written: the pointer hidden first when it is
    /// drawn there.
    fn touch(&mut self, x: i32, y: i32) {
        if !self.shown.is_some_and(|rect| rect.contains(x, y)) {
            return;
        }
        self.shown = None;
        let pointer = self.pointer;
        let screen = &mut *self.screen;
        raised::<Dispatch, _>(|dispatch| pointer.get(dispatch).hide(&mut As(screen)));
    }
}

/// A surface seen through `dyn Surface` (the pointer's methods take one).
struct As<'a, S: ?Sized>(&'a mut S);

impl<S: Surface + ?Sized> Surface for As<'_, S> {
    fn extent(&self) -> (i32, i32) {
        self.0.extent()
    }

    fn format(&self) -> FormatKey {
        self.0.format()
    }

    fn load(&mut self, x: i32, y: i32) -> u32 {
        self.0.load(x, y)
    }

    fn store(&mut self, x: i32, y: i32, pixel: u32) {
        self.0.store(x, y, pixel);
    }

    fn rgb(&self, pixel: u32) -> u32 {
        self.0.rgb(pixel)
    }

    fn pixel(&self, rgb: u32) -> u32 {
        self.0.pixel(rgb)
    }
}

impl<S: Surface + ?Sized> Surface for Excluding<'_, S> {
    fn extent(&self) -> (i32, i32) {
        self.screen.extent()
    }

    fn format(&self) -> FormatKey {
        self.screen.format()
    }

    fn is_mono(&self) -> bool {
        self.screen.is_mono()
    }

    fn load(&mut self, x: i32, y: i32) -> u32 {
        self.touch(x, y);
        self.screen.load(x, y)
    }

    fn store(&mut self, x: i32, y: i32, pixel: u32) {
        self.touch(x, y);
        self.screen.store(x, y, pixel);
    }

    fn rgb(&self, pixel: u32) -> u32 {
        self.screen.rgb(pixel)
    }

    fn pixel(&self, rgb: u32) -> u32 {
        self.screen.pixel(rgb)
    }

    fn put_pixel(&mut self, x: usize, y: usize, rgb: u32) {
        self.touch(x as i32, y as i32);
        self.screen.put_pixel(x, y, rgb);
    }

    fn get_pixel(&mut self, x: usize, y: usize) -> Option<u32> {
        self.touch(x as i32, y as i32);
        self.screen.get_pixel(x, y)
    }
}

/// Run the drawing `f` on `screen` with the pointer of `pointer` excluded: counted in, handed the
/// screen through [`Excluding`], counted out (the pointer shown again by the last drawing out).
pub fn excluding<S: Surface + ?Sized, R>(
    pointer: &LevelCell<Dispatch, Pointer>,
    screen: &mut S,
    f: impl FnOnce(&mut dyn Surface) -> R,
) -> R {
    let shown = raised::<Dispatch, _>(|dispatch| pointer.get(dispatch).enter());
    let mut surface = Excluding {
        screen: &mut *screen,
        pointer,
        shown,
    };
    let result = f(&mut surface);
    raised::<Dispatch, _>(|dispatch| pointer.get(dispatch).leave(&mut As(screen)));
    result
}

/// Run the drawing `f` against the screen, once the graphics mode is set (none before it), the
/// pointer excluded: the one way drawing reaches the screen surface.
pub fn with_screen<R>(f: impl FnOnce(&mut dyn Surface) -> R) -> Option<R> {
    super::dc::with_screen(|screen| excluding(&POINTER, screen, f))
}

/// What the pointer should look like by the window manager `m` on the screen `screen`: none while
/// the queue the cursor is over shows no cursor (its display count below 0), or no cursor is set;
/// the cursor's image at its place otherwise.
pub fn look_of(m: &WindowManager, screen: Rect) -> Option<Look> {
    look_with(m, screen, super::queue::cursor_level_start())
}

/// [`look_of`], the desktop thread's display count being `desktop`: where the cursor is over no
/// window of a program's, or over a window whose thread has no queue (the desktop's own).
fn look_with(m: &WindowManager, screen: Rect, desktop: i32) -> Option<Look> {
    let windows = &m.windows;
    let at = super::mouse::position(windows, screen);
    let (level, cursor) = super::mouse::shown(windows, at, desktop);
    if level < 0 {
        return None;
    }
    let cursors = &m.classes.cursors;
    let id = cursors.validate(&windows.handles, cursor)?;
    let data = cursors.data(id);
    let stock = (data.module == 0 && data.shared != 0)
        .then(|| shapes::stock(data.resource))
        .flatten();
    let shape = cursors.image(id).or(stock).unwrap_or(&shapes::ARROW);
    Some(Look { shape: *shape, at })
}

/// The pointer made to look as the window manager `m` says ([`look_of`]): the window manager's
/// sessions' last step, under its lock (the pointer's cell is taken inside it).
pub fn follow(m: &WindowManager) {
    let look = look_of(m, super::display::screen_rect());
    raised::<Dispatch, _>(|dispatch| {
        let mut pointer = POINTER.get(dispatch);
        let drawn = super::dc::with_screen(|screen| pointer.set(look, Some(screen)));
        if drawn.is_none() {
            pointer.set(look, None);
        }
    });
}

#[cfg(test)]
mod tests;
