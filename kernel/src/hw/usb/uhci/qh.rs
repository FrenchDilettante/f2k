//! The UHCI queue heads (QH) and the schedule's skeleton: where a transfer's TD chain hangs, how
//! it is published to the running controller and taken back, and how its completion is read off
//! the queue (UHCI 1.1 sections 3.2-3.4).
//!
//! The skeleton: every one of the frame list's 1,024 entries points at the control queue head,
//! whose horizontal link points at the bulk queue head, whose link terminates. So the controller
//! visits both queues in every frame (about once a millisecond), whichever frame it is in; an
//! interrupt queue can later be put in front of the control queue on the entries of its period.
//! Each queue head is a 16-byte slot of the TD array in the common buffer (slots [`QH_CONTROL`]
//! and [`QH_BULK`]), so it is 16-byte aligned, below 4 GiB and at a stable bus address like the
//! TDs; the chain area — the TD slots a transfer's chain is built in — follows them.
//!
//! A queue head is two link dwords: dword 0 the horizontal link to the next queue head, dword 1
//! the queue element link — the TD the controller runs next on this queue, or terminate when the
//! queue is empty. The controller runs the element TD; when it completes successfully, it writes
//! the TD's link into the element pointer (advancing the queue) and, the link carrying Vf, runs
//! the next TD in the same frame. A NAK, an error or a stall leaves the element pointer on the TD
//! — a NAKed TD stays active and is retried on the next frame, a failed one is retired and the
//! queue stops there — and so does a short packet on a TD carrying SPD.
//!
//! Publishing and taking back: a chain is fully built before the single volatile store of the
//! element pointer that makes it reachable ([`link`]); taking it back is the single store of
//! terminate ([`unlink`]). A transfer whose queue stopped early may still be in the controller's
//! hands in the frame it is unlinked in, so its TD slots and staging buffer are reused only once
//! the frame number has moved on (the controller's wait in `submit`). A transfer taken back
//! while its TDs are still active (cancelled, or failed because the controller stopped) is
//! abandoned ([`abandon`]): unlinked and its TDs made inactive, the element pointer checked
//! again once the frame has moved on ([`quiesce`]). The element pointer and the
//! TDs' status words are read with volatile loads, the poll ordered before the data copy-back by
//! an acquire fence.

use core::sync::atomic::{fence, Ordering};

use super::td::{self, Td};
use super::transfer::Pending;
use crate::hw::usb::{Completion, CompletionStatus};

/// The control queue head's slot in the TD array: every frame list entry points here.
pub const QH_CONTROL: usize = 0;
/// The bulk queue head's slot: the control queue head's horizontal link.
pub const QH_BULK: usize = 1;
/// The TD array's slots the queue heads take; the chain area starts after them.
pub const QH_SLOTS: usize = 2;

/// A link pointer to the queue head at bus address `bus` (Q set, terminate clear).
pub const fn qh_link(bus: u32) -> u32 {
    bus | td::LINK_QUEUE_HEAD
}

/// The bus address of TD array slot `slot`, the array at `tds_bus`.
pub const fn slot_bus(tds_bus: u32, slot: usize) -> u32 {
    tds_bus + (slot * td::TD_BYTES) as u32
}

/// The chain area's bus address: the first TD slot after the queue heads.
pub const fn chain_bus(tds_bus: u32) -> u32 {
    slot_bus(tds_bus, QH_SLOTS)
}

/// Load a queue head's element link pointer (its dword 1), which the controller writes as it
/// advances the queue: a volatile read.
pub fn element(qh: &Td) -> u32 {
    // SAFETY: the pointer comes from a live reference, so it is valid and aligned.
    unsafe { core::ptr::read_volatile(&raw const qh.control) }
}

/// Load a TD's control/status word, which the controller writes back as it retires the TD: a
/// volatile read, so the poll is neither elided nor merged with an earlier one.
fn load_control(td: &Td) -> u32 {
    // SAFETY: the pointer comes from a live reference, so it is valid and aligned.
    unsafe { core::ptr::read_volatile(&raw const td.control) }
}

/// Store a queue head's element link pointer: a volatile write, the one store that hands the
/// queue's TDs to the controller or takes them back.
fn store_element(qh: &mut Td, value: u32) {
    // SAFETY: the pointer comes from a live reference, so it is valid and aligned.
    unsafe { core::ptr::write_volatile(&raw mut qh.control, value) }
}

/// Lay the schedule's skeleton: the control queue head linked to the bulk one, both empty, and
/// every frame list entry pointing at the control queue head. Without a TD array to hold the
/// queue heads (a controller built with a frame list only), every entry terminates instead.
pub fn build_skeleton(entries: &mut [u32], tds: Option<&mut [Td]>, tds_bus: u32) {
    let Some(qhs) = tds.filter(|tds| tds.len() > QH_SLOTS) else {
        super::fill_frame_list(entries);
        return;
    };
    // Dwords 2-3 of a queue head are the driver's own; they stay zero.
    qhs[QH_BULK] = Td {
        link: td::LINK_TERMINATE,
        control: td::LINK_TERMINATE,
        token: 0,
        buffer: 0,
    };
    qhs[QH_CONTROL] = Td {
        link: qh_link(slot_bus(tds_bus, QH_BULK)),
        control: td::LINK_TERMINATE,
        token: 0,
        buffer: 0,
    };
    // The queue heads are in place before any entry makes them reachable.
    fence(Ordering::Release);
    let entry = qh_link(slot_bus(tds_bus, QH_CONTROL));
    for slot in entries.iter_mut() {
        // SAFETY: the pointer comes from a live reference, so it is valid and aligned.
        unsafe { core::ptr::write_volatile(slot, entry) };
    }
}

/// Hang `pending`'s built chain off its queue head: the release fence orders every store that
/// built the chain before the one volatile store of the element pointer that publishes it.
/// `tds` is the whole TD array (queue heads and chain area) at `tds_bus`.
pub fn link(tds: &mut [Td], tds_bus: u32, pending: &Pending) {
    let first = slot_bus(chain_bus(tds_bus), pending.first);
    fence(Ordering::Release);
    store_element(&mut tds[pending.queue], first);
}

/// Take the queue's chain back: the element pointer terminates again. The controller may still
/// be running a TD of it in the current frame; see the module's note on reuse.
pub fn unlink(tds: &mut [Td], queue: usize) {
    store_element(&mut tds[queue], td::LINK_TERMINATE);
}

/// Store a TD's control/status word: a volatile write, racing only the controller's own
/// write-back of the same word.
fn store_control(td: &mut Td, value: u32) {
    // SAFETY: the pointer comes from a live reference, so it is valid and aligned.
    unsafe { core::ptr::write_volatile(&raw mut td.control, value) }
}

/// Take back `pending`'s chain before it finished (a cancel, or a controller that stopped): the
/// element pointer terminates, then every TD of the chain is made inactive, so whatever the
/// controller does with the TD it may be running in this frame, it runs none of the chain
/// after it. Its completion, `status`, with the bytes the retired TDs moved; the queue counts
/// as stopped early (the TD slots wait for the frame boundary before reuse).
///
/// Why both stores: a controller that read the element pointer before the unlink and is
/// running TD `k` writes the queue head's element pointer back when TD `k` succeeds — to TD
/// `k + 1`, undoing the unlink. With TD `k + 1` inactive, that element runs nothing; the
/// controller's other write-back, of TD `k`'s own status, may set TD `k` active again (a NAK),
/// but no element pointer reaches TD `k` any more. [`quiesce`] repairs the element pointers
/// once the frame has moved on.
pub fn abandon(tds: &mut [Td], pending: &Pending, status: CompletionStatus) -> Done {
    unlink(tds, pending.queue);
    let chain = &mut tds[QH_SLOTS..];
    for td in &mut chain[pending.first..=pending.last] {
        let control = load_control(td);
        store_control(td, control & !td::CTL_ACTIVE);
    }
    // The lengths are read after the stores; nothing is copied back from an abandoned transfer.
    fence(Ordering::Acquire);
    finish(chain, pending, status, true)
}

/// After the frame an abandoned chain was taken back in has passed, with no transfer
/// outstanding: whether a queue head's element pointer was written back to a TD by the
/// controller (see [`abandon`]). If so it is terminated again and the chain area's TDs made
/// inactive, and the caller waits for one more frame boundary before reusing the slots: each
/// such write-back follows a TD that completed, so the repair converges within the chain's
/// length (in practice once).
pub fn quiesce(tds: &mut [Td]) -> bool {
    let relinked = [QH_CONTROL, QH_BULK]
        .into_iter()
        .filter(|&queue| element(&tds[queue]) & td::LINK_TERMINATE == 0)
        .count();
    if relinked == 0 {
        return false;
    }
    unlink(tds, QH_CONTROL);
    unlink(tds, QH_BULK);
    for td in &mut tds[QH_SLOTS..] {
        let control = load_control(td);
        store_control(td, control & !td::CTL_ACTIVE);
    }
    true
}

/// A finished transfer: its completion, and whether its queue stopped before the chain's end (an
/// error, a stall, a short packet), so the controller may still be looking at its TDs in the
/// frame it is unlinked in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Done {
    pub completion: Completion,
    pub stopped: bool,
}

/// Read `pending`'s completion off its queue, None while it is still running. Done when the
/// element pointer terminates (every TD completed), or it rests on a TD that retired with an
/// error or stall, or on an IN TD that retired short. A short control data stage is not done:
/// the element pointer is moved on to the STATUS TD, which the controller then runs (the status
/// stage must follow a short data stage, USB 2.0 section 8.5.3.2). A TD the element pointer
/// rests on that is still active — not yet run, or NAKed and waiting for the next frame — is not
/// done; nor is one that retired cleanly at full length (the controller is about to advance).
pub fn poll(tds: &mut [Td], tds_bus: u32, pending: &Pending) -> Option<Done> {
    let (qhs, chain) = tds.split_at_mut(QH_SLOTS);
    let element = element(&qhs[pending.queue]);
    let done = if element & td::LINK_TERMINATE != 0 {
        finish(chain, pending, CompletionStatus::Completed, false)
    } else {
        match index_of(element, chain_bus(tds_bus), pending) {
            // The element pointer left the chain: nothing the driver linked; fail the transfer.
            None => finish(chain, pending, CompletionStatus::Error, true),
            Some(index) => {
                let control = load_control(&chain[index]);
                if !td::is_retired(control) {
                    return None;
                }
                if control & td::CTL_ERROR_MASK != 0 {
                    finish(chain, pending, td::status_of(control), true)
                } else if td::is_short(control, chain[index].token) {
                    if !pending.bulk && index != pending.last {
                        store_element(
                            &mut qhs[pending.queue],
                            slot_bus(chain_bus(tds_bus), pending.last),
                        );
                        return None;
                    }
                    finish(chain, pending, CompletionStatus::Completed, true)
                } else {
                    return None;
                }
            }
        }
    };
    // The completion was read off the controller's writes; the data copy-back comes after it.
    fence(Ordering::Acquire);
    Some(done)
}

/// The chain index the element pointer `element` names, if it is a TD of `pending`'s chain.
fn index_of(element: u32, chain_bus: u32, pending: &Pending) -> Option<usize> {
    if element & td::LINK_QUEUE_HEAD != 0 {
        return None;
    }
    let offset = (element & !0xF).checked_sub(chain_bus)?;
    let index = (offset as usize) / td::TD_BYTES;
    (pending.first..=pending.last)
        .contains(&index)
        .then_some(index)
}

/// The finished transfer's completion: how much data moved, read off the retired TDs' actual
/// lengths (a TD still active never ran and counts as zero) — a control transfer's DATA stage
/// TD, or the sum of a bulk transfer's TDs.
fn finish(chain: &[Td], pending: &Pending, status: CompletionStatus, stopped: bool) -> Done {
    let moved = |index: usize| td::actual_len(load_control(&chain[index]));
    let transferred = if pending.bulk {
        (pending.first..=pending.last).map(moved).sum::<u32>()
    } else {
        pending.data_td.map_or(0, moved)
    };
    Done {
        completion: Completion {
            address: pending.address,
            endpoint: pending.endpoint,
            status,
            transferred: transferred.min(pending.data_len),
        },
        stopped,
    }
}

#[cfg(test)]
mod tests {
    use super::super::transfer;
    use super::super::{ENTRY_TERMINATE, FRAME_LIST_ENTRIES, TD_SLOTS};
    use super::*;
    use crate::hw::usb::{Transfer, Urb};

    const TDS_BUS: u32 = 0x0050_1000;
    const DATA_BUS: u32 = 0x0050_2000;

    /// Retire `td` the way the controller does: clear the active bit and write the bytes it
    /// moved into the control/status word's actual length field; the token is left alone.
    fn retire(td: &mut Td, bytes: u32) {
        td.control =
            (td.control & !(td::CTL_ACTIVE | td::CTL_ACTLEN_MASK)) | td::actlen_field(bytes);
    }

    /// Build `urb`'s chain in a fresh skeleton's chain area and link it: the TD array and the
    /// pending transfer.
    fn linked(urb: &Urb<'_>) -> ([Td; TD_SLOTS], Pending) {
        let mut entries = [0u32; FRAME_LIST_ENTRIES];
        let mut tds = [Td::default(); TD_SLOTS];
        let mut data = [0u8; 1024];
        build_skeleton(&mut entries, Some(&mut tds), TDS_BUS);
        let chain = &mut tds[QH_SLOTS..];
        let pending = if transfer::is_control(urb) {
            transfer::build_control_chain(urb, chain, chain_bus(TDS_BUS), &mut data, DATA_BUS)
        } else {
            transfer::build_bulk_chain(urb, chain, chain_bus(TDS_BUS), &mut data, DATA_BUS, false)
        }
        .expect("the chain fits");
        link(&mut tds, TDS_BUS, &pending);
        (tds, pending)
    }

    /// The controller completes the queue's TD `index` and advances the element pointer to its
    /// link, as it does on success.
    fn advance(tds: &mut [Td], pending: &Pending, index: usize, bytes: u32) {
        retire(&mut tds[QH_SLOTS + index], bytes);
        tds[pending.queue].control = tds[QH_SLOTS + index].link & !td::LINK_DEPTH_FIRST;
    }

    /// The skeleton: every entry points at the control queue head (Q set), whose horizontal link
    /// is the bulk queue head, whose link terminates; both queues empty, 16-byte aligned, ahead
    /// of the chain area. Without a TD array every entry terminates.
    #[test]
    fn the_skeleton_points_every_frame_at_the_control_then_bulk_queue() {
        let mut entries = [0u32; FRAME_LIST_ENTRIES];
        let mut tds = [Td::default(); TD_SLOTS];
        build_skeleton(&mut entries, Some(&mut tds), TDS_BUS);
        assert!(entries
            .iter()
            .all(|&entry| entry == TDS_BUS | td::LINK_QUEUE_HEAD));
        assert_eq!(tds[QH_CONTROL].link, (TDS_BUS + 16) | td::LINK_QUEUE_HEAD);
        assert_eq!(tds[QH_BULK].link, td::LINK_TERMINATE);
        assert_eq!(element(&tds[QH_CONTROL]), td::LINK_TERMINATE);
        assert_eq!(element(&tds[QH_BULK]), td::LINK_TERMINATE);
        assert_eq!(slot_bus(TDS_BUS, QH_BULK) % 16, 0);
        assert_eq!(chain_bus(TDS_BUS), TDS_BUS + 32);

        let mut entries = [0u32; FRAME_LIST_ENTRIES];
        build_skeleton(&mut entries, None, TDS_BUS);
        assert!(entries.iter().all(|&entry| entry == ENTRY_TERMINATE));
    }

    /// Linking stores the chain's first TD into its queue's element pointer (a TD link: Q and
    /// terminate clear); unlinking terminates it again. The other queue is untouched.
    #[test]
    fn link_publishes_the_chain_and_unlink_takes_it_back() {
        let urb = Urb {
            address: 1,
            endpoint: 0x82,
            transfer: Transfer::Out(&[0u8; 31]),
        };
        let (mut tds, pending) = linked(&urb);
        assert_eq!(element(&tds[QH_BULK]), chain_bus(TDS_BUS));
        assert_eq!(element(&tds[QH_CONTROL]), td::LINK_TERMINATE);
        unlink(&mut tds, QH_BULK);
        assert_eq!(element(&tds[QH_BULK]), td::LINK_TERMINATE);
        assert_eq!(pending.queue, QH_BULK);
    }

    /// A control transfer: not done while the element pointer rests on an active TD (one the
    /// device NAKs stays active, its NAK bit set); done, not stopped, once the controller ran
    /// the queue dry — a NAK bit left on a completed TD is no error.
    #[test]
    fn a_control_transfer_completes_when_its_queue_runs_dry() {
        let mut buffer = [0u8; 8 + 18];
        buffer[..8].copy_from_slice(&[0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 0x12, 0x00]);
        let urb = Urb {
            address: 5,
            endpoint: 0,
            transfer: Transfer::In(&mut buffer),
        };
        let (mut tds, pending) = linked(&urb);
        assert_eq!(poll(&mut tds, TDS_BUS, &pending), None);
        advance(&mut tds, &pending, 0, 8);
        // The device NAKs the data stage: the TD stays active, the NAK bit set.
        tds[QH_SLOTS + 1].control |= td::CTL_NAKED;
        assert_eq!(poll(&mut tds, TDS_BUS, &pending), None, "a NAK is not done");
        // It answers on a later frame; the NAK bit stays set on the retired TD.
        advance(&mut tds, &pending, 1, 18);
        assert_ne!(tds[QH_SLOTS + 1].control & td::CTL_NAKED, 0);
        assert_eq!(poll(&mut tds, TDS_BUS, &pending), None);
        advance(&mut tds, &pending, 2, 0);
        let done = poll(&mut tds, TDS_BUS, &pending).expect("the queue ran dry");
        assert!(!done.stopped);
        assert_eq!(done.completion.status, CompletionStatus::Completed);
        assert_eq!(done.completion.transferred, 18);
        assert_eq!(done.completion.address, 5);
    }

    /// A TD that retired cleanly at full length while the element pointer still rests on it is
    /// the moment before the controller advances: not done. A TD that retired with an error bit
    /// stops the queue: done, stopped, with its status.
    #[test]
    fn a_failed_td_stops_the_queue_and_a_clean_one_is_not_yet_done() {
        let urb = Urb {
            address: 2,
            endpoint: 0x02,
            transfer: Transfer::Out(&[0u8; 512]),
        };
        let (mut tds, pending) = linked(&urb);
        retire(&mut tds[QH_SLOTS], 256);
        assert_eq!(poll(&mut tds, TDS_BUS, &pending), None, "about to advance");
        tds[pending.queue].control = tds[QH_SLOTS].link & !td::LINK_DEPTH_FIRST;
        retire(&mut tds[QH_SLOTS + 1], 0);
        tds[QH_SLOTS + 1].control |= td::CTL_STALLED;
        let done = poll(&mut tds, TDS_BUS, &pending).expect("the stall stopped the queue");
        assert!(done.stopped);
        assert_eq!(done.completion.status, CompletionStatus::Stalled);
        assert_eq!(done.completion.transferred, 256);
    }

    /// A short bulk IN stops the queue on the short TD: done, stopped, the bytes received
    /// summed, the TDs after it never run.
    #[test]
    fn a_short_bulk_in_is_done_where_the_queue_stopped() {
        let mut buffer = [0u8; 512];
        let urb = Urb {
            address: 3,
            endpoint: 0x81,
            transfer: Transfer::In(&mut buffer),
        };
        let (mut tds, pending) = linked(&urb);
        retire(&mut tds[QH_SLOTS], 100);
        let done = poll(&mut tds, TDS_BUS, &pending).expect("the short packet stopped it");
        assert!(done.stopped);
        assert_eq!(done.completion.status, CompletionStatus::Completed);
        assert_eq!(done.completion.transferred, 100);
        assert!(!td::is_retired(tds[QH_SLOTS + 1].control));
    }

    /// A short control data stage moves the element pointer on to the STATUS TD (not done);
    /// once the status stage completes, the transfer is done with the short length.
    #[test]
    fn a_short_control_data_stage_still_runs_its_status_stage() {
        let mut buffer = [0u8; 8 + 64];
        buffer[..8].copy_from_slice(&[0x80, 0x06, 0x00, 0x02, 0x00, 0x00, 0x40, 0x00]);
        let urb = Urb {
            address: 4,
            endpoint: 0,
            transfer: Transfer::In(&mut buffer),
        };
        let (mut tds, pending) = linked(&urb);
        advance(&mut tds, &pending, 0, 8);
        retire(&mut tds[QH_SLOTS + 1], 9);
        assert_eq!(
            poll(&mut tds, TDS_BUS, &pending),
            None,
            "the status stage runs"
        );
        assert_eq!(
            element(&tds[QH_CONTROL]),
            slot_bus(chain_bus(TDS_BUS), 2),
            "the queue moved on to the STATUS TD"
        );
        assert_eq!(
            poll(&mut tds, TDS_BUS, &pending),
            None,
            "STATUS still active"
        );
        advance(&mut tds, &pending, 2, 0);
        let done = poll(&mut tds, TDS_BUS, &pending).expect("the status stage completed");
        assert!(!done.stopped);
        assert_eq!(done.completion.transferred, 9);
    }

    /// Abandoning a chain mid-run: the element pointer terminates, every TD of the chain is
    /// inactive, the completion carries the bytes the retired TDs moved. A controller write-back
    /// that re-linked the queue after the unlink (the TD it was running completed) is found
    /// and undone by [`quiesce`]; with nothing re-linked it reports nothing to repair.
    #[test]
    fn an_abandoned_chain_runs_nothing_more() {
        let urb = Urb {
            address: 2,
            endpoint: 0x02,
            transfer: Transfer::Out(&[0u8; 768]),
        };
        let (mut tds, pending) = linked(&urb);
        advance(&mut tds, &pending, 0, 256);
        tds[QH_SLOTS + 1].control |= td::CTL_NAKED;
        let done = abandon(&mut tds, &pending, CompletionStatus::Cancelled);
        assert!(done.stopped);
        assert_eq!(done.completion.status, CompletionStatus::Cancelled);
        assert_eq!(done.completion.transferred, 256);
        assert_eq!(element(&tds[QH_BULK]), td::LINK_TERMINATE);
        for index in pending.first..=pending.last {
            assert!(td::is_retired(tds[QH_SLOTS + index].control), "TD {index}");
        }
        assert!(!quiesce(&mut tds), "nothing re-linked");

        // The controller was running TD 1 at the unlink: it completes, and its write-back
        // points the queue at TD 2 (inactive) and may mark TD 1 active again.
        tds[QH_BULK].control = slot_bus(chain_bus(TDS_BUS), 2);
        tds[QH_SLOTS + 1].control |= td::CTL_ACTIVE;
        assert!(quiesce(&mut tds), "the write-back was undone");
        assert_eq!(element(&tds[QH_BULK]), td::LINK_TERMINATE);
        assert!(tds[QH_SLOTS..].iter().all(|td| td::is_retired(td.control)));
        assert!(!quiesce(&mut tds));
    }

    /// An element pointer outside the chain (nothing the driver linked) fails the transfer.
    #[test]
    fn an_element_outside_the_chain_fails_the_transfer() {
        let urb = Urb {
            address: 1,
            endpoint: 0x02,
            transfer: Transfer::Out(&[0u8; 8]),
        };
        let (mut tds, pending) = linked(&urb);
        tds[QH_BULK].control = slot_bus(chain_bus(TDS_BUS), 5);
        let done = poll(&mut tds, TDS_BUS, &pending).expect("failed");
        assert_eq!(done.completion.status, CompletionStatus::Error);
        assert!(done.stopped);
        tds[QH_BULK].control = qh_link(TDS_BUS);
        assert!(poll(&mut tds, TDS_BUS, &pending).is_some_and(|done| done.stopped));
    }
}
