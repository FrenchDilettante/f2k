//! winlogon's shell hand-off: the Initial Command's shell started in session 0 once the logon
//! token is applied. The Initial Command arrives as a datagram on the port, its data the command
//! line's ASCII bytes; winlogon takes the command line's first word as the image, makes its NT
//! path, and creates the process suspended — only once this process holds the session's logon
//! token: the kernel copies a creator's token to a child only when that token is LocalSystem's,
//! so a shell created earlier would start under LocalSystem's token — then reads the shell's
//! token back through the shell's own process handle and reports it (its user and its logon
//! session's id), and resumes the shell. The shell's own token materializes at its first open as
//! the kernel's default for a child of a non-LocalSystem parent, which is the session's logon; a
//! genuine per-user hand-off (the shell holding a copy of the session's token) needs a kernel
//! change before multi-user logon. The hand-off happens once, on the first Initial Command after
//! the GINA answered the logon — a failed token application leaves it open, so a later command
//! retries it. The calls themselves are src/main.rs's; what is host-tested here is the decisions,
//! the parsing and the reports.

use core::fmt;

use native::{Wide, WideBuf};

/// The room of the command line the datagram carries, in units: a port's message carries at most
/// 0x148 bytes, its header's 0x18 among them.
pub const COMMAND_ROOM: usize = 0x148 - 0x18;

/// The room of the image's NT path, in units: the command line's word, a `\??\` prefix and an
/// `.exe` extension among them.
pub const PATH_ROOM: usize = 320;

const SPACE: u16 = b' ' as u16;
const TAB: u16 = b'\t' as u16;
const BACKSLASH: u16 = b'\\' as u16;
const DOT: u16 = b'.' as u16;

/// The command line the Initial Command's datagram carries, as units: each byte a unit (the
/// session manager sends the line as ASCII bytes). None past [`COMMAND_ROOM`] units.
pub fn command_line(data: &[u8]) -> Option<WideBuf<COMMAND_ROOM>> {
    let mut line = WideBuf::new();
    for &byte in data {
        line.push_units(&[u16::from(byte)]).ok()?;
    }
    Some(line)
}

/// The image the command line names: its first word, up to the first space or tab. Stand-in
/// scope: a quoted path (spaces inside the quotes) splits wrong here, and the create passes no
/// desktop or environment block — both gaps are the milestone-12 seam's, not this stand-in's.
pub fn image(command_line: &[u16]) -> &[u16] {
    let end = command_line
        .iter()
        .position(|&unit| unit == SPACE || unit == TAB)
        .unwrap_or(command_line.len());
    &command_line[..end]
}

/// The image's NT path, for the process create: an NT path (`\...`) as it is, a DOS path (one
/// with a `\` in it) under `\??\`, `.exe` appended when the last component names no extension.
/// None for an empty image or a bare name (no `\` at all: winlogon's stand-in starts paths, not
/// names to search for), and past [`PATH_ROOM`] units.
pub fn image_path(image: &[u16]) -> Option<WideBuf<PATH_ROOM>> {
    if image.is_empty() {
        return None;
    }
    let mut path = WideBuf::new();
    if image[0] == BACKSLASH {
        path.push_units(image).ok()?;
    } else {
        if !image.contains(&BACKSLASH) {
            return None;
        }
        path.push_str("\\??\\").ok()?;
        path.push_units(image).ok()?;
    }
    let name = image
        .rsplit(|&unit| unit == BACKSLASH)
        .next()
        .unwrap_or(image);
    if !name.contains(&DOT) {
        path.push_str(".exe").ok()?;
    }
    Some(path)
}

/// What an Initial Command datagram means for the hand-off, given whether the GINA answered the
/// logon attempt with a logon (`logon`) and whether the logon token has been applied (`applied`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandOff {
    /// Nothing: no logon was answered, or the hand-off already happened (it is once).
    None,
    /// Apply the session's logon token to this process, then start the shell — in that order:
    /// the kernel copies a creator's token to a child only when that token is LocalSystem's, so
    /// the ordering is what keeps the shell from being created under LocalSystem's token.
    ApplyThenStart,
}

/// The hand-off an Initial Command datagram makes: the token applied and the shell started after
/// it, on the first command after the logon; nothing otherwise.
pub fn hand_off(logon: bool, applied: bool) -> HandOff {
    match (logon, applied) {
        (true, false) => HandOff::ApplyThenStart,
        _ => HandOff::None,
    }
}

/// The hand-off state after an Initial Command's ApplyThenStart step, whose token application
/// answered `ok`: the token counts as applied only when the application succeeded, so a failed
/// application leaves the hand-off open and a later Initial Command retries it instead of losing
/// the shell for good.
pub fn applied_after(ok: bool, applied: bool) -> bool {
    applied || ok
}

/// The report of the shell started: `winlogon: shell started: <command line> (process <pid>)`.
pub fn started(command_line: &[u16], process: u32) -> Started<'_> {
    Started {
        command_line,
        process,
    }
}

/// winlogon's report of the shell it started.
pub struct Started<'a> {
    command_line: &'a [u16],
    process: u32,
}

impl fmt::Display for Started<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "winlogon: shell started: {} (process {})\n",
            Wide(self.command_line),
            self.process
        )
    }
}

/// The report of a shell that was not started: `winlogon: shell not started (<status>)`.
pub fn not_started(status: u32) -> NotStarted {
    NotStarted { status }
}

/// winlogon's report of a shell start that failed.
pub struct NotStarted {
    status: u32,
}

impl fmt::Display for NotStarted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "winlogon: shell not started ({:#010x})\n", self.status)
    }
}

/// STATUS_OBJECT_NAME_NOT_FOUND: the Initial Command's line makes no image path winlogon can
/// start — an empty first word, or a bare name no NT path is made from. Winlogon's own status
/// for its parse failure, named here rather than borrowed from the port loop's gone-away set: it
/// is the answer a create attempted on an unresolvable image name carries, keeping the parse
/// failure in the create failure's status family.
pub const NO_IMAGE_PATH: u32 = 0xC000_0034;

/// The report of an Initial Command whose line makes no image path:
/// `winlogon: shell not started: no image path (<status>)`.
pub fn no_image_path() -> NoImagePath {
    NoImagePath
}

/// winlogon's report of an Initial Command it could not make an image path from.
pub struct NoImagePath;

impl fmt::Display for NoImagePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "winlogon: shell not started: no image path ({:#010x})\n",
            NO_IMAGE_PATH
        )
    }
}

/// The report of a shell that was not resumed: `winlogon: shell not resumed (<status>)`.
pub fn not_resumed(status: u32) -> NotResumed {
    NotResumed { status }
}

/// winlogon's report of a shell whose first thread could not be resumed.
pub struct NotResumed {
    status: u32,
}

impl fmt::Display for NotResumed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "winlogon: shell not resumed ({:#010x})\n", self.status)
    }
}

/// The report of a shell token that could not be read: `winlogon: shell token not read
/// (<status>)`.
pub fn token_not_read(status: u32) -> TokenNotRead {
    TokenNotRead { status }
}

/// winlogon's report of a shell token read that failed.
pub struct TokenNotRead {
    status: u32,
}

impl fmt::Display for TokenNotRead {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "winlogon: shell token not read ({:#010x})\n",
            self.status
        )
    }
}

/// The report of the shell's token's user: `winlogon: shell token user: S-1-5-…`.
pub fn token_user(sid: &[u8]) -> TokenUser<'_> {
    TokenUser { sid }
}

/// winlogon's report of the shell token's user.
pub struct TokenUser<'a> {
    sid: &'a [u8],
}

impl fmt::Display for TokenUser<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "winlogon: shell token user: {}\n",
            native::token::SidText(self.sid)
        )
    }
}

/// The report of the shell's token's logon session's id: `winlogon: shell token logon id:
/// 0x0000c1a5`.
pub fn token_logon_id(id: u32) -> TokenLogonId {
    TokenLogonId { id }
}

/// winlogon's report of the shell token's logon session's id.
pub struct TokenLogonId {
    id: u32,
}

impl fmt::Display for TokenLogonId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "winlogon: shell token logon id: {:#010x}\n", self.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `text` as UTF-16 units.
    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    /// The command line: each ASCII byte a unit; past the room, none.
    #[test]
    fn the_command_line_is_the_datagrams_bytes_as_units() {
        let line = command_line(br"C:\WINNT\System32\userinit.exe").unwrap();
        assert_eq!(line.units(), units(r"C:\WINNT\System32\userinit.exe"));
        assert_eq!(command_line(b"").unwrap().units(), &[]);
        assert_eq!(
            command_line(&[0x41; COMMAND_ROOM]).unwrap().units().len(),
            COMMAND_ROOM
        );
        assert!(command_line(&[0x41; COMMAND_ROOM + 1]).is_none());
    }

    /// The image: the command line's first word.
    #[test]
    fn the_image_is_the_first_word() {
        assert_eq!(
            image(&units(r"C:\WINNT\System32\userinit.exe")),
            units(r"C:\WINNT\System32\userinit.exe")
        );
        assert_eq!(image(&units("userinit.exe /x")), units("userinit.exe"));
        assert_eq!(image(&units("a\tb")), units("a"));
        assert_eq!(image(&units("")), &[]);
    }

    /// The image's NT path: an NT path as it is, a DOS path under `\??\`, `.exe` appended when
    /// the last component has no extension; an empty image and a bare name give none.
    #[test]
    fn the_image_path_is_the_nt_path() {
        let path = |image: &str| image_path(&units(image)).map(|path| path.units().to_vec());
        assert_eq!(
            path(r"C:\WINNT\System32\userinit.exe"),
            Some(units(r"\??\C:\WINNT\System32\userinit.exe"))
        );
        assert_eq!(
            path(r"\??\C:\WINNT\System32\userinit.exe"),
            Some(units(r"\??\C:\WINNT\System32\userinit.exe"))
        );
        assert_eq!(
            path(r"C:\WINNT\System32\userinit"),
            Some(units(r"\??\C:\WINNT\System32\userinit.exe")),
            "the extension appended"
        );
        assert_eq!(path("userinit.exe"), None, "a bare name");
        assert_eq!(path(""), None, "an empty image");
    }

    /// The hand-off: the token applied and the shell started after it, once, on the first command
    /// after the logon; nothing without a logon or once applied.
    #[test]
    fn the_hand_off_is_once_and_after_the_logon() {
        assert_eq!(hand_off(true, false), HandOff::ApplyThenStart);
        assert_eq!(hand_off(true, true), HandOff::None, "already done");
        assert_eq!(hand_off(false, false), HandOff::None, "no logon");
        assert_eq!(hand_off(false, true), HandOff::None);
    }

    /// A failed token application does not close the hand-off: the state it leaves still answers
    /// a later Initial Command with ApplyThenStart, so the apply and the shell are retried
    /// instead of lost; only a succeeded application closes it.
    #[test]
    fn a_failed_apply_leaves_the_hand_off_open_for_a_retry() {
        let failed = applied_after(false, false);
        assert!(!failed, "a failed application applies nothing");
        assert_eq!(
            hand_off(true, failed),
            HandOff::ApplyThenStart,
            "a later command retries the apply and the shell"
        );
        let succeeded = applied_after(true, false);
        assert!(succeeded);
        assert_eq!(
            hand_off(true, succeeded),
            HandOff::None,
            "the hand-off is done"
        );
        assert!(applied_after(false, true), "an applied token stays applied");
    }

    /// The reports: the shell started, the failures, and the shell's token's user and logon id.
    #[test]
    fn the_reports_are_the_debug_lines() {
        assert_eq!(
            started(&units(r"C:\WINNT\System32\userinit.exe"), 40).to_string(),
            "winlogon: shell started: C:\\WINNT\\System32\\userinit.exe (process 40)\n"
        );
        assert_eq!(
            not_started(0xC000_0034).to_string(),
            "winlogon: shell not started (0xc0000034)\n"
        );
        assert_eq!(
            no_image_path().to_string(),
            "winlogon: shell not started: no image path (0xc0000034)\n"
        );
        assert_eq!(
            not_resumed(0xC000_0001).to_string(),
            "winlogon: shell not resumed (0xc0000001)\n"
        );
        assert_eq!(
            token_not_read(0xC000_0022).to_string(),
            "winlogon: shell token not read (0xc0000022)\n"
        );
        assert_eq!(
            token_user(&[1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0]).to_string(),
            "winlogon: shell token user: S-1-5-18\n"
        );
        assert_eq!(
            token_logon_id(0x0000_C1A5).to_string(),
            "winlogon: shell token logon id: 0x0000c1a5\n"
        );
    }
}
