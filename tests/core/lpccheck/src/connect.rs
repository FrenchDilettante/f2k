//! Connections (the LPC plan's slice L3), two processes: the program is the server, and runs itself
//! again as the client (its command line ending in [`CLIENT_ARGUMENT`]).
//!
//! - The server: a connect to a missing name; then the client's requests, each taken with
//!   NtListenPort: the first (its header and information) refused with information of its own,
//!   after an accept naming a wrong MessageId and one naming no thread; the second (the client's
//!   secure connect requiring the server's own user: the one requiring SYSTEM never comes) accepted
//!   with a PortContext and information of its own, the completion refused on the connection port,
//!   made, and refused again; then a datagram each way on the connected pair.
//! - The client (reports `lpckid:`): the refused connect (its status and the information back), the
//!   secure connect requiring S-1-5-18 (STATUS_SERVER_SID_MISMATCH), the secure connect requiring
//!   its own user (the handle, MaxMessageLength, the information back cut at what it offered), then
//!   a datagram each way.

use native::port::{self, ConnectRequest, Message, PortRequest};
use native::{debug, ClientId, Startup, Status, WideBuf};

/// The client's argument.
pub const CLIENT_ARGUMENT: &str = " --client";
/// The connection port's name.
const NAME: &str = "\\BaseNamedObjects\\f2k-lpccheck-connect";
/// How long a receive or the client's end may take, in milliseconds.
const PATIENCE: u32 = 5000;
/// The PortContext the server gives the connection.
const CONTEXT: u32 = 0x1234;
/// STATUS_UNSUCCESSFUL: a step that gave nothing (no handle, no SID).
const STATUS_UNSUCCESSFUL: Status = 0xC000_0001;
/// LocalSystem's SID, S-1-5-18.
const SYSTEM_SID: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];

fn too_long<T>(_: T) -> Status {
    native::STATUS_NAME_TOO_LONG
}

/// Whether the command line is the client's: it ends in [`CLIENT_ARGUMENT`].
pub fn is_client(command_line: &[u16]) -> bool {
    let length = CLIENT_ARGUMENT.len();
    command_line.len() >= length
        && command_line[command_line.len() - length..]
            .iter()
            .copied()
            .eq(CLIENT_ARGUMENT.encode_utf16())
}

/// "same" when `data` begins with `expected`, "differs" otherwise.
fn same(data: &[u8], expected: &[u8]) -> &'static str {
    if data.starts_with(expected) {
        "same"
    } else {
        "differs"
    }
}

/// A call's status: zero for success.
fn status_of<T>(result: &Result<T, Status>) -> Status {
    match result {
        Ok(_) => 0,
        Err(status) => *status,
    }
}

/// The answer to `request`: `info` as its data, its CLIENT_ID and MessageId the request's.
fn answer(request: &Message, info: &[u8]) -> Message {
    let mut answer = Message::of(info);
    answer.header.client_id = request.header.client_id;
    answer.header.message_id = request.header.message_id;
    answer
}

/// The server: see the module notes.
pub fn server(startup: &Startup) -> Result<(), Status> {
    let name = WideBuf::<64>::of(NAME).map_err(too_long)?;
    let connection = port::create_port(&PortRequest {
        name: Some(name.units()),
        waitable: false,
        max_connection_info: 256,
        max_message: 256,
        security: None,
    })?;
    let missing =
        WideBuf::<64>::of("\\BaseNamedObjects\\f2k-lpccheck-missing").map_err(too_long)?;
    let mut nothing = [0u8; 4];
    let reply = port::connect(&mut ConnectRequest {
        name: missing.units(),
        required_sid: None,
        info: &mut nothing,
        offered: 0,
    })?;
    debug!("lpccheck: connect missing: {:#x}\n", reply.status);

    let mut image = WideBuf::<300>::of("\\??\\").map_err(too_long)?;
    image.push_units(startup.image_path()).map_err(too_long)?;
    let mut command_line = WideBuf::<64>::of("lpccheck.exe").map_err(too_long)?;
    command_line.push_str(CLIENT_ARGUMENT).map_err(too_long)?;
    let client = native::create_process(image.units(), command_line.units())?;
    client.resume()?;
    let whose = |id: ClientId| {
        if id.process == client.client_id.process {
            "client"
        } else {
            "other"
        }
    };

    let request = port::listen(&connection)?;
    let header = request.header;
    debug!(
        "lpccheck: request 1: type {} lengths {}/{} cid {} id {} view {} data {}\n",
        header.kind,
        header.data_length,
        header.total_length,
        whose(header.client_id),
        if header.message_id != 0 {
            "nonzero"
        } else {
            "zero"
        },
        header.client_view_size,
        same(request.data(), b"hello"),
    );
    let mut wrong = answer(&request, b"");
    wrong.header.message_id = header.message_id.wrapping_add(1000);
    let refused = port::accept(&wrong, 0, true);
    debug!("lpccheck: accept wrong id: {:#x}\n", status_of(&refused));
    let mut nobody = answer(&request, b"");
    nobody.header.client_id.thread = 0xFFFC;
    let refused = port::accept(&nobody, 0, true);
    debug!("lpccheck: accept no thread: {:#x}\n", status_of(&refused));
    let refused = port::accept(&answer(&request, b"nope!"), 0, false);
    debug!("lpccheck: refuse: {:#x}\n", status_of(&refused));

    let request = port::listen(&connection)?;
    let header = request.header;
    debug!(
        "lpccheck: request 2: type {} lengths {}/{} cid {} data {}\n",
        header.kind,
        header.data_length,
        header.total_length,
        whose(header.client_id),
        same(request.data(), b"again"),
    );
    let accepted = port::accept(&answer(&request, b"welcome"), CONTEXT, true);
    debug!("lpccheck: accept: {:#x}\n", status_of(&accepted));
    let server = accepted?.ok_or(STATUS_UNSUCCESSFUL)?;
    let on_connection = port::complete(&connection);
    debug!(
        "lpccheck: complete connection port: {:#x}\n",
        status_of(&on_connection)
    );
    let completed = port::complete(&server);
    debug!("lpccheck: complete: {:#x}\n", status_of(&completed));
    let again = port::complete(&server);
    debug!("lpccheck: complete again: {:#x}\n", status_of(&again));

    let received = port::receive(&server, Some(PATIENCE))?.ok_or(native::STATUS_TIMEOUT)?;
    let header = received.message.header;
    debug!(
        "lpccheck: from the client: type {} cid {} context {:#x} data {}\n",
        header.kind,
        whose(header.client_id),
        received.context,
        same(received.message.data(), b"ping"),
    );
    port::request(&server, &Message::of(b"pong"))?;
    let ended = client.wait(Some(PATIENCE))?;
    debug!(
        "lpccheck: client ended: {} status {:#x}\n",
        if ended == native::Wait::Signaled {
            "yes"
        } else {
            "no"
        },
        client.exit_status()?
    );
    Ok(())
}

/// The client's SID: its token's user.
fn own_user(out: &mut [u8]) -> Result<&[u8], Status> {
    let token = native::token::open_process_token()?;
    let answer = native::token::query(&token, native::token::TOKEN_USER, out)?;
    native::token::user_sid(answer).ok_or(STATUS_UNSUCCESSFUL)
}

/// The client: see the module notes.
pub fn client() -> Result<(), Status> {
    let name = WideBuf::<64>::of(NAME).map_err(too_long)?;
    let mut info = [0u8; 16];
    info[..5].copy_from_slice(b"hello");
    let reply = port::connect(&mut ConnectRequest {
        name: name.units(),
        required_sid: None,
        info: &mut info,
        offered: 5,
    })?;
    debug!(
        "lpckid: refused: {:#x} port {} info {} {}\n",
        reply.status,
        if reply.port.is_some() { "yes" } else { "no" },
        reply.info_length,
        same(&info, b"nope!"),
    );

    let mut info = *b"never";
    let reply = port::connect(&mut ConnectRequest {
        name: name.units(),
        required_sid: Some(&SYSTEM_SID),
        info: &mut info,
        offered: 5,
    })?;
    debug!("lpckid: secure SYSTEM: {:#x}\n", reply.status);

    let mut user = [0u8; 64];
    let user = own_user(&mut user)?;
    let mut info = [0u8; 16];
    info[..5].copy_from_slice(b"again");
    let reply = port::connect(&mut ConnectRequest {
        name: name.units(),
        required_sid: Some(user),
        info: &mut info,
        offered: 16,
    })?;
    debug!(
        "lpckid: secure own user: {:#x} port {} max message {:#x} info {} {}\n",
        reply.status,
        if reply.port.is_some() { "yes" } else { "no" },
        reply.max_message,
        reply.info_length,
        same(&info, b"welcome"),
    );
    let port = reply.port.ok_or(reply.status)?;
    port::request(&port, &Message::of(b"ping"))?;
    let received = port::receive(&port, Some(PATIENCE))?.ok_or(native::STATUS_TIMEOUT)?;
    let header = received.message.header;
    let me = native::current_client_id()?;
    debug!(
        "lpckid: from the server: type {} cid {} context {:#x} data {}\n",
        header.kind,
        if header.client_id.process == me.process {
            "self"
        } else {
            "server"
        },
        received.context,
        same(received.message.data(), b"pong"),
    );
    Ok(())
}
