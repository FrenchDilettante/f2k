//! deskshell (the desktop shell): F2K's desktop shell process — the bar window docked to
//! a screen edge and the strip of the work area it reserves. The program (src/main.rs) makes the
//! calls; this library states the geometry and reservation rules, host-tested.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

/// A rectangle in pixels, as the window manager's rects are (exclusive right and bottom).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    /// The rect's width.
    pub fn width(&self) -> i32 {
        self.right - self.left
    }

    /// The rect's height.
    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }
}

/// The screen edge a bar docks to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Edge {
    Left,
    Top,
    Right,
    Bottom,
}

/// The start button's height: the caption-button metric plus an edge on each side (the height
/// the button takes before any bitmap of its own is loaded).
pub fn start_button_height(size_metric: i32, edge: i32) -> i32 {
    size_metric + 2 * edge
}

/// The bar's thickness on a horizontal dock: the start button's height plus the frame strip, a
/// dialog frame and a border on each side. (A vertical dock's width is the strip alone.)
pub fn bar_thickness(button_height: i32, dialog_frame: i32, border: i32) -> i32 {
    button_height + 2 * (dialog_frame + border)
}

/// The bar's window rect docked to `edge` of `display`: the display rect widened by the edge
/// metrics on every side, then cut on the docked edge by the bar's size — `size.1` (the
/// thickness) on a top or bottom dock, `size.0` (the width) on a left or right one. A negative
/// size is made positive before the cut. The three undocked sides keep the widened display
/// rect, so the window hangs the edge metric past the screen there.
pub fn stuck_rect(display: Rect, size: (i32, i32), edge_metrics: (i32, i32), edge: Edge) -> Rect {
    let (edge_x, edge_y) = edge_metrics;
    let size = (size.0.saturating_abs(), size.1.saturating_abs());
    let widened = Rect {
        left: display.left - edge_x,
        top: display.top - edge_y,
        right: display.right + edge_x,
        bottom: display.bottom + edge_y,
    };
    match edge {
        Edge::Left => Rect {
            right: widened.left + size.0,
            ..widened
        },
        Edge::Top => Rect {
            bottom: widened.top + size.1,
            ..widened
        },
        Edge::Right => Rect {
            left: widened.right - size.0,
            ..widened
        },
        Edge::Bottom => Rect {
            top: widened.bottom - size.1,
            ..widened
        },
    }
}

/// The work rect a bar leaves on `edge`: the appbar subtraction — the work rect's side on the
/// bar's edge moves to the bar's facing side when the bar reaches past it, and is left alone
/// otherwise. A bottom-docked bar therefore cuts the work area's bottom up to the bar's top
/// across the full width.
pub fn subtract_bar(work: Rect, bar: Rect, edge: Edge) -> Rect {
    match edge {
        Edge::Left if bar.right > work.left => Rect {
            left: bar.right,
            ..work
        },
        Edge::Top if bar.bottom > work.top => Rect {
            top: bar.bottom,
            ..work
        },
        Edge::Right if bar.left < work.right => Rect {
            right: bar.left,
            ..work
        },
        Edge::Bottom if bar.top < work.bottom => Rect {
            bottom: bar.top,
            ..work
        },
        _ => work,
    }
}

/// The reduced work area the shell publishes for its bar: the screen rect less the bar's band on
/// its edge. Computed from the screen rect, not the current work area, so publishing it again
/// answers the same rect.
pub fn reduced_work_area(screen: Rect, bar: Rect, edge: Edge) -> Rect {
    subtract_bar(screen, bar, edge)
}

/// The work-area rect to restore when the shell exits: `original`, the rect the work area held
/// before the shell published its own — but only while the work area still holds what the shell
/// published (`current` equal to `published`). When the work area has changed since, another
/// process has set it and the shell leaves it alone: restoring would clobber a reservation that
/// is not its own. None then.
pub fn restore_target(current: Rect, published: Rect, original: Rect) -> Option<Rect> {
    (current == published).then_some(original)
}

/// The graphics mode the shell asks for first: width, height, bits per pixel.
pub const MODE: (u32, u32, u32) = (640, 480, 32);

/// ChangeDisplaySettings' answer for a mode the display does not list.
pub const DISP_CHANGE_BADMODE: i32 = -2;

/// Whether the shell, refused [`MODE`] with the DISP_CHANGE `code`, asks for the display's
/// current mode instead: a display that does not list 640x480 answers DISP_CHANGE_BADMODE. Any
/// other refusal ends the shell.
pub fn takes_current_mode(code: i32) -> bool {
    code == DISP_CHANGE_BADMODE
}

/// The mode the shell asks for after [`MODE`] is refused with `code`: the display's current
/// mode when the refusal is one a fallback answers ([`takes_current_mode`]) and the display has
/// one, else None — the shell ends with [`NO_GRAPHICS`], reporting `code`. When the fallback ask
/// is itself refused, its own code is what the shell reports.
pub fn fallback_mode(code: i32, current: Option<(u32, u32, u32)>) -> Option<(u32, u32, u32)> {
    if takes_current_mode(code) {
        current
    } else {
        None
    }
}

/// The runtime's exit code for a panic (the exe runtime's panic handler); no exit code of the
/// shell's own shares it.
pub const RUNTIME_PANIC: u32 = 3;

/// The shell's exit codes of its own, each with its message on the standard error. 0 is the
/// clean exit (the bar closed and the work area restored); [`RUNTIME_PANIC`] is the runtime's,
/// for a panic. No two meanings share a code:
///
/// - [`NO_GRAPHICS`] (1): the graphics mode cannot be set;
/// - [`NO_BAR`] (2): the bar's class cannot be registered or its window cannot be made;
/// - [`NO_RESERVATION`] (4): the work area cannot be read, reserved, restored or read back, or the
///   bar's rect cannot be read back;
/// - [`NO_QUEUE`] (5): the message queue cannot be read.
pub const NO_GRAPHICS: u32 = 1;
/// See [`NO_BAR`].
pub const NO_BAR: u32 = 2;
/// See [`NO_RESERVATION`].
pub const NO_RESERVATION: u32 = 4;
/// See [`NO_QUEUE`].
pub const NO_QUEUE: u32 = 5;

#[cfg(test)]
mod tests {
    use super::*;

    /// The screen the shell's boots run at, and the standard scheme's metrics the geometry is
    /// derived from (SM_CXEDGE 2, SM_CYEDGE 2, SM_CYSIZE 18, SM_CXDLGFRAME 3, SM_CYDLGFRAME 3,
    /// SM_CXBORDER 1, SM_CYBORDER 1).
    const SCREEN: Rect = Rect {
        left: 0,
        top: 0,
        right: 640,
        bottom: 480,
    };
    const EDGE: (i32, i32) = (2, 2);

    fn standard_size() -> (i32, i32) {
        let button = start_button_height(18, EDGE.1);
        (2 * (3 + 1), bar_thickness(button, 3, 1))
    }

    #[test]
    fn the_button_is_the_size_metric_plus_an_edge_on_each_side() {
        assert_eq!(start_button_height(18, 2), 22);
        assert_eq!(start_button_height(0, 0), 0);
    }

    #[test]
    fn the_thickness_is_the_button_plus_the_frame_strip() {
        // The standard scheme: the button's 22 plus 2 * (3 + 1).
        assert_eq!(bar_thickness(22, 3, 1), 30);
        assert_eq!(bar_thickness(0, 0, 0), 0);
    }

    #[test]
    fn a_bottom_dock_hangs_past_the_screen_on_its_three_undocked_sides() {
        let bar = stuck_rect(SCREEN, standard_size(), EDGE, Edge::Bottom);
        assert_eq!(
            bar,
            Rect {
                left: -2,
                top: 452,
                right: 642,
                bottom: 482
            }
        );
        assert_eq!(bar.height(), 30);
    }

    #[test]
    fn each_edge_is_cut_on_its_own_side_only() {
        let size = standard_size();
        assert_eq!(
            stuck_rect(SCREEN, size, EDGE, Edge::Top),
            Rect {
                left: -2,
                top: -2,
                right: 642,
                bottom: 28
            }
        );
        assert_eq!(
            stuck_rect(SCREEN, size, EDGE, Edge::Left),
            Rect {
                left: -2,
                top: -2,
                right: 6,
                bottom: 482
            }
        );
        assert_eq!(
            stuck_rect(SCREEN, size, EDGE, Edge::Right),
            Rect {
                left: 634,
                top: -2,
                right: 642,
                bottom: 482
            }
        );
    }

    #[test]
    fn a_bottom_bar_cuts_the_work_area_to_its_top_across_the_full_width() {
        let bar = stuck_rect(SCREEN, standard_size(), EDGE, Edge::Bottom);
        assert_eq!(
            subtract_bar(SCREEN, bar, Edge::Bottom),
            Rect {
                left: 0,
                top: 0,
                right: 640,
                bottom: 452
            }
        );
    }

    #[test]
    fn each_edge_subtracts_on_its_own_side() {
        let work = Rect {
            left: 10,
            top: 10,
            right: 630,
            bottom: 470,
        };
        // Each bar docked on the edge it is subtracted for.
        let top = Rect {
            left: 0,
            top: 0,
            right: 100,
            bottom: 30,
        };
        let left = Rect {
            left: 0,
            top: 0,
            right: 30,
            bottom: 480,
        };
        let right = Rect {
            left: 610,
            top: 0,
            right: 640,
            bottom: 480,
        };
        let bottom = Rect {
            left: 0,
            top: 400,
            right: 100,
            bottom: 480,
        };
        assert_eq!(subtract_bar(work, top, Edge::Top).top, 30);
        assert_eq!(subtract_bar(work, left, Edge::Left).left, 30);
        assert_eq!(subtract_bar(work, right, Edge::Right).right, 610);
        assert_eq!(subtract_bar(work, bottom, Edge::Bottom).bottom, 400);
        // A bar that does not reach past the work rect's side leaves it alone.
        let clear_of_bottom = Rect {
            left: 0,
            top: 470,
            right: 100,
            bottom: 480,
        };
        assert_eq!(subtract_bar(work, clear_of_bottom, Edge::Bottom), work);
        let clear_of_top = Rect {
            left: 0,
            top: 0,
            right: 100,
            bottom: 10,
        };
        assert_eq!(subtract_bar(work, clear_of_top, Edge::Top), work);
    }

    #[test]
    fn the_reduced_work_area_is_stable_when_published_again() {
        let bar = stuck_rect(SCREEN, standard_size(), EDGE, Edge::Bottom);
        let reduced = reduced_work_area(SCREEN, bar, Edge::Bottom);
        assert_eq!(subtract_bar(reduced, bar, Edge::Bottom), reduced);
        assert_eq!(reduced_work_area(SCREEN, bar, Edge::Bottom), reduced);
    }

    #[test]
    fn the_whole_plan_at_the_standard_scheme() {
        // 640x480, the standard scheme: the bar 30 thick on the bottom edge, its rect hanging 2
        // past the screen's left, right and bottom, and the work area cut to the bar's top.
        let size = standard_size();
        let bar = stuck_rect(SCREEN, size, EDGE, Edge::Bottom);
        let work = reduced_work_area(SCREEN, bar, Edge::Bottom);
        assert_eq!(
            (bar.left, bar.top, bar.right, bar.bottom),
            (-2, 452, 642, 482)
        );
        assert_eq!(
            (work.left, work.top, work.right, work.bottom),
            (0, 0, 640, 452)
        );
        assert_eq!(SCREEN.height() - work.height(), 28, "the visible strip");
    }

    #[test]
    fn only_a_missing_mode_takes_the_current_one() {
        assert!(takes_current_mode(DISP_CHANGE_BADMODE));
        assert!(!takes_current_mode(-1), "DISP_CHANGE_FAILED");
        assert!(!takes_current_mode(-5), "DISP_CHANGE_BADPARAM");
        assert!(!takes_current_mode(0));
    }

    #[test]
    fn the_fallback_ask_is_only_for_a_missing_mode() {
        let current = Some((1024, 768, 32));
        assert_eq!(fallback_mode(DISP_CHANGE_BADMODE, current), current);
        assert_eq!(fallback_mode(DISP_CHANGE_BADMODE, None), None);
        assert_eq!(fallback_mode(-1, current), None, "DISP_CHANGE_FAILED");
        assert_eq!(fallback_mode(-5, current), None, "DISP_CHANGE_BADPARAM");
    }

    #[test]
    fn a_negative_size_is_made_positive_before_the_cut() {
        let size = standard_size();
        assert_eq!(
            stuck_rect(SCREEN, (-size.0, -size.1), EDGE, Edge::Bottom),
            stuck_rect(SCREEN, size, EDGE, Edge::Bottom)
        );
        assert_eq!(
            stuck_rect(SCREEN, (size.0, -size.1), EDGE, Edge::Top),
            stuck_rect(SCREEN, size, EDGE, Edge::Top)
        );
        assert_eq!(
            stuck_rect(SCREEN, (-size.0, size.1), EDGE, Edge::Left),
            stuck_rect(SCREEN, size, EDGE, Edge::Left)
        );
    }

    #[test]
    fn the_work_area_is_restored_only_while_the_shells_own_still_stands() {
        let bar = stuck_rect(SCREEN, standard_size(), EDGE, Edge::Bottom);
        let published = reduced_work_area(SCREEN, bar, Edge::Bottom);
        // The work area still holds what the shell published: the pre-reservation rect returns.
        assert_eq!(restore_target(published, published, SCREEN), Some(SCREEN));
        // Another process has set the work area since: the shell leaves it alone.
        let other = Rect {
            left: 0,
            top: 0,
            right: 640,
            bottom: 400,
        };
        assert_eq!(restore_target(other, published, SCREEN), None);
        // A no-op publication (the published rect already the original) restores that rect.
        assert_eq!(restore_target(SCREEN, SCREEN, SCREEN), Some(SCREEN));
    }

    #[test]
    fn the_exit_codes_are_distinct_and_clear_the_runtime_panic_code() {
        let codes = [NO_GRAPHICS, NO_BAR, NO_RESERVATION, NO_QUEUE];
        for (index, code) in codes.iter().enumerate() {
            assert_ne!(*code, 0, "a failure code is never the clean exit");
            assert_ne!(
                *code, RUNTIME_PANIC,
                "no shell code shares the runtime's panic code"
            );
            for other in &codes[index + 1..] {
                assert_ne!(code, other, "no two meanings share a code");
            }
        }
    }
}
