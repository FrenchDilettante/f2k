//! Transfer submission for UHCI: building a transfer's TD chain in the schedule's common buffer
//! (the chain area after the queue heads, [`super::qh`]), and copying an IN transfer's data back
//! once the chain completed. Hanging the chain off its queue head and reading the completion back
//! are [`super::qh`]'s.
//!
//! Two transfer shapes run:
//!
//! - control (endpoint 0): the URB's buffer carries the whole control transfer — bytes 0..8 the
//!   8-byte SETUP packet, the rest the DATA stage (filled by the device for an IN transfer, sent by
//!   the host for an OUT transfer). A buffer of exactly 8 bytes is a no-data control transfer
//!   (SETUP + STATUS only). [`build_control_chain`] builds the SETUP/DATA/STATUS chain.
//! - bulk (any other endpoint): the URB's buffer is pure data, staged whole and split into TDs of
//!   at most [`BULK_TD_BYTES`] each. [`build_bulk_chain`] builds the chain, starting each TD's data
//!   toggle where `toggle_start` says (the caller tracks the endpoint's toggle per packet across
//!   transfers).
//!
//! Every chain is linked depth first (each TD's link carries Vf), so the controller runs the
//! queue's TDs back to back within a frame, and every IN data TD carries SPD, so a short packet
//! stops the queue there (UHCI 1.1 sections 3.2.1-3.2.2). Each TD is built by [`chain_td`] from
//! its token and buffer alone, so a chain of one packet per TD is a change to the builders' split
//! only.
//!
//! Nothing borrowed from the URB is stored past [`HostController::submit`]: the IN data
//! stage's destination is handed to [`HostController::poll_completion`] as a plain slice at
//! the poll, so safe code cannot leave a stale destination behind (the caller holds the
//! buffer across the submit→poll sequence).

use super::qh;
use super::td;
use crate::hw::usb::{Completion, CompletionStatus, Transfer, Urb, UrbError};

/// The SETUP packet's size in bytes: the first 8 bytes of a control transfer's buffer.
pub const SETUP_BYTES: usize = 8;
/// The TD slots one control transfer uses in the chain area: SETUP, DATA, STATUS.
pub const CHAIN_TDS: usize = 3;

/// One bulk TD's maximum data: a full-speed bulk endpoint's packet is at most
/// [`BULK_PACKET`] bytes, and 256 bytes is four of them, so every full TD moves an even
/// number of packets and the endpoint's data toggle survives each chunk unchanged.
pub const BULK_TD_BYTES: usize = 256;
/// A full-speed bulk endpoint's maximum packet size (what a device on a UHCI root port or a
/// full-speed hub carries).
pub const BULK_PACKET: u32 = 64;

/// One outstanding transfer: which queue its TD chain hangs off, where the chain sits, and how
/// to read its completion. The TD indexes count from the chain area's start (the TD slot right
/// after the queue heads).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pending {
    /// The device address the transfer runs on.
    pub address: u8,
    /// The endpoint it runs on (0 for a control transfer).
    pub endpoint: u8,
    /// The queue head slot the chain hangs off ([`qh::QH_CONTROL`] or [`qh::QH_BULK`]).
    pub queue: usize,
    /// The chain's first TD index in the chain area.
    pub first: usize,
    /// The DATA stage TD's index, for a control transfer with a data stage (None for a bulk
    /// transfer, whose every TD carries data, and for a no-data control transfer).
    pub data_td: Option<usize>,
    /// The chain's last TD index (the STATUS TD for a control transfer).
    pub last: usize,
    /// The data stage's length in bytes (the whole buffer for a bulk transfer).
    pub data_len: u32,
    /// Whether the transfer is bulk (every TD in the chain is a data stage).
    pub bulk: bool,
}

/// Whether the URB is a control transfer: endpoint number 0.
pub const fn is_control(urb: &Urb<'_>) -> bool {
    urb.endpoint & 0x0F == 0
}

/// Whether the URB is a bulk transfer this slice runs: any endpoint but the control one.
/// Interrupt and isochronous endpoints are the later slices; they share the bulk shape's TD
/// chain here only because nothing drives them yet.
pub const fn is_bulk(urb: &Urb<'_>) -> bool {
    urb.endpoint & 0x0F != 0
}

/// How many max-packet packets `len` bytes of bulk data take.
pub const fn bulk_packets(len: u32) -> u32 {
    len.div_ceil(BULK_PACKET)
}

/// TD `i` of an `count`-TD chain at bus address `tds_bus`, carrying `token` and pointing at
/// `buffer`: active, three retries, the actual length at its zero encoding (the controller
/// overwrites it when it retires the TD, so a TD that never ran reads back as zero bytes),
/// linked depth first to TD `i + 1` or terminating the chain (with IOC) when it is the last, and
/// with SPD when it is an IN TD that moves data (a short packet stops the queue there).
fn chain_td(i: usize, count: usize, tds_bus: u32, token: u32, buffer: u32) -> td::Td {
    let last = i + 1 == count;
    let data_in = token & 0xFF == td::PID_IN && td::maxlen_field(token) != td::MAXLEN_ZERO;
    td::Td {
        link: if last {
            td::LINK_TERMINATE
        } else {
            td::link(tds_bus + (i as u32 + 1) * td::TD_BYTES as u32, false) | td::LINK_DEPTH_FIRST
        },
        control: td::CTL_ACTIVE
            | td::CTL_RETRIES
            | td::ACTLEN_ZERO
            | if last { td::CTL_IOC } else { 0 }
            | if data_in { td::CTL_SPD } else { 0 },
        token,
        buffer,
    }
}

/// Build the control-transfer TD chain for `urb` in `tds` (the schedule's chain area at bus
/// address `tds_bus`) with the packet data staged in `data` (at bus address `data_bus`), and
/// return the pending transfer tracking it. The chain is not reachable by the controller yet —
/// the caller hangs it off the control queue head ([`qh::link`]).
///
/// Err([`UrbError::TooLarge`]) when the TD array or the data buffer cannot hold the chain,
/// [`UrbError::Invalid`] when the buffer is shorter than the SETUP packet.
pub fn build_control_chain(
    urb: &Urb<'_>,
    tds: &mut [td::Td],
    tds_bus: u32,
    data: &mut [u8],
    data_bus: u32,
) -> Result<Pending, UrbError> {
    if tds.len() < CHAIN_TDS {
        return Err(UrbError::TooLarge);
    }
    let (setup, stage) = match &urb.transfer {
        Transfer::In(buffer) => (&buffer[..], buffer.len().saturating_sub(SETUP_BYTES)),
        Transfer::Out(buffer) => (&buffer[..], buffer.len().saturating_sub(SETUP_BYTES)),
    };
    if setup.len() < SETUP_BYTES {
        return Err(UrbError::Invalid);
    }
    if data.len() < SETUP_BYTES + stage {
        return Err(UrbError::TooLarge);
    }
    let data_len = stage as u32;

    // The DATA stage's direction and whether there is one at all; the STATUS handshake runs
    // the opposite direction, or IN when there is no data stage.
    let data_in = matches!(urb.transfer, Transfer::In(_));
    let (data_pid, status_pid) = if data_len > 0 {
        if data_in {
            (td::PID_IN, td::PID_OUT)
        } else {
            (td::PID_OUT, td::PID_IN)
        }
    } else if data_in {
        // An IN transfer with no data stage still handshakes with an IN status.
        (td::PID_IN, td::PID_IN)
    } else {
        (td::PID_OUT, td::PID_IN)
    };

    let chain_len = if data_len > 0 { CHAIN_TDS } else { 2 };
    let first = 0;
    let data_td = if data_len > 0 { Some(1) } else { None };
    let last = chain_len - 1;

    // Stage the packets: the SETUP packet at the buffer's start, the DATA stage after it.
    let (setup_bytes, stage_bytes) = match &urb.transfer {
        Transfer::In(buffer) => (&buffer[..SETUP_BYTES], &buffer[SETUP_BYTES..]),
        Transfer::Out(buffer) => (&buffer[..SETUP_BYTES], &buffer[SETUP_BYTES..]),
    };
    data[..SETUP_BYTES].copy_from_slice(setup_bytes);
    if data_len > 0 {
        data[SETUP_BYTES..SETUP_BYTES + stage].copy_from_slice(stage_bytes);
    }

    // The chain: SETUP (DATA0, 8 bytes), the DATA stage (DATA1) when present, STATUS (DATA1,
    // zero length — USB 2.0 section 8.5.3: the status stage is always DATA1, whatever the data
    // stage ended on). Only the STATUS TD carries IOC — the transfer completes when it retires.
    for (i, slot) in tds.iter_mut().enumerate().take(chain_len) {
        let (pid, data1, maxlen, buffer) = if i == 0 {
            (td::PID_SETUP, false, (SETUP_BYTES - 1) as u32, data_bus)
        } else if Some(i) == data_td {
            (data_pid, true, data_len - 1, data_bus + SETUP_BYTES as u32)
        } else {
            (status_pid, true, td::MAXLEN_ZERO, data_bus)
        };
        let token = td::token(pid, urb.address, urb.endpoint, data1, maxlen);
        *slot = chain_td(i, chain_len, tds_bus, token, buffer);
    }

    Ok(Pending {
        address: urb.address,
        endpoint: urb.endpoint,
        queue: qh::QH_CONTROL,
        first,
        data_td,
        last,
        data_len,
        bulk: false,
    })
}

/// Build the bulk-transfer TD chain for `urb` in `tds` (the schedule's chain area at bus
/// address `tds_bus`) with the whole buffer staged in `data` (at bus address `data_bus`), and
/// return the pending transfer tracking it. The chain is not reachable by the controller yet —
/// the caller hangs it off the bulk queue head ([`qh::link`]).
///
/// The buffer is pure data (no SETUP prefix): it is staged at the buffer's start and split
/// into TDs of at most [`BULK_TD_BYTES`] each. `toggle_start` is the endpoint's current data
/// toggle (DATA1 when true): each TD's token carries the toggle its first packet uses, the
/// controller alternating the toggle per packet within the TD, so TD `i` starts at
/// `toggle_start` flipped once per packet the earlier TDs moved. Only the last TD carries
/// IOC — the transfer completes when it retires.
///
/// Err([`UrbError::TooLarge`]) when the TD array or the data buffer cannot hold the chain,
/// [`UrbError::Invalid`] when the buffer is empty (a zero-length bulk transfer has no meaning
/// here).
pub fn build_bulk_chain(
    urb: &Urb<'_>,
    tds: &mut [td::Td],
    tds_bus: u32,
    data: &mut [u8],
    data_bus: u32,
    toggle_start: bool,
) -> Result<Pending, UrbError> {
    let buffer = match &urb.transfer {
        Transfer::In(buffer) => &buffer[..],
        Transfer::Out(buffer) => buffer,
    };
    let len = buffer.len();
    if len == 0 {
        return Err(UrbError::Invalid);
    }
    let chunks = len.div_ceil(BULK_TD_BYTES);
    if len > data.len() || chunks > tds.len() {
        return Err(UrbError::TooLarge);
    }
    data[..len].copy_from_slice(buffer);

    let pid = match &urb.transfer {
        Transfer::In(_) => td::PID_IN,
        Transfer::Out(_) => td::PID_OUT,
    };
    let mut offset = 0usize;
    let mut packets_before = 0u32;
    for (i, slot) in tds.iter_mut().enumerate().take(chunks) {
        let chunk = (len - offset).min(BULK_TD_BYTES);
        let data1 = toggle_start ^ ((packets_before & 1) == 1);
        let token = td::token(pid, urb.address, urb.endpoint, data1, (chunk - 1) as u32);
        *slot = chain_td(i, chunks, tds_bus, token, data_bus + offset as u32);
        offset += chunk;
        packets_before += bulk_packets(chunk as u32);
    }

    Ok(Pending {
        address: urb.address,
        endpoint: urb.endpoint,
        queue: qh::QH_BULK,
        first: 0,
        data_td: None,
        last: chunks - 1,
        data_len: len as u32,
        bulk: true,
    })
}

/// Copy a completed IN transfer's data from the staging buffer back into `dest` (the
/// caller's URB buffer, passed to [`HostController::poll_completion`] at the poll): at most
/// `transferred` bytes from the staging buffer's data area (right after the SETUP packet for
/// a control transfer, at the start for a bulk one). No-op for an OUT or no-data transfer,
/// or when nothing moved. The destination is a plain borrow handed over at the poll, so the
/// caller keeps the URB's buffer alive across the submit→poll sequence by construction —
/// nothing is stored in the controller to go stale.
pub fn copy_back_in(data: &[u8], pending: &Pending, completion: &Completion, dest: &mut [u8]) {
    if completion.status != CompletionStatus::Completed {
        return;
    }
    // A control transfer copies only when it has a data stage; a bulk transfer's whole
    // buffer is the data stage.
    if !pending.bulk && pending.data_td.is_none() {
        return;
    }
    let len = (completion.transferred as usize).min(dest.len());
    if len == 0 {
        return;
    }
    let start = if pending.bulk {
        0
    } else {
        SETUP_BYTES.min(data.len())
    };
    let src = &data[start..(start + len).min(data.len())];
    dest[..src.len()].copy_from_slice(src);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hw::usb::uhci::{DATA_BYTES, TD_SLOTS};
    use crate::hw::usb::UrbError;

    const TDS_BUS: u32 = 0x0050_1000;
    const DATA_BUS: u32 = 0x0050_2000;

    fn fresh_tds() -> [td::Td; CHAIN_TDS] {
        [td::Td::default(); CHAIN_TDS]
    }

    /// A control OUT transfer with a data stage builds SETUP (DATA0, 8 bytes) -> DATA OUT
    /// (DATA1) -> STATUS IN (DATA1, zero length), linked depth first in order, IOC on the STATUS
    /// TD only, no SPD (no TD of it moves data in), for the control queue.
    #[test]
    fn a_control_out_transfer_builds_the_setup_data_status_chain() {
        let mut tds = fresh_tds();
        let mut data = [0u8; 64];
        // SETUP packet: host-to-device, request SET_CONFIGURATION (0x09), value 1.
        let mut buffer = [0u8; 8 + 4];
        buffer[..8].copy_from_slice(&[0x00, 0x09, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00]);
        buffer[8..].copy_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
        let urb = Urb {
            address: 3,
            endpoint: 0x00,
            transfer: Transfer::Out(&buffer),
        };

        let pending = build_control_chain(&urb, &mut tds, TDS_BUS, &mut data, DATA_BUS)
            .expect("the chain fits");
        assert_eq!(pending.queue, qh::QH_CONTROL);
        assert_eq!(pending.data_td, Some(1));
        assert_eq!(pending.last, 2);
        assert_eq!(pending.data_len, 4);

        // The SETUP TD: DATA0, 8 bytes, the buffer's start.
        assert_eq!(tds[0].token, td::token(td::PID_SETUP, 3, 0, false, 7));
        assert_eq!(tds[0].buffer, DATA_BUS);
        assert_eq!(tds[0].link, (TDS_BUS + 16) | td::LINK_DEPTH_FIRST);
        assert_eq!(
            tds[0].control,
            td::CTL_ACTIVE | td::CTL_RETRIES | td::ACTLEN_ZERO
        );
        // The DATA TD: OUT, DATA1, 4 bytes, staged after the SETUP packet.
        assert_eq!(tds[1].token, td::token(td::PID_OUT, 3, 0, true, 3));
        assert_eq!(tds[1].buffer, DATA_BUS + 8);
        assert_eq!(tds[1].link, (TDS_BUS + 32) | td::LINK_DEPTH_FIRST);
        assert_eq!(
            tds[1].control,
            td::CTL_ACTIVE | td::CTL_RETRIES | td::ACTLEN_ZERO
        );
        // The STATUS TD: IN, DATA1 (USB 2.0 section 8.5.3), zero length, terminated, IOC set.
        assert_eq!(
            tds[2].token,
            td::token(td::PID_IN, 3, 0, true, td::MAXLEN_ZERO)
        );
        assert_eq!(tds[2].link, td::LINK_TERMINATE);
        assert_eq!(
            tds[2].control,
            td::CTL_ACTIVE | td::CTL_RETRIES | td::ACTLEN_ZERO | td::CTL_IOC
        );

        // The packets are staged: SETUP at the buffer's start, the data after it.
        assert_eq!(
            &data[..8],
            &[0x00, 0x09, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00]
        );
        assert_eq!(&data[8..12], &[0xDE, 0xAD, 0xBE, 0xEF]);
    }

    /// A control IN transfer with a data stage runs the DATA stage as IN (with SPD, so a short
    /// answer stops the queue there) and the STATUS handshake as OUT; a no-data transfer (buffer
    /// of exactly 8 bytes) is SETUP + STATUS IN, the zero-length IN without SPD.
    #[test]
    fn a_control_in_transfer_flips_the_data_and_status_directions() {
        let mut tds = fresh_tds();
        let mut data = [0u8; 64];
        let mut buffer = [0u8; 8 + 18];
        buffer[..8].copy_from_slice(&[0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 0x12, 0x00]);
        let urb = Urb {
            address: 0,
            endpoint: 0x80,
            transfer: Transfer::In(&mut buffer),
        };
        assert!(is_control(&urb), "endpoint 0x80 is endpoint number 0, IN");
        let pending = build_control_chain(&urb, &mut tds, TDS_BUS, &mut data, DATA_BUS)
            .expect("the chain fits");
        assert_eq!(tds[1].token & 0xFF, td::PID_IN);
        assert_ne!(tds[1].token & td::TOKEN_TOGGLE, 0, "DATA stage is DATA1");
        assert_ne!(
            tds[1].control & td::CTL_SPD,
            0,
            "the IN data stage carries SPD"
        );
        assert_eq!(tds[0].control & td::CTL_SPD, 0, "SETUP does not");
        assert_eq!(tds[2].control & td::CTL_SPD, 0, "the status OUT does not");
        assert_eq!(
            td::maxlen_field(tds[1].token),
            17,
            "18-byte device descriptor"
        );
        assert_eq!(
            tds[2].token,
            td::token(td::PID_OUT, 0, 0, true, td::MAXLEN_ZERO),
            "status runs opposite the data, DATA1, zero length"
        );
        assert_eq!(pending.data_len, 18);
        assert_eq!(
            &data[..8],
            &[0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 0x12, 0x00]
        );

        // No data stage: SETUP + STATUS IN, two TDs.
        let mut tds = fresh_tds();
        let mut data = [0u8; 64];
        let mut buffer = [0u8; 8];
        buffer.copy_from_slice(&[0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00]);
        let urb = Urb {
            address: 2,
            endpoint: 0x00,
            transfer: Transfer::In(&mut buffer),
        };
        let pending = build_control_chain(&urb, &mut tds, TDS_BUS, &mut data, DATA_BUS)
            .expect("the chain fits");
        assert_eq!(pending.data_td, None);
        assert_eq!(pending.last, 1);
        assert_eq!(
            tds[1].token,
            td::token(td::PID_IN, 2, 0, true, td::MAXLEN_ZERO),
            "a no-data status IN is DATA1 too"
        );
        assert_eq!(tds[1].control & td::CTL_IOC, td::CTL_IOC);
        assert_eq!(
            tds[1].control & td::CTL_SPD,
            0,
            "a zero-length status IN has no SPD"
        );
        assert_eq!(tds[1].link, td::LINK_TERMINATE);
    }

    /// A bulk transfer builds one TD per [`BULK_TD_BYTES`] chunk, all linked depth first, SPD on
    /// every IN TD, IOC on the last only, for the bulk queue, the whole buffer staged at the
    /// buffer's start, and the data toggle alternating per packet count across the chain (a full
    /// chunk is four 64-byte packets, so every full TD starts at the same toggle and a short last
    /// chunk flips it).
    #[test]
    fn a_bulk_chain_splits_the_data_and_alternates_the_toggle() {
        let mut tds = [td::Td::default(); TD_SLOTS];
        let mut data = [0u8; DATA_BYTES];
        let mut buffer = [0u8; 512];
        for (i, byte) in buffer.iter_mut().enumerate() {
            *byte = i as u8;
        }
        let urb = Urb {
            address: 9,
            endpoint: 0x81,
            transfer: Transfer::In(&mut buffer),
        };
        assert!(is_bulk(&urb) && !is_control(&urb));
        let pending = build_bulk_chain(&urb, &mut tds, TDS_BUS, &mut data, DATA_BUS, false)
            .expect("the chain fits");
        assert!(pending.bulk);
        assert_eq!(pending.queue, qh::QH_BULK);
        assert_eq!(pending.data_td, None);
        assert_eq!(pending.last, 1, "512 bytes = two 256-byte TDs");
        assert_eq!(pending.data_len, 512);

        // TD 0: 256 bytes, DATA0 (the start toggle), buffer at the staging start.
        assert_eq!(tds[0].token, td::token(td::PID_IN, 9, 0x81, false, 255));
        assert_eq!(tds[0].buffer, DATA_BUS);
        assert_eq!(tds[0].link, (TDS_BUS + 16) | td::LINK_DEPTH_FIRST);
        assert_eq!(
            tds[0].control,
            td::CTL_ACTIVE | td::CTL_RETRIES | td::ACTLEN_ZERO | td::CTL_SPD
        );
        // TD 1: 256 bytes; four packets moved before it, an even count, so still DATA0; the
        // last TD carries IOC and terminates.
        assert_eq!(tds[1].token, td::token(td::PID_IN, 9, 0x81, false, 255));
        assert_eq!(tds[1].buffer, DATA_BUS + 256);
        assert_eq!(tds[1].link, td::LINK_TERMINATE);
        assert_eq!(
            tds[1].control,
            td::CTL_ACTIVE | td::CTL_RETRIES | td::ACTLEN_ZERO | td::CTL_IOC | td::CTL_SPD
        );
        // The whole buffer is staged at the start (no SETUP prefix on a bulk transfer).
        assert_eq!(&data[..512], &buffer[..]);

        // A 31-byte transfer (a CBW's size) is one TD with one packet: the next transfer on the
        // endpoint starts flipped.
        let mut tds = [td::Td::default(); TD_SLOTS];
        let mut data = [0u8; DATA_BYTES];
        let buffer = [0x55u8; 31];
        let urb = Urb {
            address: 9,
            endpoint: 0x01,
            transfer: Transfer::Out(&buffer),
        };
        let pending =
            build_bulk_chain(&urb, &mut tds, TDS_BUS, &mut data, DATA_BUS, false).expect("fits");
        assert_eq!(pending.last, 0);
        assert_eq!(tds[0].token, td::token(td::PID_OUT, 9, 0x01, false, 30));
        assert_eq!(tds[0].control & td::CTL_SPD, 0, "no SPD on an OUT TD");
        assert_eq!(&data[..31], &[0x55u8; 31]);

        // A chain whose toggle starts at DATA1: every full 256-byte chunk is four packets (an
        // even count), so the next TD starts at the same toggle — only a short last chunk flips
        // the endpoint's toggle, which the caller tracks across transfers.
        let mut tds = [td::Td::default(); TD_SLOTS];
        let mut data = [0u8; DATA_BYTES];
        let mut buffer = [0u8; 320];
        let urb = Urb {
            address: 9,
            endpoint: 0x81,
            transfer: Transfer::In(&mut buffer),
        };
        let pending = build_bulk_chain(&urb, &mut tds, TDS_BUS, &mut data, DATA_BUS, true).unwrap();
        assert_eq!(pending.last, 1);
        assert_ne!(tds[0].token & td::TOKEN_TOGGLE, 0, "starts DATA1");
        assert_ne!(
            tds[1].token & td::TOKEN_TOGGLE,
            0,
            "four packets before the second TD: still DATA1"
        );
        assert_eq!(
            bulk_packets(320),
            5,
            "and the transfer as a whole flipped the toggle"
        );
    }

    /// A bulk chain that does not fit the TD array or the staging buffer, or an empty buffer,
    /// is refused.
    #[test]
    fn an_oversized_or_empty_bulk_chain_is_refused() {
        // Two 256-byte TDs fit the TD array, but not the 64-byte staging buffer.
        let mut tds = [td::Td::default(); 2];
        let mut data = [0u8; 64];
        let mut buffer = [0u8; 512];
        let urb = Urb {
            address: 1,
            endpoint: 0x81,
            transfer: Transfer::In(&mut buffer),
        };
        assert_eq!(
            build_bulk_chain(&urb, &mut tds, TDS_BUS, &mut data, DATA_BUS, false),
            Err(UrbError::TooLarge)
        );
        // More TDs than the chain area holds.
        let mut tds = [td::Td::default(); 1];
        let mut data = [0u8; DATA_BYTES];
        assert_eq!(
            build_bulk_chain(&urb, &mut tds, TDS_BUS, &mut data, DATA_BUS, false),
            Err(UrbError::TooLarge)
        );
        // An empty bulk buffer is refused.
        let mut tds = [td::Td::default(); TD_SLOTS];
        let mut buffer = [0u8; 0];
        let urb = Urb {
            address: 1,
            endpoint: 0x81,
            transfer: Transfer::In(&mut buffer),
        };
        assert_eq!(
            build_bulk_chain(&urb, &mut tds, TDS_BUS, &mut data, DATA_BUS, false),
            Err(UrbError::Invalid)
        );
    }

    /// The copy-back hands over only the bytes received: the caller's buffer past them keeps
    /// what it held, the staging buffer's stale bytes do not leak; a failed transfer copies
    /// nothing.
    #[test]
    fn the_copy_back_hands_over_only_the_bytes_received() {
        let mut tds = [td::Td::default(); TD_SLOTS];
        let mut data = [0u8; DATA_BYTES];
        let mut buffer = [0u8; 64];
        let urb = Urb {
            address: 4,
            endpoint: 0x81,
            transfer: Transfer::In(&mut buffer),
        };
        let pending =
            build_bulk_chain(&urb, &mut tds, TDS_BUS, &mut data, DATA_BUS, false).expect("fits");
        data[..64].fill(0xEE);
        data[..13].fill(0x55);
        let mut done = Completion {
            address: 4,
            endpoint: 0x81,
            status: CompletionStatus::Completed,
            transferred: 13,
        };
        let mut dest = [0u8; 64];
        copy_back_in(&data, &pending, &done, &mut dest);
        assert_eq!(&dest[..13], &[0x55; 13]);
        assert_eq!(&dest[13..], &[0u8; 51], "no stale staging bytes");

        done.status = CompletionStatus::Stalled;
        let mut dest = [0u8; 64];
        copy_back_in(&data, &pending, &done, &mut dest);
        assert_eq!(dest, [0u8; 64], "a stalled transfer copies nothing");
    }

    /// A chain that does not fit the TD array or the data buffer is refused.
    #[test]
    fn an_oversized_chain_is_refused() {
        let mut buffer = [0u8; 8 + 4];
        let urb = Urb {
            address: 1,
            endpoint: 0,
            transfer: Transfer::Out(&buffer),
        };
        let mut short_tds = [td::Td::default(); 2];
        let mut data = [0u8; 64];
        assert_eq!(
            build_control_chain(&urb, &mut short_tds, TDS_BUS, &mut data, DATA_BUS),
            Err(UrbError::TooLarge)
        );
        let mut tds = fresh_tds();
        let mut tiny_data = [0u8; 8];
        assert_eq!(
            build_control_chain(&urb, &mut tds, TDS_BUS, &mut tiny_data, DATA_BUS),
            Err(UrbError::TooLarge)
        );
    }
}
