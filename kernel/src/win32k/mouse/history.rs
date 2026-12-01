//! The mouse's moves, as GetMouseMovePointsEx answers them: the last 64 places mouse events moved
//! the cursor to (Windows 2000's gaMouseMovePoints), each with its time and extra information,
//! newest first.
//!
//! Every mouse event with MOUSEEVENTF_MOVE keeps its place ([`History::keep`]), SendInput's and the
//! mouse's; SetCursorPos keeps none. GetMouseMovePointsEx finds the newest kept point at the place
//! it is given (and of its time, when the time is not 0), and answers it and the points before it,
//! as many as the caller's buffer holds: in screen points (GMMP_USE_DISPLAY_POINTS, and any
//! resolution but the next, as the cursor capture's resolution 7 is), or in the mouse's 0-65535
//! across the screen (GMMP_USE_HIGH_RESOLUTION_POINTS). A place never kept is
//! ERROR_POINT_NOT_FOUND; a size other than MOUSEMOVEPOINT's or more than 64 points,
//! ERROR_INVALID_PARAMETER.

use rtl::gdi::Rect;
use rtl::user::{MouseMovePoint, GMMP_USE_HIGH_RESOLUTION_POINTS, MOUSE_MOVE_POINTS};

use crate::status::*;

/// GetMouseMovePointsEx's answer for a place never kept.
pub const POINT_NOT_FOUND: NtStatus = NtStatus::from_win32(rtl::winerror::ERROR_POINT_NOT_FOUND);

/// The kept moves: a ring of [`MOUSE_MOVE_POINTS`], the newest at `next - 1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct History {
    points: [MouseMovePoint; MOUSE_MOVE_POINTS],
    next: usize,
    count: usize,
}

impl History {
    pub const EMPTY: Self = History {
        points: [MouseMovePoint {
            x: 0,
            y: 0,
            time: 0,
            extra_info: 0,
        }; MOUSE_MOVE_POINTS],
        next: 0,
        count: 0,
    };

    /// A move to (`x`, `y`) at `time`, with the event's extra information, kept; the oldest goes
    /// once 64 are.
    pub fn keep(&mut self, x: i32, y: i32, time: u32, extra_info: u32) {
        self.points[self.next] = MouseMovePoint {
            x,
            y,
            time,
            extra_info,
        };
        self.next = (self.next + 1) % MOUSE_MOVE_POINTS;
        self.count = (self.count + 1).min(MOUSE_MOVE_POINTS);
    }

    /// The kept points, newest first.
    fn newest_first(&self) -> impl Iterator<Item = MouseMovePoint> + '_ {
        (1..=self.count).map(move |back| {
            self.points[(self.next + MOUSE_MOVE_POINTS - back) % MOUSE_MOVE_POINTS]
        })
    }

    /// GetMouseMovePointsEx of the place `at` into `out` (its length the caller's buffer's, at
    /// most 64), in `resolution`'s points on `screen`: how many points were written; see the
    /// module's description.
    pub fn points(
        &self,
        size: u32,
        at: &MouseMovePoint,
        out: &mut [MouseMovePoint],
        resolution: u32,
        screen: Rect,
    ) -> Result<usize, NtStatus> {
        if size as usize != core::mem::size_of::<MouseMovePoint>() || out.len() > MOUSE_MOVE_POINTS
        {
            return Err(STATUS_INVALID_PARAMETER);
        }
        let high = resolution == GMMP_USE_HIGH_RESOLUTION_POINTS;
        let scale = |p: MouseMovePoint| {
            if !high {
                return p;
            }
            let side = |v: i32, low: i32, high: i32| {
                ((i64::from(v - low) << 16) / i64::from((high - low).max(1))) as i32
            };
            MouseMovePoint {
                x: side(p.x, screen.left, screen.right),
                y: side(p.y, screen.top, screen.bottom),
                ..p
            }
        };
        let first = self
            .newest_first()
            .map(scale)
            .position(|p| p.x == at.x && p.y == at.y && (at.time == 0 || p.time == at.time))
            .ok_or(POINT_NOT_FOUND)?;
        let mut written = 0;
        for (slot, point) in out.iter_mut().zip(self.newest_first().skip(first)) {
            *slot = scale(point);
            written += 1;
        }
        Ok(written)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect::new(0, 0, 640, 480);
    const SIZE: u32 = core::mem::size_of::<MouseMovePoint>() as u32;

    fn at(x: i32, y: i32) -> MouseMovePoint {
        MouseMovePoint {
            x,
            y,
            ..MouseMovePoint::default()
        }
    }

    /// The cursor capture's points section: three moves, the last found first, the one before
    /// second; a place never moved to, a wrong size and 65 points refused.
    #[test]
    fn the_moves_are_found_newest_first() {
        let mut h = History::EMPTY;
        h.keep(280, 210, 10, 0);
        h.keep(300, 230, 20, 0);
        h.keep(320, 240, 30, 7);
        let mut out = [MouseMovePoint::default(); 64];
        assert_eq!(h.points(SIZE, &at(320, 240), &mut out, 1, SCREEN), Ok(3));
        assert_eq!((out[0].x, out[0].time, out[0].extra_info), (320, 30, 7));
        assert_eq!((out[1].x, out[1].y), (300, 230));
        assert_eq!(h.points(SIZE, &at(300, 230), &mut out, 7, SCREEN), Ok(2));
        assert_eq!(
            h.points(SIZE, &at(3, 3), &mut out, 1, SCREEN),
            Err(POINT_NOT_FOUND)
        );
        assert_eq!(
            h.points(8, &at(320, 240), &mut out, 1, SCREEN),
            Err(STATUS_INVALID_PARAMETER)
        );
        let mut more = [MouseMovePoint::default(); 65];
        assert_eq!(
            h.points(SIZE, &at(320, 240), &mut more, 1, SCREEN),
            Err(STATUS_INVALID_PARAMETER)
        );
        let high = h.points(SIZE, &at(32768, 32768), &mut out, 2, SCREEN);
        assert_eq!(high, Ok(3));
        assert_eq!(out[0].x, 32768);
    }

    /// Past 64 moves the oldest go.
    #[test]
    fn the_ring_keeps_64() {
        let mut h = History::EMPTY;
        for i in 0..70 {
            h.keep(i, 0, i as u32, 0);
        }
        let mut out = [MouseMovePoint::default(); 64];
        assert_eq!(h.points(SIZE, &at(69, 0), &mut out, 1, SCREEN), Ok(64));
        assert_eq!(out[63].x, 6);
        assert_eq!(
            h.points(SIZE, &at(5, 0), &mut out, 1, SCREEN),
            Err(POINT_NOT_FOUND)
        );
    }
}
