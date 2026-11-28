//! A process's name: its image's stem, and its image's file name (EPROCESS.ImageFileName).

/// A process's name: its image's file name without the extension, as its end report shows it — at
/// most [`NAME_ROOM`] bytes, as Windows 2000 keeps an image's name in its process
/// (EPROCESS.ImageFileName, sixteen bytes with the terminator). A byte past ASCII reads as `?`.
///
/// Beside it, the image's file name itself, its extension included and cut at the same room:
/// EPROCESS.ImageFileName proper, what the process listing (NtQuerySystemInformation's process
/// information, ToolHelp's `szExeFile` over it) names the process by on Windows 2000.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ProcessName {
    bytes: [u8; NAME_ROOM],
    length: u8,
    image: [u8; NAME_ROOM],
    image_length: u8,
}

/// A process name's room in bytes.
pub const NAME_ROOM: usize = 15;

/// `name`'s first [`NAME_ROOM`] bytes, a byte past ASCII (or a NUL) as `?`, and their count.
fn cut(name: &[u8]) -> ([u8; NAME_ROOM], u8) {
    let mut bytes = [0u8; NAME_ROOM];
    let length = name.len().min(NAME_ROOM);
    for (out, &byte) in bytes.iter_mut().zip(&name[..length]) {
        *out = if byte.is_ascii() && byte != 0 {
            byte
        } else {
            b'?'
        };
    }
    (bytes, length as u8)
}

impl ProcessName {
    /// The empty name (a record no process holds).
    pub(super) const EMPTY: ProcessName = ProcessName {
        bytes: [0; NAME_ROOM],
        length: 0,
        image: [0; NAME_ROOM],
        image_length: 0,
    };

    /// The name `name` gives, cut at its room; with no file known, it is the image's name too.
    pub fn new(name: &[u8]) -> Self {
        let (bytes, length) = cut(name);
        ProcessName {
            bytes,
            length,
            image: bytes,
            image_length: length,
        }
    }

    /// The name, its image's file name being `file_name`.
    pub fn with_image(self, file_name: &[u8]) -> Self {
        let (image, image_length) = cut(file_name);
        ProcessName {
            image,
            image_length,
            ..self
        }
    }

    /// The stem of the file name `file_name`: what precedes its first dot; the image's name is the
    /// file name.
    pub fn of_file(file_name: &[u8]) -> Self {
        let stem = file_name
            .iter()
            .position(|&byte| byte == b'.')
            .map_or(file_name, |dot| &file_name[..dot]);
        Self::new(stem).with_image(file_name)
    }

    /// The name, as text.
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.length as usize]).unwrap_or("?")
    }

    /// The image's file name (EPROCESS.ImageFileName), as text.
    pub fn image_file_name(&self) -> &str {
        core::str::from_utf8(&self.image[..self.image_length as usize]).unwrap_or("?")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A process's name: its image's file name without the extension, cut at fifteen bytes (the
    /// image name Windows keeps in a process), a byte past ASCII as `?`.
    #[test]
    fn a_process_is_named_by_its_images_stem() {
        assert_eq!(ProcessName::of_file(b"spawnkid.exe").as_str(), "spawnkid");
        assert_eq!(ProcessName::of_file(b"kid copy.exe").as_str(), "kid copy");
        assert_eq!(ProcessName::of_file(b"KIDCOPY").as_str(), "KIDCOPY");
        assert_eq!(ProcessName::of_file(b"a.b.exe").as_str(), "a");
        assert_eq!(
            ProcessName::of_file(b"averyveryverylongname.exe").as_str(),
            "averyveryverylo"
        );
        assert_eq!(ProcessName::new(b"caf\xe9").as_str(), "caf?");
        assert_eq!(ProcessName::new(b"").as_str(), "");
    }

    /// The image's file name keeps its extension, cut at the same fifteen bytes (Windows 2000's
    /// EPROCESS.ImageFileName); a name made without a file is its own image name.
    #[test]
    fn the_image_name_keeps_its_extension() {
        assert_eq!(
            ProcessName::of_file(b"spawnkid.exe").image_file_name(),
            "spawnkid.exe"
        );
        assert_eq!(
            ProcessName::of_file(b"averyveryverylongname.exe").image_file_name(),
            "averyveryverylo"
        );
        assert_eq!(ProcessName::new(b"stub").image_file_name(), "stub");
        let named = ProcessName::new(b"sched").with_image(b"sched.exe");
        assert_eq!(
            (named.as_str(), named.image_file_name()),
            ("sched", "sched.exe")
        );
    }
}
