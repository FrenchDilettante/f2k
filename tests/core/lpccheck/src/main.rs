//! lpccheck.exe: a native program (ntdll alone, on the native runtime) that checks LPC's port
//! object, its datagrams (the LPC plan's slice L2) and its connections (L3) from user mode: two
//! threads of one process, then the program again as a connecting client ([`connect`]).
//! It reports on the debugger's channel what each call answered, as statuses, numbers Windows fixes
//! and relations (`cid self`, `id above`), never an address; and ends with [`STATUS`].
//!
//! - Creates: a named port in `\BaseNamedObjects`; the asked lengths past 256; the name again.
//! - Datagrams over the named port: an empty receive with a zero timeout, two datagrams sent and
//!   received in order (their headers: Type, lengths, the sender's CLIENT_ID, the ids), and the
//!   headers a send refuses (too long, a Type, a DataLength past TotalLength).
//! - A second thread blocked in the receive, woken by the main thread's datagram.
//! - An unnamed (unconnected) port: a datagram to itself.
//! - A waitable port: a wait on its handle, empty, after a datagram, after the receive.
//! - NtQueryInformationPort.
//! - Connections ([`connect`]'s notes).

#![no_std]
#![no_main]

mod connect;

use core::sync::atomic::{AtomicU32, Ordering};

use native::port::{self, Message, PortRequest};
use native::{debug, ClientId, Handle, Startup, Status, Wait, WideBuf};

native::entry!(main);

/// The status the program ends with: a value no failure path gives.
const STATUS: Status = 0x2A;
/// The named port's name, in `\BaseNamedObjects` (no smss makes another directory here).
const NAME: &str = "\\BaseNamedObjects\\f2k-lpccheck";
/// How long a receive the test expects to succeed may wait, in milliseconds.
const PATIENCE: u32 = 5000;

/// What the receiving thread saw: its message's type, its sender's thread id and its first data
/// byte, packed; zero until it received.
static SEEN: AtomicU32 = AtomicU32::new(0);
/// The named port's handle value, for the receiving thread.
static PORT: AtomicU32 = AtomicU32::new(0);

fn main(startup: &mut Startup) -> Status {
    let result = match connect::is_client(startup.command_line()) {
        true => connect::client(),
        false => run(startup),
    };
    match result {
        Ok(()) => STATUS,
        Err(status) => {
            debug!("lpccheck: failed: {status:#x}\n");
            status
        }
    }
}

/// A call's status: zero for success.
fn status_of<T>(result: &Result<T, Status>) -> Status {
    match result {
        Ok(_) => 0,
        Err(status) => *status,
    }
}

/// A port's create, asked `name`, `waitable` and the two lengths.
fn create(name: Option<&[u16]>, waitable: bool, info: u32, message: u32) -> Result<Handle, Status> {
    port::create_port(&PortRequest {
        name,
        waitable,
        max_connection_info: info,
        max_message: message,
        security: None,
    })
}

fn run(startup: &Startup) -> Result<(), Status> {
    let too_long = |_| native::STATUS_NAME_TOO_LONG;
    let name = WideBuf::<64>::of(NAME).map_err(too_long)?;
    let named = create(Some(name.units()), false, 256, 256);
    debug!("lpccheck: create named: {:#x}\n", status_of(&named));
    let named = named?;
    for (label, info, message) in [
        ("MaxConnectionInfoLength 257", 257, 256),
        ("MaxMessageLength 257", 256, 257),
    ] {
        let other =
            WideBuf::<64>::of("\\BaseNamedObjects\\f2k-lpccheck-other").map_err(too_long)?;
        let refused = create(Some(other.units()), false, info, message);
        debug!("lpccheck: create {label}: {:#x}\n", status_of(&refused));
    }
    let again = create(Some(name.units()), false, 0, 0);
    debug!("lpccheck: create again: {:#x}\n", status_of(&again));
    datagrams(&named)?;
    refusals(&named);
    blocked_receiver(named)?;
    unconnected()?;
    waitable()?;
    connect::server(startup)
}

/// The sender's own CLIENT_ID against a message's: "self", or "other".
fn whose(message: &Message, me: ClientId) -> &'static str {
    let sender = message.header.client_id;
    if sender == me {
        "self"
    } else {
        "other"
    }
}

/// An empty receive, then two datagrams sent and received in order.
fn datagrams(port: &Handle) -> Result<(), Status> {
    let me = native::current_client_id()?;
    let empty = port::receive(port, Some(0))?;
    debug!(
        "lpccheck: empty receive: {}\n",
        if empty.is_none() {
            "0x102"
        } else {
            "a message"
        }
    );
    port::request(port, &Message::of(b"one"))?;
    port::request(port, &Message::of(b"two"))?;
    let mut last = 0;
    for (index, expected) in [&b"one"[..], &b"two"[..]].into_iter().enumerate() {
        let received = port::receive(port, Some(PATIENCE))?.ok_or(native::STATUS_TIMEOUT)?;
        let header = received.message.header;
        let id = match (header.message_id, index) {
            (0, _) => "zero",
            (_, 0) => "nonzero",
            (id, _) if id > last => "above",
            _ => "not above",
        };
        last = header.message_id;
        debug!(
            "lpccheck: datagram {}: type {} lengths {}/{} cid {} id {} view {} context {} data {}\n",
            index + 1,
            header.kind,
            header.data_length,
            header.total_length,
            whose(&received.message, me),
            id,
            header.client_view_size,
            received.context,
            if received.message.data() == expected { "same" } else { "differs" },
        );
    }
    Ok(())
}

/// The headers a send refuses.
fn refusals(port: &Handle) {
    let mut long = Message::of(&[0x55; 0x131]);
    long.header.total_length = 0x149;
    let mut typed = Message::of(b"typed");
    typed.header.kind = 12;
    let mut short = Message::of(b"short");
    short.header.total_length = 0x18 + 4;
    for (label, message) in [("too long", long), ("typed", typed), ("short total", short)] {
        let result = port::request(port, &message);
        debug!("lpccheck: {label}: {:#x}\n", status_of(&result));
    }
}

/// The receiving thread: blocks on the named port until the main thread's datagram comes.
extern "system" fn receiver(_: u32) -> ! {
    let seen = match port::receive_on(PORT.load(Ordering::Acquire), None) {
        Ok(Some(received)) => {
            let header = received.message.header;
            (u32::from(header.kind) << 24)
                | ((header.client_id.thread & 0xFFFF) << 8)
                | u32::from(received.message.data[0])
        }
        Ok(None) | Err(_) => 0,
    };
    SEEN.store(seen, Ordering::Release);
    native::exit_thread(0)
}

/// A second thread blocks in the receive; the main thread's datagram wakes it.
fn blocked_receiver(port: Handle) -> Result<(), Status> {
    PORT.store(port.raw(), Ordering::Release);
    let thread = native::create_thread(receiver, 0, false)?;
    // Long enough for the thread to reach its wait; the datagram is received either way.
    native::delay(100);
    port::request(&port, &Message::of(b"wake"))?;
    let ended = thread.wait(Some(PATIENCE))?;
    let seen = SEEN.load(Ordering::Acquire);
    let me = native::current_client_id()?;
    debug!(
        "lpccheck: blocked receiver: ended {} type {} cid {} data {}\n",
        if ended == Wait::Signaled { "yes" } else { "no" },
        seen >> 24,
        if (seen >> 8) & 0xFFFF == me.thread & 0xFFFF {
            "sender"
        } else {
            "other"
        },
        if seen & 0xFF == u32::from(b'w') {
            "same"
        } else {
            "differs"
        },
    );
    drop(port);
    Ok(())
}

/// An unnamed port: its own connection port and peer, a datagram to itself.
fn unconnected() -> Result<(), Status> {
    let port = create(None, false, 0, 0);
    debug!("lpccheck: create unnamed: {:#x}\n", status_of(&port));
    let port = port?;
    port::request(&port, &Message::of(b"solo"))?;
    let received = port::receive(&port, Some(PATIENCE))?.ok_or(native::STATUS_TIMEOUT)?;
    debug!(
        "lpccheck: unconnected: type {} data {}\n",
        received.message.header.kind,
        if received.message.data() == b"solo" {
            "same"
        } else {
            "differs"
        },
    );
    let (status, returned) = port::query_information(&port);
    debug!("lpccheck: query: {status:#x} length {returned}\n");
    Ok(())
}

/// A wait's outcome as WaitForSingleObject's value: 0, or 0x102 for a timeout.
fn waited(result: Result<Wait, Status>) -> Status {
    match result {
        Ok(Wait::Signaled) => 0,
        Ok(Wait::TimedOut) => 0x102,
        Err(status) => status,
    }
}

/// A waitable port: its handle waited on with a zero timeout, empty, after a datagram, after the
/// receive.
fn waitable() -> Result<(), Status> {
    let port = create(None, true, 0, 0);
    debug!("lpccheck: create waitable: {:#x}\n", status_of(&port));
    let port = port?;
    let empty = waited(native::wait(&port, Some(0)));
    port::request(&port, &Message::of(b"tick"))?;
    let queued = waited(native::wait(&port, Some(0)));
    let received = port::receive(&port, Some(PATIENCE))?.ok_or(native::STATUS_TIMEOUT)?;
    let drained = waited(native::wait(&port, Some(0)));
    debug!(
        "lpccheck: waitable: empty {empty:#x} queued {queued:#x} drained {drained:#x} type {}\n",
        received.message.header.kind
    );
    Ok(())
}
