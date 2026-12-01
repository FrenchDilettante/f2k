//! The registry's calls a native program makes, wrapped safely, as smss reads its configuration:
//! a key opened by its path (NtOpenKey), a value read by name (NtQueryValueKey,
//! KEY_VALUE_PARTIAL_INFORMATION) or by index (NtEnumerateValueKey, KEY_VALUE_FULL_INFORMATION),
//! set (NtSetValueKey) and deleted (NtDeleteValueKey), and the registry told the boot has gone far
//! enough (NtInitializeRegistry). An answer is read into the caller's buffer and parsed from its
//! bytes (no pointer into it is trusted).

#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub use calls::*;

/// A value: its type and its data's bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Value<'b> {
    pub kind: u32,
    pub data: &'b [u8],
}

/// A value of a listing: its name's bytes (UTF-16LE) too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NamedValue<'b> {
    pub name: &'b [u8],
    pub value: Value<'b>,
}

/// The little-endian word at `at` of `bytes`.
fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at + 4)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// KEY_VALUE_PARTIAL_INFORMATION's value (TitleIndex, Type, DataLength, then the data); none
/// when the answer is short of what it says.
pub fn partial(answer: &[u8]) -> Option<Value<'_>> {
    let kind = word(answer, 4)?;
    let length = word(answer, 8)? as usize;
    let data = answer.get(12..12 + length)?;
    Some(Value { kind, data })
}

/// KEY_VALUE_FULL_INFORMATION's named value (TitleIndex, Type, DataOffset, DataLength,
/// NameLength, then the name; the data at its offset); none when the answer is short of it.
pub fn full(answer: &[u8]) -> Option<NamedValue<'_>> {
    let kind = word(answer, 4)?;
    let offset = word(answer, 8)? as usize;
    let length = word(answer, 12)? as usize;
    let name_length = word(answer, 16)? as usize;
    let name = answer.get(20..20 + name_length)?;
    let data = answer.get(offset..offset + length)?;
    Some(NamedValue {
        name,
        value: Value { kind, data },
    })
}

/// The services themselves, on the target.
#[cfg(all(target_arch = "x86", target_os = "windows"))]
mod calls {
    use super::{full, partial, NamedValue, Value};
    use crate::object::ObjectAttributes;
    use crate::sys::{checked, Handle, Status, UnicodeString, OBJ_CASE_INSENSITIVE};

    /// The rights a key is opened with: reading it (KEY_READ), or setting its values too.
    pub const KEY_READ: u32 = 0x0002_0019;
    pub const KEY_SET_VALUE: u32 = 0x0002;

    /// STATUS_NO_MORE_ENTRIES: past a key's last value.
    const STATUS_NO_MORE_ENTRIES: Status = 0x8000_001A;

    /// The value information classes: KeyValueFullInformation and KeyValuePartialInformation.
    const FULL: u32 = 1;
    const PARTIAL: u32 = 2;

    #[link(name = "ntdll", kind = "raw-dylib", import_name_type = "undecorated")]
    unsafe extern "system" {
        fn NtOpenKey(handle: *mut u32, access: u32, attributes: *const ObjectAttributes) -> Status;
        fn NtQueryValueKey(
            key: u32,
            name: *const UnicodeString,
            class: u32,
            information: *mut u8,
            length: u32,
            returned: *mut u32,
        ) -> Status;
        fn NtEnumerateValueKey(
            key: u32,
            index: u32,
            class: u32,
            information: *mut u8,
            length: u32,
            returned: *mut u32,
        ) -> Status;
        fn NtSetValueKey(
            key: u32,
            name: *const UnicodeString,
            title_index: u32,
            kind: u32,
            data: *const u8,
            size: u32,
        ) -> Status;
        fn NtDeleteValueKey(key: u32, name: *const UnicodeString) -> Status;
        fn NtInitializeRegistry(condition: u32) -> Status;
    }

    /// An open key.
    #[derive(Debug)]
    pub struct Key(Handle);

    impl Key {
        /// NtOpenKey: the key at `path` (`\Registry\...`, or below `root`) with `access`.
        pub fn open(root: Option<&Key>, path: &[u16], access: u32) -> Result<Key, Status> {
            let name = UnicodeString::of(path)?;
            let attributes =
                ObjectAttributes::new(root.map(|key| &key.0), &name, OBJ_CASE_INSENSITIVE);
            let mut raw = 0;
            // SAFETY: the handle's slot on this frame, the attributes and their name borrowed for
            // the call.
            checked(unsafe { NtOpenKey(&raw mut raw, access, &raw const attributes) })?;
            Ok(Key(Handle::owned(raw)))
        }

        /// NtQueryValueKey: the value `name`, read into `buffer` (STATUS_BUFFER_OVERFLOW when it
        /// does not hold it, STATUS_OBJECT_NAME_NOT_FOUND when the key has none of the name).
        pub fn value<'b>(&self, name: &[u16], buffer: &'b mut [u8]) -> Result<Value<'b>, Status> {
            let name = UnicodeString::of(name)?;
            let mut returned = 0;
            // SAFETY: the name borrowed for the call; the buffer of its length and the returned
            // length on the caller's frame and this one.
            checked(unsafe {
                NtQueryValueKey(
                    self.0.raw(),
                    &raw const name,
                    PARTIAL,
                    buffer.as_mut_ptr(),
                    buffer.len() as u32,
                    &raw mut returned,
                )
            })?;
            let answer = &buffer[..(returned as usize).min(buffer.len())];
            partial(answer).ok_or(crate::sys::STATUS_NAME_TOO_LONG)
        }

        /// NtEnumerateValueKey: the key's value at `index` in its order, read into `buffer`; none
        /// past its last.
        pub fn enumerate<'b>(
            &self,
            index: u32,
            buffer: &'b mut [u8],
        ) -> Result<Option<NamedValue<'b>>, Status> {
            let mut returned = 0;
            // SAFETY: the buffer of its length and the returned length on the caller's frame and
            // this one.
            let status = unsafe {
                NtEnumerateValueKey(
                    self.0.raw(),
                    index,
                    FULL,
                    buffer.as_mut_ptr(),
                    buffer.len() as u32,
                    &raw mut returned,
                )
            };
            if status == STATUS_NO_MORE_ENTRIES {
                return Ok(None);
            }
            checked(status)?;
            let answer = &buffer[..(returned as usize).min(buffer.len())];
            full(answer)
                .map(Some)
                .ok_or(crate::sys::STATUS_NAME_TOO_LONG)
        }

        /// NtSetValueKey: the value `name` set to `kind` and `data` (the key opened with
        /// KEY_SET_VALUE).
        pub fn set(&self, name: &[u16], kind: u32, data: &[u8]) -> Result<(), Status> {
            let name = UnicodeString::of(name)?;
            // SAFETY: the name and the data borrowed for the call.
            checked(unsafe {
                NtSetValueKey(
                    self.0.raw(),
                    &raw const name,
                    0,
                    kind,
                    data.as_ptr(),
                    data.len() as u32,
                )
            })
        }

        /// NtDeleteValueKey: the value `name` deleted (the key opened with KEY_SET_VALUE).
        pub fn delete(&self, name: &[u16]) -> Result<(), Status> {
            let name = UnicodeString::of(name)?;
            // SAFETY: the name borrowed for the call.
            checked(unsafe { NtDeleteValueKey(self.0.raw(), &raw const name) })
        }
    }

    /// NtInitializeRegistry(`condition`): REG_INIT_BOOT_SM (0), smss's call once per boot.
    pub fn initialize_registry(condition: u16) -> Result<(), Status> {
        // SAFETY: a number alone.
        checked(unsafe { NtInitializeRegistry(u32::from(condition)) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A partial answer's type and data; one shorter than it says is none.
    #[test]
    fn a_partial_answer_parses() {
        let answer = [0, 0, 0, 0, 1, 0, 0, 0, 4, 0, 0, 0, b'N', 0, 0, 0, 0xCC];
        assert_eq!(
            partial(&answer),
            Some(Value {
                kind: 1,
                data: &[b'N', 0, 0, 0]
            })
        );
        assert_eq!(partial(&answer[..15]), None);
    }

    /// A full answer's name, then its data at its offset.
    #[test]
    fn a_full_answer_parses() {
        let mut answer = vec![0, 0, 0, 0, 4, 0, 0, 0, 24, 0, 0, 0, 4, 0, 0, 0, 4, 0, 0, 0];
        answer.extend([b'O', 0, b'S', 0, 7, 0, 0, 0]);
        let named = full(&answer).unwrap();
        assert_eq!(named.name, &[b'O', 0, b'S', 0]);
        assert_eq!(
            named.value,
            Value {
                kind: 4,
                data: &[7, 0, 0, 0]
            }
        );
        assert_eq!(full(&answer[..27]), None);
    }
}
