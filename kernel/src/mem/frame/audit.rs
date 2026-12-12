// Not yet wired into a caller; consumed as the slices land.
#![allow(dead_code)]
//! The consistency audit: every invariant the database keeps silently, checked in one walk per
//! list.

use super::super::phys::Pfn;
use super::{FrameDb, FrameHooks, FrameState};

/// Ways the frame database can be internally inconsistent; reported by [`FrameDb::audit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditError {
    /// A list link points outside the valid frame range.
    FrameOutOfRange { frame: Pfn },
    /// A list chain does not terminate (cycle or broken link).
    ChainDoesNotTerminate { state: FrameState },
    /// The list total disagrees with its chain length.
    TotalMismatch { state: FrameState },
    /// The list head/tail links disagree with the chain ends.
    HeadTailMismatch { state: FrameState },
    /// A chain's backward links disagree with its forward links.
    PrevLinkMismatch { state: FrameState },
    /// A listed frame's state does not name the list it is on.
    StateMismatch { frame: Pfn },
    /// The available counter is not the sum of the available lists.
    AvailableMismatch,
    /// The transition tallies are not the sum of the transition lists.
    TallyMismatch,
    /// A list head is not the head of its own color chain.
    BucketHeadMismatch { state: FrameState },
    /// A color chain is not the color-matching subsequence of its list.
    ColorChainMismatch { state: FrameState },
}

impl<H: FrameHooks> FrameDb<H> {
    /// Check every invariant the database maintains silently. Returns `Ok(())` when they all hold,
    /// or the first violation found.
    ///
    /// Per list: the chain terminates without cycles or out-of-range frames, the total equals the
    /// chain length, head and tail links match the chain ends, backward links mirror forward links,
    /// and every listed frame's state names its list. Globally: the available counter equals the
    /// sum of the available lists, the transition tallies equal the sum of the transition lists,
    /// each list head is its color-chain head, and every color chain is the color-matching
    /// subsequence of its list.
    ///
    /// Allocation-free, and one walk per list (per [`AUDIT_COLOR_GROUP`] colors, for the colored
    /// ones), whatever the number of colors: the teardown audit runs it after every process, over
    /// every free frame. The backward links are checked link by link on the forward walk (each
    /// frame names the one before it as its predecessor, the first frame none), which makes the
    /// backward walk from the tail the forward one reversed, so it is not walked again. Each color
    /// chain is checked on the same walk: a listed frame is the head of its color's chain when it
    /// is the first of that color on the list, otherwise the color chain's successor of the last
    /// one; the last of each color ends its chain, at the chain's tail. A color chain's mismatch is
    /// reported after the global counters, as the separate color walks did.
    pub fn audit(&self) -> Result<(), AuditError> {
        let states = [
            FrameState::Zeroed,
            FrameState::Free,
            FrameState::Standby,
            FrameState::Modified,
            FrameState::ModifiedNoWrite,
            FrameState::Bad,
        ];

        // The first color-chain violation, reported once the lists' and the counters' checks hold.
        let mut color_error: Option<AuditError> = None;
        for &state in &states {
            let colored = matches!(state, FrameState::Zeroed | FrameState::Free);
            if colored && color_error.is_none() {
                // The list head must be its own chain head.
                if let Some(h) = self.list(state).head {
                    let head_color = self.color_of(h);
                    if self.buckets.inner[Self::color_table(state)][head_color].head != Some(h) {
                        color_error = Some(AuditError::BucketHeadMismatch { state });
                    }
                }
            }
            // The first walk checks the list itself and its first group of colors; a database of
            // more colors than a group walks the list again for each further group.
            let groups = if colored {
                self.colors.div_ceil(AUDIT_COLOR_GROUP)
            } else {
                1
            };
            for group in 0..groups {
                let colors = if colored {
                    let first = group * AUDIT_COLOR_GROUP;
                    first..self.colors.min(first + AUDIT_COLOR_GROUP)
                } else {
                    0..0
                };
                let found = self.audit_list(state, colors)?;
                if color_error.is_none() {
                    color_error = found;
                }
            }
        }

        // Global counters.
        if self.available != self.zeroed.total + self.free.total + self.standby.total {
            return Err(AuditError::AvailableMismatch);
        }
        self.assert_tallies();

        color_error.map_or(Ok(()), Err)
    }

    /// One forward walk of `state`'s list: its structure (see [`FrameDb::audit`]), an `Err`, and
    /// the chains of the colors in `colors` against it, the first mismatch found (none when they
    /// hold), which the caller reports after the global counters.
    ///
    /// Each frame's entry is read once: its predecessor link must name the frame the walk came
    /// from (none for the head), and for a frame of a checked color, the chain must have led to it
    /// (the color's chain head for the first frame of its color, the previous one's chain link
    /// after).
    fn audit_list(
        &self,
        state: FrameState,
        colors: core::ops::Range<usize>,
    ) -> Result<Option<AuditError>, AuditError> {
        let list = self.list(state);
        let table = if colors.is_empty() {
            0
        } else {
            Self::color_table(state)
        };
        // Per color of the group: the frame its chain leads to next (its head, before the walk
        // has seen a frame of the color), and the last frame of the color the walk has seen.
        let mut expected: [Option<Pfn>; AUDIT_COLOR_GROUP] = [None; AUDIT_COLOR_GROUP];
        let mut last_of_color: [Option<Pfn>; AUDIT_COLOR_GROUP] = [None; AUDIT_COLOR_GROUP];
        for color in colors.clone() {
            expected[color - colors.start] = self.buckets.inner[table][color].head;
        }
        let mut color_error = None;

        let mut count = 0u32;
        let mut previous: Option<Pfn> = None;
        let mut cur = list.head;
        while let Some(f) = cur {
            if f == Pfn::ZERO || f.index() >= self.frames.len() {
                return Err(AuditError::FrameOutOfRange { frame: f });
            }
            let entry = &self.frames[f.index()];
            if entry.state != state {
                return Err(AuditError::StateMismatch { frame: f });
            }
            count += 1;
            if count > self.frames.len() as u32 {
                return Err(AuditError::ChainDoesNotTerminate { state });
            }
            if entry.prev.get() != previous {
                return Err(match previous {
                    None => AuditError::HeadTailMismatch { state },
                    Some(_) => AuditError::PrevLinkMismatch { state },
                });
            }
            let color = self.color_of(f);
            if colors.contains(&color) {
                let slot = color - colors.start;
                if expected[slot] != Some(f) {
                    color_error.get_or_insert(AuditError::ColorChainMismatch { state });
                }
                expected[slot] = entry.next_color.get();
                last_of_color[slot] = Some(f);
            }
            previous = Some(f);
            cur = entry.next.get();
        }
        if count != list.total {
            return Err(AuditError::TotalMismatch { state });
        }
        if list.head.is_some() != list.tail.is_some() || list.tail != previous {
            return Err(AuditError::HeadTailMismatch { state });
        }

        // Each color's chain ends with its last frame on the list, at the chain's tail (an empty
        // chain for a color the list has none of).
        for color in colors.clone() {
            let slot = color - colors.start;
            if expected[slot].is_some()
                || self.buckets.inner[table][color].tail != last_of_color[slot]
            {
                color_error.get_or_insert(AuditError::ColorChainMismatch { state });
            }
        }
        Ok(color_error)
    }
}

/// How many colors one walk of a colored list checks the chains of ([`FrameDb::audit`]): the
/// default database's colors in one walk, with a small fixed array on the stack.
const AUDIT_COLOR_GROUP: usize = 64;

#[cfg(test)]
mod tests {
    use FrameState::*;

    use super::super::testkit::*;
    use super::super::*;
    use super::*;

    #[test]
    fn audit_detects_corruption() {
        let mut db = new_db();
        release_all(&mut db, Free, &[5, 9]);
        db.available += 1;
        assert_eq!(db.audit(), Err(AuditError::AvailableMismatch));
        db.available -= 1;
        db.free.total = 5;
        assert_eq!(db.audit(), Err(AuditError::TotalMismatch { state: Free }));
        db.free.total = 2;
        db.entry_mut(Pfn::new(9)).state = Zeroed;
        assert_eq!(
            db.audit(),
            Err(AuditError::StateMismatch { frame: Pfn::new(9) })
        );
        db.entry_mut(Pfn::new(9)).state = Free;
        assert_eq!(db.audit(), Ok(()));
    }

    #[test]
    fn audit_detects_broken_links() {
        let mut db = new_db();
        release_all(&mut db, Standby, &[5, 9, 13]);
        assert_eq!(db.audit(), Ok(()));
        // A successor that does not name its predecessor.
        db.entry_mut(Pfn::new(13)).prev = Link::from(Some(Pfn::new(5)));
        assert_eq!(
            db.audit(),
            Err(AuditError::PrevLinkMismatch { state: Standby })
        );
        db.entry_mut(Pfn::new(13)).prev = Link::from(Some(Pfn::new(9)));
        // A head with a predecessor.
        db.entry_mut(Pfn::new(5)).prev = Link::from(Some(Pfn::new(13)));
        assert_eq!(
            db.audit(),
            Err(AuditError::HeadTailMismatch { state: Standby })
        );
        db.entry_mut(Pfn::new(5)).prev = Link::NONE;
        // A tail that is not the chain's end.
        db.standby.tail = Some(Pfn::new(9));
        assert_eq!(
            db.audit(),
            Err(AuditError::HeadTailMismatch { state: Standby })
        );
        db.standby.tail = Some(Pfn::new(13));
        // A cycle.
        db.entry_mut(Pfn::new(13)).next = Link::from(Some(Pfn::new(5)));
        assert!(db.audit().is_err());
        db.entry_mut(Pfn::new(13)).next = Link::NONE;
        assert_eq!(db.audit(), Ok(()));
    }

    #[test]
    fn audit_detects_broken_color_chains() {
        let mut db = new_db();
        // Colors 1 and 2 of 4: 5, 9, 13 share color 1.
        release_all(&mut db, Free, &[5, 6, 9, 13]);
        assert_eq!(db.audit(), Ok(()));
        let chains = FrameDb::<RecordingHooks>::color_table(Free);
        // A chain that skips a frame of its color.
        db.entry_mut(Pfn::new(5)).next_color = Link::from(Some(Pfn::new(13)));
        assert_eq!(
            db.audit(),
            Err(AuditError::ColorChainMismatch { state: Free })
        );
        db.entry_mut(Pfn::new(5)).next_color = Link::from(Some(Pfn::new(9)));
        // A chain that runs on past its color's last frame.
        db.entry_mut(Pfn::new(13)).next_color = Link::from(Some(Pfn::new(6)));
        assert_eq!(
            db.audit(),
            Err(AuditError::ColorChainMismatch { state: Free })
        );
        db.entry_mut(Pfn::new(13)).next_color = Link::NONE;
        // A chain tail that is not its color's last frame.
        db.buckets.inner[chains][1].tail = Some(Pfn::new(9));
        assert_eq!(
            db.audit(),
            Err(AuditError::ColorChainMismatch { state: Free })
        );
        db.buckets.inner[chains][1].tail = Some(Pfn::new(13));
        // A chain for a color the list has none of.
        db.buckets.inner[chains][3].head = Some(Pfn::new(6));
        assert_eq!(
            db.audit(),
            Err(AuditError::ColorChainMismatch { state: Free })
        );
        db.buckets.inner[chains][3].head = None;
        // A list head that does not head its chain.
        db.buckets.inner[chains][1].head = Some(Pfn::new(9));
        assert_eq!(
            db.audit(),
            Err(AuditError::BucketHeadMismatch { state: Free })
        );
        db.buckets.inner[chains][1].head = Some(Pfn::new(5));
        assert_eq!(db.audit(), Ok(()));
    }

    #[test]
    fn audit_checks_colors_past_one_walks_group() {
        // More colors than one walk checks: the chains of the later groups are walked too.
        let colors = 2 * AUDIT_COLOR_GROUP;
        let table: &'static mut [FrameEntry] =
            Box::leak(vec![FrameEntry::new(); 4 * colors].into_boxed_slice());
        let buckets: &'static mut ColorTables = Box::leak(Box::new(ColorTables::new()));
        let mut db = FrameDb::new(table, buckets, colors, RecordingHooks::default());
        let late = (AUDIT_COLOR_GROUP + 3) as u32;
        for f in [late, late + colors as u32, 1, late + 2 * colors as u32] {
            db.release(Pfn::new(f), Zeroed);
        }
        assert_eq!(db.audit(), Ok(()));
        let chains = FrameDb::<RecordingHooks>::color_table(Zeroed);
        db.buckets.inner[chains][late as usize].tail = Some(Pfn::new(late));
        assert_eq!(
            db.audit(),
            Err(AuditError::ColorChainMismatch { state: Zeroed })
        );
    }

    #[test]
    fn audit_passes_after_mixed_operations() {
        let mut db = new_db();
        release_all(&mut db, Zeroed, &[6]);
        release_all(&mut db, Free, &[5, 9, 13]);
        release_all(&mut db, Standby, &[10, 14]);
        release_all(&mut db, Modified, &[18]);
        release_all(&mut db, ModifiedNoWrite, &[22]);
        release_all(&mut db, Bad, &[26]);
        assert_eq!(db.allocate_zeroed(1), Pfn::new(6));
        assert_eq!(db.allocate(1), Pfn::new(5));
        assert_eq!(db.allocate_zeroed(1), Pfn::new(9));
        db.take(Pfn::new(13));
        db.unlink(Pfn::new(14));
        assert_eq!(db.allocate_zeroed(0), Pfn::new(10));
        assert_eq!(db.hooks.zeroed, pfns(&[9, 10]));
        assert_eq!(db.hooks.restored, pfns(&[10]));
        assert_eq!(db.available(), 0);
        assert_eq!(db.list_total(Modified), 1);
        assert_eq!(db.list_total(Bad), 1);
        assert_eq!(db.audit(), Ok(()));
    }
}
