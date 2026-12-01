//! The threads' LPC state (ETHREAD's Lpc* fields), by thread index: what a thread last received,
//! which NtReplyPort and the reply half of NtReplyWaitReceivePort will check a reply against.

use crate::slots::{entries_per_page, Record, SideTable};

/// One thread's LPC state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThreadLpc {
    /// The id of the message it last received (LpcReceivedMessageId).
    pub received_id: u32,
    /// Whether that id still names a message it may reply to (LpcReceivedMsgIdValid).
    pub received_valid: bool,
}

impl ThreadLpc {
    /// A thread that received nothing.
    pub const NONE: ThreadLpc = ThreadLpc {
        received_id: 0,
        received_valid: false,
    };
}

// SAFETY: writes a whole record.
unsafe impl Record for ThreadLpc {
    unsafe fn write_fresh(at: *mut Self, _: u32) {
        // SAFETY: the caller's contract.
        unsafe { at.write(ThreadLpc::NONE) };
    }
}

/// The threads' records, at their thread objects' indices, made as each first takes part in LPC
/// and kept at their peak.
pub type Threads = SideTable<ThreadLpc, { entries_per_page::<ThreadLpc>() }>;
