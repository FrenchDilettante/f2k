//! SCSI sense data: what REQUEST SENSE says about the command that just failed (SPC-2 §7.23), as
//! the mass-storage LUN decides with it — retry, report no medium, or fail with a status.
//!
//! The NT status each sense maps to follows the disk class driver's reading of sense data
//! (classpnp's `ClassInterpretSenseInfo`): NOT READY is STATUS_DEVICE_NOT_READY (or
//! STATUS_NO_MEDIA_IN_DEVICE for "medium not present"), MEDIUM ERROR STATUS_DEVICE_DATA_ERROR,
//! ILLEGAL REQUEST STATUS_INVALID_DEVICE_REQUEST, DATA PROTECT STATUS_MEDIA_WRITE_PROTECTED, and
//! the rest STATUS_IO_DEVICE_ERROR.

use crate::status::{
    NtStatus,
    STATUS_DEVICE_DATA_ERROR,
    STATUS_DEVICE_NOT_READY,
    STATUS_INVALID_DEVICE_REQUEST,
    STATUS_IO_DEVICE_ERROR,
    STATUS_MEDIA_WRITE_PROTECTED,
    STATUS_NO_MEDIA_IN_DEVICE,
};

/// The sense data's size REQUEST SENSE asks for: the fixed format's 18 bytes.
pub const SENSE_LEN: usize = 18;

/// Sense key NO SENSE.
pub const KEY_NO_SENSE: u8 = 0x0;
/// Sense key RECOVERED ERROR: the command completed after the device's own recovery.
pub const KEY_RECOVERED_ERROR: u8 = 0x1;
/// Sense key NOT READY.
pub const KEY_NOT_READY: u8 = 0x2;
/// Sense key MEDIUM ERROR.
pub const KEY_MEDIUM_ERROR: u8 = 0x3;
/// Sense key HARDWARE ERROR.
pub const KEY_HARDWARE_ERROR: u8 = 0x4;
/// Sense key ILLEGAL REQUEST.
pub const KEY_ILLEGAL_REQUEST: u8 = 0x5;
/// Sense key UNIT ATTENTION: a reset, a power-on or a medium change since the last command.
pub const KEY_UNIT_ATTENTION: u8 = 0x6;
/// Sense key DATA PROTECT: the medium refuses the access (write protected).
pub const KEY_DATA_PROTECT: u8 = 0x7;

/// ASC "logical unit not ready".
pub const ASC_NOT_READY: u8 = 0x04;
/// ASCQ (under [`ASC_NOT_READY`]) "in process of becoming ready".
pub const ASCQ_BECOMING_READY: u8 = 0x01;
/// ASC "medium not present".
pub const ASC_MEDIUM_NOT_PRESENT: u8 = 0x3A;
/// ASC "power on, reset, or bus device reset occurred" (a UNIT ATTENTION's).
pub const ASC_POWER_ON_RESET: u8 = 0x29;

/// The decoded part of one sense reply: the key, and the additional sense code and qualifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sense {
    /// The sense key (4 bits).
    pub key: u8,
    /// The additional sense code (0 when the reply was too short to carry it).
    pub asc: u8,
    /// The additional sense code qualifier (0 when the reply was too short to carry it).
    pub ascq: u8,
}

impl Sense {
    /// A sense of `key`, `asc`, `ascq`.
    pub const fn new(key: u8, asc: u8, ascq: u8) -> Self {
        Sense { key, asc, ascq }
    }

    /// Decode the bytes a REQUEST SENSE returned (only the bytes actually received): fixed
    /// format (response code 0x70/0x71: key in byte 2, ASC/ASCQ in bytes 12/13) or descriptor
    /// format (0x72/0x73: key, ASC, ASCQ in bytes 1-3). A reply long enough for the key but not
    /// for the codes decodes with the codes 0. None when it is too short for the key or carries
    /// another response code.
    pub fn parse(data: &[u8]) -> Option<Sense> {
        let byte = |at: usize| data.get(at).copied().unwrap_or(0);
        match data.first()? & 0x7F {
            0x70 | 0x71 => Some(Sense::new(*data.get(2)? & 0x0F, byte(12), byte(13))),
            0x72 | 0x73 => Some(Sense::new(*data.get(1)? & 0x0F, byte(2), byte(3))),
            _ => None,
        }
    }

    /// The fixed-format sense bytes for this sense (the host tests' device answers with them).
    #[cfg(test)]
    pub fn to_fixed(self) -> [u8; SENSE_LEN] {
        let mut bytes = [0u8; SENSE_LEN];
        bytes[0] = 0x70;
        bytes[2] = self.key;
        bytes[7] = (SENSE_LEN - 8) as u8;
        bytes[12] = self.asc;
        bytes[13] = self.ascq;
        bytes
    }

    /// UNIT ATTENTION: the device reports a reset, power-on or medium change; the command was
    /// not run and may be sent again.
    pub const fn unit_attention(self) -> bool {
        self.key == KEY_UNIT_ATTENTION
    }

    /// NOT READY, "in process of becoming ready": a disk spinning up, worth waiting for.
    pub const fn becoming_ready(self) -> bool {
        self.key == KEY_NOT_READY && self.asc == ASC_NOT_READY && self.ascq == ASCQ_BECOMING_READY
    }

    /// "Medium not present": a card reader with no card, an empty drive.
    pub const fn no_medium(self) -> bool {
        self.asc == ASC_MEDIUM_NOT_PRESENT
    }

    /// RECOVERED ERROR: the command completed, the device recovering on its own.
    pub const fn recovered(self) -> bool {
        self.key == KEY_RECOVERED_ERROR
    }

    /// The NT status a command that failed with this sense completes with.
    pub const fn status(self) -> NtStatus {
        if self.no_medium() {
            return STATUS_NO_MEDIA_IN_DEVICE;
        }
        match self.key {
            KEY_NOT_READY => STATUS_DEVICE_NOT_READY,
            KEY_MEDIUM_ERROR => STATUS_DEVICE_DATA_ERROR,
            KEY_ILLEGAL_REQUEST => STATUS_INVALID_DEVICE_REQUEST,
            KEY_DATA_PROTECT => STATUS_MEDIA_WRITE_PROTECTED,
            _ => STATUS_IO_DEVICE_ERROR,
        }
    }
}

/// The status of a failed command whose sense is `sense` (None when the REQUEST SENSE could not
/// fetch it: the device error, as nothing says better).
pub const fn failed_status(sense: Option<Sense>) -> NtStatus {
    match sense {
        Some(sense) => sense.status(),
        None => STATUS_IO_DEVICE_ERROR,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fixed and descriptor formats decode; a reply cut short keeps the key and zeroes the codes;
    /// an empty reply or an unknown response code decodes to nothing.
    #[test]
    fn sense_data_decodes_in_both_formats() {
        let fixed = Sense::new(KEY_NOT_READY, ASC_NOT_READY, ASCQ_BECOMING_READY).to_fixed();
        assert_eq!(
            Sense::parse(&fixed),
            Some(Sense::new(0x2, 0x04, 0x01)),
            "fixed format, 18 bytes"
        );
        assert_eq!(
            Sense::parse(&fixed[..14]),
            Some(Sense::new(0x2, 0x04, 0x01)),
            "14 bytes still carry the codes"
        );
        assert_eq!(
            Sense::parse(&fixed[..8]),
            Some(Sense::new(0x2, 0, 0)),
            "8 bytes carry the key only"
        );
        assert_eq!(Sense::parse(&fixed[..2]), None, "too short for the key");
        assert_eq!(Sense::parse(&[]), None);
        // Descriptor format, the valid bit set on the response code.
        assert_eq!(
            Sense::parse(&[0xF2, 0x06, 0x29, 0x00, 0, 0, 0, 0]),
            Some(Sense::new(KEY_UNIT_ATTENTION, ASC_POWER_ON_RESET, 0))
        );
        assert_eq!(Sense::parse(&[0x00; 18]), None, "no valid response code");
    }

    /// The sense keys map to the statuses the disk class driver gives them; medium not present
    /// wins over the key; no sense at all is the device error.
    #[test]
    fn sense_maps_to_nt_status() {
        assert_eq!(
            Sense::new(KEY_NOT_READY, ASC_MEDIUM_NOT_PRESENT, 0).status(),
            STATUS_NO_MEDIA_IN_DEVICE
        );
        assert_eq!(
            Sense::new(KEY_UNIT_ATTENTION, ASC_MEDIUM_NOT_PRESENT, 0).status(),
            STATUS_NO_MEDIA_IN_DEVICE
        );
        assert_eq!(
            Sense::new(KEY_NOT_READY, ASC_NOT_READY, ASCQ_BECOMING_READY).status(),
            STATUS_DEVICE_NOT_READY
        );
        assert_eq!(
            Sense::new(KEY_MEDIUM_ERROR, 0x11, 0).status(),
            STATUS_DEVICE_DATA_ERROR
        );
        assert_eq!(
            Sense::new(KEY_ILLEGAL_REQUEST, 0x20, 0).status(),
            STATUS_INVALID_DEVICE_REQUEST
        );
        assert_eq!(
            Sense::new(KEY_DATA_PROTECT, 0x27, 0).status(),
            STATUS_MEDIA_WRITE_PROTECTED
        );
        for key in [KEY_NO_SENSE, KEY_HARDWARE_ERROR, KEY_UNIT_ATTENTION, 0xB] {
            assert_eq!(Sense::new(key, 0, 0).status(), STATUS_IO_DEVICE_ERROR);
        }
        assert_eq!(failed_status(None), STATUS_IO_DEVICE_ERROR);
        assert!(Sense::new(KEY_UNIT_ATTENTION, ASC_POWER_ON_RESET, 0).unit_attention());
        assert!(!Sense::new(KEY_NOT_READY, ASC_NOT_READY, 0x02).becoming_ready());
        assert!(Sense::new(KEY_RECOVERED_ERROR, 0x17, 0).recovered());
    }
}
