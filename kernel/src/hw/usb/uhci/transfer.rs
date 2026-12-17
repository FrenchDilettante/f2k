//! Transfer submission for UHCI: building the TD chain in the schedule's common buffer, linking
//! it into the frame list at the current frame, and reading the chain back once the controller
//! retires it.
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
//! Nothing borrowed from the URB is stored past [`HostController::submit`]: the IN data
//! stage's destination is handed to [`HostController::poll_completion`] as a plain slice at
//! the poll, so safe code cannot leave a stale destination behind (the caller holds the
//! buffer across the submit→poll sequence).

use super::td;
use super::{ENTRY_TERMINATE, FRAME_LIST_ENTRIES};
use crate::hw::usb::{Completion, CompletionStatus, Transfer, Urb, UrbError};

/// The SETUP packet's size in bytes: the first 8 bytes of a control transfer's buffer.
pub const SETUP_BYTES: usize = 8;
/// The TD slots one control transfer uses in the TD array: SETUP, DATA, STATUS.
pub const CHAIN_TDS: usize = 3;

/// One bulk TD's maximum data: a full-speed bulk endpoint's packet is at most
/// [`BULK_PACKET`] bytes, and 256 bytes is four of them, so every full TD moves an even
/// number of packets and the endpoint's data toggle survives each chunk unchanged.
pub const BULK_TD_BYTES: usize = 256;
/// A full-speed bulk endpoint's maximum packet size (what a device on a UHCI root port or a
/// full-speed hub carries).
pub const BULK_PACKET: u32 = 64;

/// One outstanding transfer: where its TD chain sits and how to read its completion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pending {
    /// The device address the transfer runs on.
    pub address: u8,
    /// The endpoint it runs on (0 for a control transfer).
    pub endpoint: u8,
    /// The frame list index the chain's head was linked at.
    pub frame: usize,
    /// The chain's first TD index in the TD array.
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

/// Build the control-transfer TD chain for `urb` in `tds` (the schedule's TD array at bus
/// address `tds_bus`) with the packet data staged in `data` (at bus address `data_bus`), and
/// return the pending transfer tracking it. The chain is not linked into the frame list yet —
/// the caller does that at the current frame.
///
/// Err([`UrbError::Unsupported`]) when the TD array or the data buffer cannot hold the chain.
pub fn build_control_chain(
    urb: &Urb<'_>,
    tds: &mut [td::Td],
    tds_bus: u32,
    data: &mut [u8],
    data_bus: u32,
) -> Result<Pending, UrbError> {
    if tds.len() < CHAIN_TDS {
        return Err(UrbError::Unsupported);
    }
    let (setup, stage) = match &urb.transfer {
        Transfer::In(buffer) => (&buffer[..], buffer.len().saturating_sub(SETUP_BYTES)),
        Transfer::Out(buffer) => (&buffer[..], buffer.len().saturating_sub(SETUP_BYTES)),
    };
    if setup.len() < SETUP_BYTES || data.len() < SETUP_BYTES + stage {
        return Err(UrbError::Unsupported);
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
    for i in 0..chain_len {
        let (pid, data1, maxlen, buffer) = if i == 0 {
            (td::PID_SETUP, false, (SETUP_BYTES - 1) as u32, data_bus)
        } else if Some(i) == data_td {
            (data_pid, true, data_len - 1, data_bus + SETUP_BYTES as u32)
        } else {
            (status_pid, true, td::MAXLEN_ZERO, data_bus)
        };
        // The actual length field starts at the zero encoding: the controller overwrites it
        // when it retires the TD, so a TD that never ran reads back as zero bytes.
        let control = td::CTL_ACTIVE
            | td::CTL_RETRIES
            | td::ACTLEN_ZERO
            | if i == last { td::CTL_IOC } else { 0 };
        tds[i] = td::Td {
            link: if i == last {
                td::LINK_TERMINATE
            } else {
                td::link(tds_bus + (i as u32 + 1) * td::TD_BYTES as u32, false)
            },
            token: td::token(pid, urb.address, urb.endpoint, data1, maxlen),
            control,
            buffer,
        };
    }

    Ok(Pending {
        address: urb.address,
        endpoint: urb.endpoint,
        frame: 0,
        first,
        data_td,
        last,
        data_len,
        bulk: false,
    })
}

/// Build the bulk-transfer TD chain for `urb` in `tds` (the schedule's TD array at bus
/// address `tds_bus`) with the whole buffer staged in `data` (at bus address `data_bus`), and
/// return the pending transfer tracking it. The chain is not linked into the frame list yet —
/// the caller does that at the current frame.
///
/// The buffer is pure data (no SETUP prefix): it is staged at the buffer's start and split
/// into TDs of at most [`BULK_TD_BYTES`] each. `toggle_start` is the endpoint's current data
/// toggle (DATA1 when true): each TD's token carries the toggle its first packet uses, the
/// controller alternating the toggle per packet within the TD, so TD `i` starts at
/// `toggle_start` flipped once per packet the earlier TDs moved. Only the last TD carries
/// IOC — the transfer completes when it retires.
///
/// Err([`UrbError::Unsupported`]) when the TD array or the data buffer cannot hold the chain,
/// or the buffer is empty (a zero-length bulk transfer has no meaning here).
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
    if len == 0 || len > data.len() {
        return Err(UrbError::Unsupported);
    }
    let chunks = len.div_ceil(BULK_TD_BYTES);
    if chunks > tds.len() {
        return Err(UrbError::Unsupported);
    }
    data[..len].copy_from_slice(buffer);

    let pid = match &urb.transfer {
        Transfer::In(_) => td::PID_IN,
        Transfer::Out(_) => td::PID_OUT,
    };
    let mut offset = 0usize;
    let mut packets_before = 0u32;
    for i in 0..chunks {
        let chunk = (len - offset).min(BULK_TD_BYTES);
        let data1 = toggle_start ^ ((packets_before & 1) == 1);
        let last = i == chunks - 1;
        tds[i] = td::Td {
            link: if last {
                td::LINK_TERMINATE
            } else {
                td::link(tds_bus + (i as u32 + 1) * td::TD_BYTES as u32, false)
            },
            token: td::token(pid, urb.address, urb.endpoint, data1, (chunk - 1) as u32),
            control: td::CTL_ACTIVE
                | td::CTL_RETRIES
                | td::ACTLEN_ZERO
                | if last { td::CTL_IOC } else { 0 },
            buffer: data_bus + offset as u32,
        };
        offset += chunk;
        packets_before += bulk_packets(chunk as u32);
    }

    Ok(Pending {
        address: urb.address,
        endpoint: urb.endpoint,
        frame: 0,
        first: 0,
        data_td: None,
        last: chunks - 1,
        data_len: len as u32,
        bulk: true,
    })
}

/// Link a built chain into the frame list at `frame`: the entry points at the chain's first
/// TD. The frame's previous entry is replaced (the skeleton's entries are all terminate
/// markers, and a completed chain is unlinked again by [`unlink`]).
pub fn link(frame_list: &mut [u32], tds_bus: u32, pending: &mut Pending) {
    let frame = pending.frame % FRAME_LIST_ENTRIES;
    frame_list[frame] = tds_bus + (pending.first as u32) * td::TD_BYTES as u32 | td::ENTRY_TD;
}

/// Unlink a completed chain from the frame list: the entry is a terminate marker again.
pub fn unlink(frame_list: &mut [u32], pending: &Pending) {
    frame_list[pending.frame % FRAME_LIST_ENTRIES] = ENTRY_TERMINATE;
}

/// The completion of the pending chain, if it is done: the chain's last TD retired, or any TD in
/// the chain retired with an error bit (the controller stops the chain there). None while the
/// chain is still active.
pub fn completion(tds: &[td::Td], pending: &Pending) -> Option<Completion> {
    let chain = &tds[pending.first..=pending.last];
    let faulted = chain
        .iter()
        .find(|td| td::is_retired(td.control) && td.control & td::CTL_ERROR_MASK != 0);
    let last = chain.last().expect("the chain is never empty");
    if faulted.is_none() && !td::is_retired(last.control) {
        return None;
    }
    let status = match faulted {
        Some(td) => td::status_of(td.control),
        None => CompletionStatus::Completed,
    };
    // How much data moved: the controller writes each retired TD's actual length into its
    // control/status word (a TD still active never ran and counts as zero). A control
    // transfer reads its DATA stage TD; a bulk transfer sums every TD in the chain.
    let transferred = if pending.bulk {
        chain
            .iter()
            .map(|td| td::actual_len(td.control))
            .sum::<u32>()
            .min(pending.data_len)
    } else {
        match pending.data_td {
            Some(index) => td::actual_len(tds[index].control).min(pending.data_len),
            None => 0,
        }
    };
    Some(Completion {
        address: pending.address,
        endpoint: pending.endpoint,
        status,
        transferred,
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

    /// Retire `td` the way the controller does: clear the active bit and write the bytes it
    /// moved into the control/status word's actual length field; the token is left alone.
    fn retire(td: &mut td::Td, bytes: u32) {
        td.control =
            (td.control & !(td::CTL_ACTIVE | td::CTL_ACTLEN_MASK)) | td::actlen_field(bytes);
    }

    /// A control OUT transfer with a data stage builds SETUP (DATA0, 8 bytes) -> DATA OUT
    /// (DATA1) -> STATUS IN (DATA1, zero length), linked in order, IOC on the STATUS TD only,
    /// and the frame list entry pointing at the chain's head.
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

        let mut pending = build_control_chain(&urb, &mut tds, TDS_BUS, &mut data, DATA_BUS)
            .expect("the chain fits");
        assert_eq!(pending.data_td, Some(1));
        assert_eq!(pending.last, 2);
        assert_eq!(pending.data_len, 4);

        // The SETUP TD: DATA0, 8 bytes, the buffer's start.
        assert_eq!(tds[0].token, td::token(td::PID_SETUP, 3, 0, false, 7));
        assert_eq!(tds[0].buffer, DATA_BUS);
        assert_eq!(tds[0].link, TDS_BUS + 16);
        assert_eq!(
            tds[0].control,
            td::CTL_ACTIVE | td::CTL_RETRIES | td::ACTLEN_ZERO
        );
        // The DATA TD: OUT, DATA1, 4 bytes, staged after the SETUP packet.
        assert_eq!(tds[1].token, td::token(td::PID_OUT, 3, 0, true, 3));
        assert_eq!(tds[1].buffer, DATA_BUS + 8);
        assert_eq!(tds[1].link, TDS_BUS + 32);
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

        // Linking at frame 7 points the frame list entry at the chain's head TD.
        let mut frame_list = [ENTRY_TERMINATE; FRAME_LIST_ENTRIES];
        pending.frame = 7;
        link(&mut frame_list, TDS_BUS, &mut pending);
        assert_eq!(frame_list[7], TDS_BUS | td::ENTRY_TD);
        assert_eq!(frame_list[6], ENTRY_TERMINATE);
        unlink(&mut frame_list, &pending);
        assert_eq!(frame_list[7], ENTRY_TERMINATE);
    }

    /// A control IN transfer with a data stage runs the DATA stage as IN and the STATUS
    /// handshake as OUT; a no-data transfer (buffer of exactly 8 bytes) is SETUP + STATUS IN.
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
    }

    /// A bulk transfer builds one TD per [`BULK_TD_BYTES`] chunk, all linked, IOC on the last
    /// only, the whole buffer staged at the buffer's start, and the data toggle alternating
    /// per packet count across the chain (a full chunk is four 64-byte packets, so every full
    /// TD starts at the same toggle and a short last chunk flips it).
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
        assert_eq!(pending.data_td, None);
        assert_eq!(pending.last, 1, "512 bytes = two 256-byte TDs");
        assert_eq!(pending.data_len, 512);

        // TD 0: 256 bytes, DATA0 (the start toggle), buffer at the staging start.
        assert_eq!(tds[0].token, td::token(td::PID_IN, 9, 0x81, false, 255));
        assert_eq!(tds[0].buffer, DATA_BUS);
        assert_eq!(tds[0].link, TDS_BUS + 16);
        assert_eq!(
            tds[0].control,
            td::CTL_ACTIVE | td::CTL_RETRIES | td::ACTLEN_ZERO
        );
        // TD 1: 256 bytes; four packets moved before it, an even count, so still DATA0; the
        // last TD carries IOC and terminates.
        assert_eq!(tds[1].token, td::token(td::PID_IN, 9, 0x81, false, 255));
        assert_eq!(tds[1].buffer, DATA_BUS + 256);
        assert_eq!(tds[1].link, td::LINK_TERMINATE);
        assert_eq!(
            tds[1].control,
            td::CTL_ACTIVE | td::CTL_RETRIES | td::ACTLEN_ZERO | td::CTL_IOC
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
    /// is refused; and a bulk completion sums the retired TDs' actual lengths, mapping a
    /// mid-chain fault to its status.
    #[test]
    fn a_bulk_chain_and_completion() {
        // Too many chunks for the TD array: 1024 bytes at 256 per TD is 4, fits; 8 TDs hold
        // 2048, so ask for more than the buffer allows instead — the staging buffer caps it.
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
            Err(UrbError::Unsupported)
        );
        // An empty bulk buffer is refused.
        let mut tds = [td::Td::default(); TD_SLOTS];
        let mut data = [0u8; DATA_BYTES];
        let mut buffer = [0u8; 0];
        let urb = Urb {
            address: 1,
            endpoint: 0x81,
            transfer: Transfer::In(&mut buffer),
        };
        assert_eq!(
            build_bulk_chain(&urb, &mut tds, TDS_BUS, &mut data, DATA_BUS, false),
            Err(UrbError::Unsupported)
        );

        // The completion: both TDs retired cleanly, one with a short actual length — the
        // sum is the transferred count; a fault on the first TD maps to its status.
        let mut tds = [td::Td::default(); TD_SLOTS];
        let mut data = [0u8; DATA_BYTES];
        let mut buffer = [0u8; 512];
        let urb = Urb {
            address: 4,
            endpoint: 0x81,
            transfer: Transfer::In(&mut buffer),
        };
        let pending =
            build_bulk_chain(&urb, &mut tds, TDS_BUS, &mut data, DATA_BUS, false).expect("fits");
        assert_eq!(completion(&tds, &pending), None, "still active");
        // The first TD moved its full 256 bytes, the second only 100 (a short packet: the
        // controller wrote 99 into its actual length field, its token's max length stays 255).
        let tokens = [tds[0].token, tds[1].token];
        retire(&mut tds[0], 256);
        retire(&mut tds[1], 100);
        let done = completion(&tds, &pending).expect("retired");
        assert_eq!(done.status, CompletionStatus::Completed);
        assert_eq!(done.transferred, 256 + 100);
        assert_eq!(
            [tds[0].token, tds[1].token],
            tokens,
            "the token is never rewritten"
        );

        // A stall on the first TD completes the transfer as stalled.
        let mut tds = [td::Td::default(); TD_SLOTS];
        let pending =
            build_bulk_chain(&urb, &mut tds, TDS_BUS, &mut data, DATA_BUS, false).expect("fits");
        retire(&mut tds[0], 0);
        tds[0].control |= td::CTL_STALLED;
        let done = completion(&tds, &pending).expect("the faulted chain is done");
        assert_eq!(done.status, CompletionStatus::Stalled);
        assert_eq!(done.transferred, 0, "the TD behind the stall never ran");
    }

    /// A short bulk IN (a 13-byte CSW answering a 64-byte read) reports the bytes received,
    /// not the TD's max length, and the copy-back hands over only those bytes: the caller's
    /// buffer past them keeps what it held, the staging buffer's stale bytes do not leak.
    #[test]
    fn a_short_bulk_in_reports_and_copies_only_the_bytes_received() {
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
        assert_eq!(td::maxlen_field(tds[0].token), 63);
        // The device sends 13 bytes; the staging area past them holds stale bytes.
        data[..64].fill(0xEE);
        data[..13].fill(0x55);
        let token = tds[0].token;
        retire(&mut tds[0], 13);
        let done = completion(&tds, &pending).expect("retired");
        assert_eq!(done.status, CompletionStatus::Completed);
        assert_eq!(done.transferred, 13, "the actual length, not the max");
        assert_eq!(tds[0].token, token);

        let mut dest = [0u8; 64];
        copy_back_in(&data, &pending, &done, &mut dest);
        assert_eq!(&dest[..13], &[0x55; 13]);
        assert_eq!(
            &dest[13..],
            &[0u8; 51],
            "no stale staging bytes past the short packet"
        );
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
            Err(UrbError::Unsupported)
        );
        let mut tds = fresh_tds();
        let mut tiny_data = [0u8; 8];
        assert_eq!(
            build_control_chain(&urb, &mut tds, TDS_BUS, &mut tiny_data, DATA_BUS),
            Err(UrbError::Unsupported)
        );
    }

    /// Completion detection: none while the STATUS TD is active; once retired, the transfer
    /// completed with the data stage's actual length; an error bit on any retired TD maps to
    /// its status even before the STATUS TD retires.
    #[test]
    fn the_completion_is_read_off_the_retired_chain() {
        let mut tds = fresh_tds();
        let mut data = [0u8; 64];
        let mut buffer = [0u8; 8 + 4];
        let urb = Urb {
            address: 5,
            endpoint: 0,
            transfer: Transfer::In(&mut buffer),
        };
        let pending = build_control_chain(&urb, &mut tds, TDS_BUS, &mut data, DATA_BUS)
            .expect("the chain fits");
        assert_eq!(completion(&tds, &pending), None, "still active");

        // The controller retires the whole chain, writing each TD's actual length into its
        // control/status word.
        retire(&mut tds[0], 8);
        retire(&mut tds[1], 4);
        retire(&mut tds[2], 0);
        let done = completion(&tds, &pending).expect("the chain retired");
        assert_eq!(
            done,
            Completion {
                address: 5,
                endpoint: 0,
                status: CompletionStatus::Completed,
                transferred: 4,
            }
        );

        // A short packet: the DATA TD moved 2 of its 4 bytes. The controller wrote the length
        // into the control/status word; the token (max length 4) is untouched.
        let mut tds = fresh_tds();
        let pending = build_control_chain(&urb, &mut tds, TDS_BUS, &mut data, DATA_BUS)
            .expect("the chain fits");
        let tokens = tds.map(|td| td.token);
        data[SETUP_BYTES..SETUP_BYTES + 4].copy_from_slice(&[0xA1, 0xA2, 0xEE, 0xEE]);
        retire(&mut tds[0], 8);
        retire(&mut tds[1], 2);
        retire(&mut tds[2], 0);
        let done = completion(&tds, &pending).expect("the chain retired");
        assert_eq!(done.transferred, 2, "the actual length, not the max");
        assert_eq!(
            tds.map(|td| td.token),
            tokens,
            "the token is never rewritten"
        );
        // The copy-back delivers the two bytes received and nothing of the stale staging bytes.
        let mut dest = [0u8; 4];
        copy_back_in(&data, &pending, &done, &mut dest);
        assert_eq!(dest, [0xA1, 0xA2, 0, 0]);

        // A DATA TD still active never ran and counts as zero bytes, whatever its actual
        // length field holds.
        let mut tds = fresh_tds();
        let pending = build_control_chain(&urb, &mut tds, TDS_BUS, &mut data, DATA_BUS)
            .expect("the chain fits");
        tds[1].control = (tds[1].control & !td::CTL_ACTLEN_MASK) | td::actlen_field(4);
        retire(&mut tds[0], 8);
        retire(&mut tds[2], 0);
        let done = completion(&tds, &pending).expect("the STATUS TD retired");
        assert_eq!(done.transferred, 0);

        // A stall on the SETUP TD completes the transfer as stalled even though the STATUS
        // TD is still active.
        let mut tds = fresh_tds();
        let pending = build_control_chain(&urb, &mut tds, TDS_BUS, &mut data, DATA_BUS)
            .expect("the chain fits");
        retire(&mut tds[0], 0);
        tds[0].control |= td::CTL_STALLED;
        let done = completion(&tds, &pending).expect("the faulted chain is done");
        assert_eq!(done.status, CompletionStatus::Stalled);
        assert_eq!(done.transferred, 0);
    }
}
