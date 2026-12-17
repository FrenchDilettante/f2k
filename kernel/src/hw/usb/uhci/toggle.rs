//! The bulk data toggles the UHCI driver tracks on the host side, one per (device address,
//! endpoint number, direction).
//!
//! USB 2.0 §8.6 keeps a data toggle per endpoint on both sides of the wire: a packet whose
//! DATA0/DATA1 PID does not match the receiver's toggle is acknowledged and dropped. The host
//! side must therefore keep each device's endpoints apart (two mass-storage sticks both use
//! 0x81/0x02) and return an endpoint to DATA0 whenever the device does (§9.4.5: after
//! SET_CONFIGURATION, SET_INTERFACE and CLEAR_FEATURE(ENDPOINT_HALT)).
//!
//! The state is a fixed bitmap — one 32-bit word per address (0..=127), the OUT endpoints
//! 0..=15 in bits 0-15 and the IN endpoints in bits 16-31 — so the transfer path never
//! allocates. A set bit means the endpoint's next packet is DATA1.

/// Every device's bulk data toggles: 128 addresses × 32 endpoint/direction bits.
pub struct Toggles {
    words: [u32; 128],
}

/// The address's word index (the 7-bit address field).
const fn slot(address: u8) -> usize {
    (address & 0x7F) as usize
}

/// The endpoint's bit within its device's word: the number (low 4 bits) plus 16 for an IN
/// endpoint (bit 7 set).
const fn bit(endpoint: u8) -> u32 {
    let number = (endpoint & 0x0F) as u32;
    let input = (endpoint >> 7) as u32;
    1 << (number + 16 * input)
}

impl Toggles {
    /// Every endpoint of every device at DATA0.
    pub const fn new() -> Self {
        Toggles { words: [0; 128] }
    }

    /// The endpoint's current toggle: true when its next packet is DATA1.
    pub const fn get(&self, address: u8, endpoint: u8) -> bool {
        self.words[slot(address)] & bit(endpoint) != 0
    }

    /// Advance the endpoint's toggle by `packets` packets (only the count's parity matters).
    pub fn advance(&mut self, address: u8, endpoint: u8, packets: u32) {
        if packets & 1 == 1 {
            self.words[slot(address)] ^= bit(endpoint);
        }
    }

    /// Return one endpoint (number and direction) to DATA0.
    pub fn reset(&mut self, address: u8, endpoint: u8) {
        self.words[slot(address)] &= !bit(endpoint);
    }

    /// Return every endpoint of one device, both directions, to DATA0.
    pub fn reset_device(&mut self, address: u8) {
        self.words[slot(address)] = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_devices_with_the_same_endpoints_toggle_independently() {
        let mut toggles = Toggles::new();
        toggles.advance(1, 0x81, 1);
        toggles.advance(1, 0x02, 3);
        assert!(toggles.get(1, 0x81));
        assert!(toggles.get(1, 0x02));
        assert!(!toggles.get(2, 0x81), "device 2 starts at DATA0");
        assert!(!toggles.get(2, 0x02), "device 2 starts at DATA0");
        toggles.advance(2, 0x81, 1);
        toggles.advance(1, 0x81, 1);
        assert!(toggles.get(2, 0x81));
        assert!(!toggles.get(1, 0x81));
    }

    #[test]
    fn in_and_out_of_one_endpoint_number_toggle_independently() {
        let mut toggles = Toggles::new();
        toggles.advance(3, 0x81, 1);
        assert!(toggles.get(3, 0x81));
        assert!(!toggles.get(3, 0x01));
        toggles.advance(3, 0x01, 1);
        toggles.reset(3, 0x81);
        assert!(!toggles.get(3, 0x81));
        assert!(toggles.get(3, 0x01), "resetting IN leaves OUT alone");
    }

    #[test]
    fn an_even_packet_count_keeps_the_toggle() {
        let mut toggles = Toggles::new();
        toggles.advance(4, 0x82, 8);
        assert!(!toggles.get(4, 0x82));
        toggles.advance(4, 0x82, 0);
        assert!(!toggles.get(4, 0x82));
    }

    #[test]
    fn a_device_reset_returns_only_that_device_to_data0() {
        let mut toggles = Toggles::new();
        for address in [1, 127] {
            toggles.advance(address, 0x8F, 1);
            toggles.advance(address, 0x0F, 1);
            toggles.advance(address, 0x81, 1);
        }
        toggles.reset_device(127);
        assert!(!toggles.get(127, 0x8F));
        assert!(!toggles.get(127, 0x0F));
        assert!(!toggles.get(127, 0x81));
        assert!(toggles.get(1, 0x8F));
        assert!(toggles.get(1, 0x0F));
        assert!(toggles.get(1, 0x81));
    }
}
