//! The console server kernel32 reaches through ntdll's CsrClientCallServer: the message format
//! both sides share, and the server's rules over a console and a process's console handles.
//!
//! Windows 2000's kernel32 sends console work over an LPC port to csrss, whose console server owns
//! the console and its handle tables. F2K has no csrss: CsrClientCallServer raises one internal
//! system service, and the kernel's stand-in serves the message with these rules over the
//! console's state ([`Console`]: its input buffer ([`input`]), its mode, the line a line-mode read
//! is building, its screen buffers ([`screen`]: its own and those CreateConsoleScreenBuffer
//! makes, one active) and its title). Console handles stay outside the kernel's handle table, as
//! on Windows 2000: per process, (index << 2) | 3, the low two bits kernel32's CONSOLE_HANDLE test;
//! a fresh process's standard handles are indexes 0 to 2 (stdin 3, stdout 7, stderr 0xB).
//!
//! Windows 2000's: CsrClientCallServer's signature and answer (the message, an optional capture
//! buffer, the API number, the data's length; the message's ReturnValue); the header's layout
//! ([`header`]: the LPC header, the capture buffer pointer, the API number, the return value, a
//! reserved word, then the API's data, one structure per API ([`api`]), a union in Windows 2000's
//! CSR_API_MSG); the API numbers' high word, the console server's index, 2. F2K's own: the API
//! indexes and the structures' layouts (Windows 2000's are internal to kernel32 and csrss). The
//! server, being the kernel, reads the client's buffers in place: the capture buffer is carried,
//! not used. The public structures a call fills ([`Coord`], [`SmallRect`],
//! [`ConsoleScreenBufferInfo`]) are answered as their bytes, in dwords.
//!
//! The server never blocks. Where csrss holds a read's reply until its input arrives, F2K's
//! answers STATUS_PENDING (a line without its Enter, an empty input buffer), keeping what it took
//! (a line's characters stay in the line being built); kernel32 waits on the console's input-wait
//! handle, signaled while the input buffer holds records, and asks again.
//!
//! The console takes Ctrl+C for itself when its input mode processes input, and the Break key
//! (Ctrl+Pause) always. Neither becomes a record ([`input::take_control_keys`]): each raises a
//! control event ([`Console::key_byte`]'s answer) for the server to deliver, and ends a line-mode
//! read waiting for its line: its next ask is answered STATUS_ALERTED with no characters, what it
//! had typed dropped and left echoed, no ^C shown (Windows 2000's capture: success, 0 characters,
//! ERROR_OPERATION_ABORTED).

pub mod api;
pub mod base;
pub mod input;
pub mod layout;
pub mod line;
pub mod screen;
pub mod user;

mod abi;
mod buffers;
mod handles;
mod message;
mod output;
mod reads;
mod server;
mod settings;
mod state;
#[cfg(test)]
mod testkit;

pub use abi::{ConsoleScreenBufferInfo, Coord, SmallRect};
pub use api::Api;
pub use buffers::CONSOLE_TEXTMODE_BUFFER;
pub use handles::{Handles, Kind, HANDLE_FLAG_INHERIT, STANDARD_HANDLES};
pub use line::{Histories, Line, LINE_UNITS};
pub use message::{header, CsrApiMsg, PortMessage, CONSOLE_SERVER, DATA_WORDS, MESSAGE_BYTES};
pub use server::{serve, Client};
pub use state::{
    buffer_info,
    Console,
    CONSOLE_CP,
    CTRL_BREAK_EVENT,
    CTRL_C_EVENT,
    CTRL_LOGOFF_EVENT,
    CTRL_SHUTDOWN_EVENT,
    INPUT_MODE,
    LAYOUT,
    MADE_BUFFERS,
    OUTPUT_MODE,
    OWN_BUFFER,
    TITLE_UNITS,
};
