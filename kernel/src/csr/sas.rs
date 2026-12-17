//! The secure attention sequence (SAS): Ctrl+Alt+Del recognized in the console's key-event
//! stream and routed to winlogon's port as a datagram, for winlogon to take to the GINA's Wlx*SAS
//! dispatch.
//!
//! The chord is recognized here, in the console server's input path, from the key event records
//! both producers feed it — the PS/2 byte path's producer ([`super::key_byte`]) and the
//! transport-independent seam ([`super::key_event`]): a Delete key-down carrying both a Ctrl and an
//! Alt in its control-key state is the chord ([`is_sas`]). A recognized chord is queued
//! ([`Pending`]) for the console's control thread, which runs at the passive level and delivers
//! it ([`deliver_pending`]): a datagram on winlogon's port, its data the tag [`SAS_TAG`] and the
//! SAS type ([`WLX_SAS_TYPE_CTRL_ALT_DEL`]), queued on the port itself as a datagram sent through
//! a connection port is. A DPC cannot take the object directory's or the LPC's locks, so the
//! send waits for the control thread, as a control event's delivery does.

use rtl::console::input::{
    KeyEventRecord,
    LEFT_ALT_PRESSED,
    LEFT_CTRL_PRESSED,
    RIGHT_ALT_PRESSED,
    RIGHT_CTRL_PRESSED,
};
use rtl::console::layout::VK_DELETE;

/// The Ctrl bits of a key event's control-key state: either Ctrl counts.
const CTRL: u32 = LEFT_CTRL_PRESSED | RIGHT_CTRL_PRESSED;

/// The Alt bits of a key event's control-key state: either Alt counts.
const ALT: u32 = LEFT_ALT_PRESSED | RIGHT_ALT_PRESSED;

/// Whether `record` is the secure attention sequence: a Delete key-down with a Ctrl and an Alt
/// held. The control-key state every record carries makes the chord a property of the one
/// record, whichever transport produced it.
pub fn is_sas(record: &KeyEventRecord) -> bool {
    record.key_down != 0
        && record.virtual_key_code == u16::from(VK_DELETE)
        && record.control_key_state & CTRL != 0
        && record.control_key_state & ALT != 0
}

/// WLX_SAS_TYPE_CTRL_ALT_DEL: the SAS type the chord carries.
pub const WLX_SAS_TYPE_CTRL_ALT_DEL: u8 = 1;

/// The tag a SAS datagram's first data byte carries, telling it from another message on winlogon's
/// port (the Initial Command's request, whose data is the command line's bytes).
pub const SAS_TAG: u8 = 1;

/// The SAS datagram's data: the tag, then the SAS type.
pub const fn datagram_data() -> [u8; 2] {
    [SAS_TAG, WLX_SAS_TYPE_CTRL_ALT_DEL]
}

/// The recognized chords waiting for the control thread: how many (each delivered as its own
/// datagram).
pub struct Pending(u32);

impl Pending {
    /// No chord waiting.
    pub const fn new() -> Self {
        Pending(0)
    }

    /// One more chord recognized.
    pub fn raise(&mut self) {
        self.0 = self.0.saturating_add(1);
    }

    /// Take one chord waiting; false when none waits.
    pub fn take(&mut self) -> bool {
        if self.0 == 0 {
            false
        } else {
            self.0 -= 1;
            true
        }
    }

    /// Whether a chord waits for the control thread.
    pub fn has_pending(&self) -> bool {
        self.0 != 0
    }
}

/// The control thread's step at the passive level: every chord recognized since the last look,
/// each delivered as a datagram on winlogon's port. A port that is not there, or a datagram that
/// does not queue, is logged and the chord dropped — as a control event the queue is full for is.
#[cfg(target_arch = "x86")]
pub fn deliver_pending() {
    use crate::level::{raised, Dispatch};
    loop {
        let pending = raised::<Dispatch, _>(|dispatch| super::SERVER.get(dispatch).sas.take());
        if !pending {
            return;
        }
        route();
    }
}

/// Deliver one chord: the SAS datagram queued on winlogon's port. The port is looked up by name
/// in the object directory and the datagram sent through it as NtRequestPort sends one; both need
/// the passive level, which the control thread has.
#[cfg(target_arch = "x86")]
fn route() {
    use crate::level::{At, Passive};
    use crate::lpc::MessageBuf;
    use crate::nt::attributes::Name;
    use crate::ob::{locked, reference_by_path, Lookup};

    /// winlogon's port's name: where the session's messages, the SAS among them, go.
    const WINLOGON_PORT: &str = "\\BaseNamedObjects\\f2k-winlogon";

    let mut path = Name::new();
    for unit in WINLOGON_PORT.encode_utf16() {
        path.push(unit);
    }
    let port = reference_by_path(
        None,
        &mut path,
        Lookup {
            case_insensitive: false,
            open_link: false,
        },
    )
    .ok()
    .and_then(|reference| locked(|directory| directory.port_of(reference.id())));
    let Some(port) = port else {
        crate::klog!(
            File,
            "sas",
            "sas: winlogon's port not found: the SAS is dropped"
        );
        return;
    };
    let data = datagram_data();
    let mut message = MessageBuf::EMPTY;
    message.header.data_length = data.len() as u16;
    message.header.total_length = (rtl::nt::lpc::PORT_MESSAGE_SIZE as u16) + data.len() as u16;
    message.data[..data.len()].copy_from_slice(&data);
    // The sender the datagram is stamped with: the control thread is a system thread, with no
    // current process, so the System process's CLIENT_ID stands for it.
    let thread = crate::sched::current_thread();
    let unique_thread = crate::level::raised::<crate::level::Dispatch, _>(|dispatch| {
        crate::sched::DISPATCHER
            .get(dispatch)
            .thread(thread)
            .thread_id()
    });
    let sender = rtl::nt::ClientId {
        unique_process: crate::process::SYSTEM_PROCESS_ID,
        unique_thread,
    };
    // SAFETY: a passive entry (see `At::enter`): the control thread runs at the passive level, and
    // the token stays on this thread, dropped with this frame.
    let mut passive = unsafe { At::<Passive>::enter() };
    if crate::lpc::send_datagram(&mut passive, port, &message, sender).is_err() {
        crate::klog!(
            File,
            "sas",
            "sas: the datagram to winlogon's port did not queue: the SAS is dropped"
        );
    }
}

#[cfg(test)]
mod tests {
    use rtl::console::input::{
        CAPSLOCK_ON,
        LEFT_ALT_PRESSED,
        LEFT_CTRL_PRESSED,
        RIGHT_ALT_PRESSED,
        RIGHT_CTRL_PRESSED,
        SHIFT_PRESSED,
    };

    use super::*;

    /// A key event record: a key-down (`down`) of `key`, with `state` in its control-key state.
    fn record(down: bool, key: u8, state: u32) -> KeyEventRecord {
        KeyEventRecord {
            key_down: u32::from(down),
            repeat_count: 1,
            virtual_key_code: u16::from(key),
            virtual_scan_code: 0,
            char: 0,
            control_key_state: state,
        }
    }

    /// The chord: a Delete key-down with a Ctrl and an Alt — either side's, Shift aside, a
    /// key-up never; any other key with the modifiers is not it.
    #[test]
    fn the_chord_is_delete_down_with_ctrl_and_alt() {
        const CAD: u32 = LEFT_CTRL_PRESSED | LEFT_ALT_PRESSED;
        assert!(is_sas(&record(true, VK_DELETE, CAD)));
        assert!(is_sas(&record(
            true,
            VK_DELETE,
            RIGHT_CTRL_PRESSED | RIGHT_ALT_PRESSED
        )));
        assert!(is_sas(&record(
            true,
            VK_DELETE,
            CAD | RIGHT_CTRL_PRESSED | RIGHT_ALT_PRESSED
        )));
        assert!(is_sas(&record(
            true,
            VK_DELETE,
            CAD | SHIFT_PRESSED | CAPSLOCK_ON
        )));
        // A key-up is not the chord, modifiers or not.
        assert!(!is_sas(&record(false, VK_DELETE, CAD)));
        // A Ctrl alone, an Alt alone, neither, or another key entirely is not it.
        assert!(!is_sas(&record(true, VK_DELETE, LEFT_CTRL_PRESSED)));
        assert!(!is_sas(&record(true, VK_DELETE, LEFT_ALT_PRESSED)));
        assert!(!is_sas(&record(true, VK_DELETE, 0)));
        assert!(!is_sas(&record(true, b'A', CAD)));
        assert!(!is_sas(&record(true, 0x2E, SHIFT_PRESSED)));
    }

    /// The datagram's data: the tag, then the SAS type.
    #[test]
    fn the_datagram_carries_the_tag_and_the_type() {
        assert_eq!(datagram_data(), [SAS_TAG, WLX_SAS_TYPE_CTRL_ALT_DEL]);
        assert_eq!(SAS_TAG, 1);
        assert_eq!(WLX_SAS_TYPE_CTRL_ALT_DEL, 1);
    }

    /// The pending chords: raised ones are taken one at a time, in order, until none is left.
    #[test]
    fn the_pending_chords_are_taken_one_at_a_time() {
        let mut pending = Pending::new();
        assert!(!pending.has_pending());
        assert!(!pending.take());
        pending.raise();
        pending.raise();
        assert!(pending.has_pending());
        assert!(pending.take());
        assert!(pending.has_pending());
        assert!(pending.take());
        assert!(!pending.has_pending());
        assert!(!pending.take());
    }
}
