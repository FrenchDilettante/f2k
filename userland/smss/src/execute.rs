//! `BootExecute`: the native programs smss runs before anything else uses the volumes, one after
//! another, each to its end (Windows 2000's default, `autocheck autochk *`: autochk.exe checks
//! every volume).
//!
//! An entry is words: the keywords `autocheck` (a volume check's run), `async` (smss does not wait
//! for its end) and `debug` (started under the debugger: ignored here, F2K having no user-mode
//! debugging yet), any number of them first and in any case; then the image's name and its
//! arguments, which together are the program's command line (`autochk *`). A name without a path is
//! the system directory's (`\??\C:\WINNT\system32\`, the system root from smss's environment), a
//! DOS path is taken under `\??\`, an NT path (`\...`) as it is; a name without an extension gets
//! `.exe`. A missing image is passed over with a line, as Windows 2000 passes over autochk.exe on a
//! machine without it, and so is one that cannot be started; a program's exit status is reported,
//! never acted on.

use native::{Full, WideBuf};

use crate::config::is;

const SPACE: u16 = b' ' as u16;
const TAB: u16 = b'\t' as u16;
const BACKSLASH: u16 = b'\\' as u16;
const DOT: u16 = b'.' as u16;

/// The most units an image's NT path takes.
pub const MAX_PATH: usize = 300;

/// One `BootExecute` entry, parsed.
#[derive(Debug, PartialEq, Eq)]
pub struct Command<'e> {
    /// `autocheck` was given.
    pub autocheck: bool,
    /// smss waits for its end (no `async`).
    pub wait: bool,
    /// The image's name, as given.
    pub image: &'e [u16],
    /// The program's command line: the name and the arguments.
    pub command_line: &'e [u16],
}

/// The entry's command (see the module notes); none for one with no image named.
pub fn command(entry: &[u16]) -> Option<Command<'_>> {
    let (mut autocheck, mut wait) = (false, true);
    let mut rest = entry;
    loop {
        let start = rest.iter().position(|&unit| unit != SPACE && unit != TAB)?;
        rest = &rest[start..];
        let end = rest
            .iter()
            .position(|&unit| unit == SPACE || unit == TAB)
            .unwrap_or(rest.len());
        let word = &rest[..end];
        if is(word, "autocheck") {
            autocheck = true;
        } else if is(word, "async") {
            wait = false;
        } else if !is(word, "debug") {
            let command_line = rest;
            let trimmed = command_line
                .iter()
                .rposition(|&unit| unit != SPACE && unit != TAB)
                .map_or(0, |last| last + 1);
            return Some(Command {
                autocheck,
                wait,
                image: word,
                command_line: &command_line[..trimmed],
            });
        }
        rest = &rest[end..];
    }
}

/// The NT path of the image `image`, the system root being `system_root` (`C:\WINNT`; see the
/// module notes), or [`Full`] past [`MAX_PATH`] units.
pub fn image_path(system_root: &[u16], image: &[u16]) -> Result<WideBuf<MAX_PATH>, Full> {
    let mut path = WideBuf::new();
    if image.first() == Some(&BACKSLASH) {
        path.push_units(image)?;
    } else if image.contains(&BACKSLASH) {
        path.push_str("\\??\\")?;
        path.push_units(image)?;
    } else {
        path.push_str("\\??\\")?;
        path.push_units(system_root)?;
        path.push_str("\\system32\\")?;
        path.push_units(image)?;
    }
    let name = image
        .rsplit(|&unit| unit == BACKSLASH)
        .next()
        .unwrap_or(image);
    if !name.contains(&DOT) {
        path.push_str(".exe")?;
    }
    Ok(path)
}

#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub use calls::*;

/// The programs run on the target.
#[cfg(all(target_arch = "x86", target_os = "windows"))]
mod calls {
    use native::{create_process, debug, Startup, Status, Wide};

    use super::{command, image_path};
    use crate::config::{strings, wide};

    /// The statuses of an image that is not there: its file, or a directory on its path, missing.
    const STATUS_OBJECT_NAME_NOT_FOUND: Status = 0xC000_0034;
    const STATUS_OBJECT_PATH_NOT_FOUND: Status = 0xC000_003A;

    /// `list`'s entries (BootExecute's strings) run in turn (see the module notes).
    pub fn boot_execute(list: &[u16], startup: &Startup) {
        let fallback = wide::<12>("C:\\WINNT");
        let system_root = startup.variable("SystemRoot").unwrap_or(fallback.units());
        for entry in strings(list) {
            let Some(command) = command(entry) else {
                continue;
            };
            let Ok(path) = image_path(system_root, command.image) else {
                debug!(
                    "smss: BootExecute {}: image path too long, passed over\n",
                    Wide(entry)
                );
                continue;
            };
            let process = match create_process(path.units(), command.command_line) {
                Ok(process) => process,
                Err(STATUS_OBJECT_NAME_NOT_FOUND | STATUS_OBJECT_PATH_NOT_FOUND) => {
                    debug!(
                        "smss: BootExecute {}: {} not found, passed over\n",
                        Wide(entry),
                        Wide(path.units())
                    );
                    continue;
                }
                Err(status) => {
                    debug!(
                        "smss: BootExecute {}: not started ({:#010x})\n",
                        Wide(entry),
                        status
                    );
                    continue;
                }
            };
            if let Err(status) = process.resume() {
                debug!(
                    "smss: BootExecute {}: not resumed ({:#010x})\n",
                    Wide(entry),
                    status
                );
                continue;
            }
            if !command.wait {
                debug!("smss: BootExecute {}: started\n", Wide(entry));
                continue;
            }
            match process.wait(None).and_then(|_| process.exit_status()) {
                Ok(status) => debug!(
                    "smss: BootExecute {}: ended with {:#010x}\n",
                    Wide(entry),
                    status
                ),
                Err(status) => debug!(
                    "smss: BootExecute {}: not waited for ({:#010x})\n",
                    Wide(entry),
                    status
                ),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn shown(units: &[u16]) -> String {
        String::from_utf16_lossy(units)
    }

    /// Windows 2000's entry: a volume check, waited for, its command line the image and `*`.
    #[test]
    fn autocheck_autochk_runs_autochk_on_every_volume() {
        let entry = units("autocheck autochk *");
        let parsed = command(&entry).unwrap();
        assert!(parsed.autocheck && parsed.wait);
        assert_eq!(shown(parsed.image), "autochk");
        assert_eq!(shown(parsed.command_line), "autochk *");
        let path = image_path(&units("C:\\WINNT"), parsed.image).unwrap();
        assert_eq!(
            shown(path.units()),
            "\\??\\C:\\WINNT\\system32\\autochk.exe"
        );
    }

    /// Keywords in any case and order, extra spaces; `async` is not waited for; no image is none.
    #[test]
    fn the_keywords_come_first() {
        let entry = units("  ASYNC\tdebug  AutoCheck  check.exe  /f  ");
        let parsed = command(&entry).unwrap();
        assert!(parsed.autocheck && !parsed.wait);
        assert_eq!(shown(parsed.image), "check.exe");
        assert_eq!(shown(parsed.command_line), "check.exe  /f");
        let plain = units("native");
        assert_eq!(
            command(&plain),
            Some(Command {
                autocheck: false,
                wait: true,
                image: &plain,
                command_line: &plain
            })
        );
        assert_eq!(command(&units("autocheck  ")), None);
        assert_eq!(command(&[]), None);
    }

    /// A name with a path keeps it: a DOS path under `\??\`, an NT path as it is; an extension is
    /// kept, a missing one is `.exe`.
    #[test]
    fn an_image_path_is_an_nt_path() {
        let root = units("C:\\WINNT");
        let path = |image: &str| shown(image_path(&root, &units(image)).unwrap().units());
        assert_eq!(path("check.com"), "\\??\\C:\\WINNT\\system32\\check.com");
        assert_eq!(path("D:\\tools\\fix"), "\\??\\D:\\tools\\fix.exe");
        assert_eq!(path("\\SystemRoot\\x.exe"), "\\SystemRoot\\x.exe");
        assert_eq!(path("C:\\a.b\\fix"), "\\??\\C:\\a.b\\fix.exe");
        assert_eq!(
            image_path(&root, &[b'x' as u16; MAX_PATH]).err(),
            Some(Full)
        );
    }
}
