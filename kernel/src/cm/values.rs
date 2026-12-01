//! Values: set, query, delete, and the listing in the order they were first set.

use rtl::text::eq_ignore_case;

use super::records::{Key, Value};
use super::registry::{Need, Registry};
use super::storage::{Blob, Large, Pages, MAX_VALUE_DATA, QUOTA_PAGES, RESERVE_PAGES, SMALL_DATA};
use crate::mem::pool::pages_for;
use crate::status::*;

/// The longest value name, in units: the documented limit, 16383 characters.
pub const MAX_VALUE_NAME: usize = 16383;

/// REG_SZ: a value's type, a NUL-terminated string.
pub const REG_SZ: u32 = 1;

/// REG_EXPAND_SZ: a value's type, a NUL-terminated string holding `%NAME%` references, which its
/// reader expands through an environment.
pub const REG_EXPAND_SZ: u32 = 2;

/// REG_DWORD: a value's type, a 32-bit number, little-endian.
pub const REG_DWORD: u32 = 4;

/// REG_MULTI_SZ: a value's type, NUL-terminated strings one after another, an empty one last.
pub const REG_MULTI_SZ: u32 = 7;

/// What a value's information classes report about it; the name as [`KeyInfo`](super::KeyInfo)'s.
pub struct ValueInfo<'a> {
    pub kind: u32,
    pub name: &'a [u8],
    pub data: &'a [u8],
}

impl Registry {
    /// The live value of record `key` named `name`.
    pub(super) fn find_value(&self, key: u16, name: &[u16]) -> Option<u32> {
        self.values
            .iter()
            .find(|(_, value)| value.key == key && eq_ignore_case(value.name.units(), name))
            .map(|(slot, _)| slot)
    }

    /// The live value record `slot`.
    pub(super) fn value(&self, slot: u32) -> &Value {
        self.values.get(slot).expect("a live value's record")
    }

    /// [`Registry::value`], to change.
    pub(super) fn value_mut(&mut self, slot: u32) -> &mut Value {
        self.values.get_mut(slot).expect("a live value's record")
    }

    pub(super) fn value_info(&self, slot: u32) -> ValueInfo<'_> {
        let value = self.value(slot);
        ValueInfo {
            kind: value.kind,
            name: self.bytes(&value.name),
            data: self.bytes(&value.data),
        }
    }

    /// The value of `key` named `name` (the empty name is the key's default value):
    /// STATUS_OBJECT_NAME_NOT_FOUND when it has none.
    pub fn query_value(&self, key: Key, name: &[u16]) -> Result<ValueInfo<'_>, NtStatus> {
        let index = self.check(key)?;
        let slot = self
            .find_value(index, name)
            .ok_or(STATUS_OBJECT_NAME_NOT_FOUND)?;
        Ok(self.value_info(slot))
    }

    /// Value `position` of `key`, in the order its values were first set; none past the last.
    pub fn value_at(&self, key: Key, position: u32) -> Result<Option<ValueInfo<'_>>, NtStatus> {
        let index = self.check(key)?;
        let mut after = None;
        let mut slot = None;
        for _ in 0..=position {
            slot = self
                .values
                .iter()
                .filter(|(_, value)| {
                    value.key == index && after.is_none_or(|after| value.order > after)
                })
                .min_by_key(|(_, value)| value.order)
                .map(|(slot, value)| (slot, value.order));
            match slot {
                Some((_, order)) => after = Some(order),
                None => return Ok(None),
            }
        }
        Ok(slot.map(|(slot, _)| self.value_info(slot)))
    }

    /// Set `key`'s value `name` to `data`'s bytes (none: no bytes), of type `kind` (at `now`): an
    /// existing value of the name takes the new type and data, keeping its place and spelling.
    /// Data up to [`SMALL_DATA`] bytes is copied into a chunk, its pages left to the caller; larger
    /// data's pages become the value's own, taken out of `data`. STATUS_INSUFFICIENT_RESOURCES for
    /// data past [`MAX_VALUE_DATA`], and for a store the storage has no room for (large data never
    /// taking the quota's reserve, [`RESERVE_PAGES`]). A value that cannot be set is left as it
    /// was, and `data` with the caller.
    pub fn set_value(
        &mut self,
        key: Key,
        name: &[u16],
        kind: u32,
        data: &mut Option<Pages>,
        now: u64,
    ) -> Result<(), NtStatus> {
        let length = data.as_ref().map_or(0, |pages| pages.as_ref().len());
        if length <= SMALL_DATA {
            let bytes = data.as_ref().map_or(&[][..], |pages| pages.as_ref());
            return self.set_bytes(key, name, kind, bytes, now);
        }
        if length > MAX_VALUE_DATA {
            return Err(STATUS_INSUFFICIENT_RESOURCES);
        }
        let pages = pages_for(length);
        let slot = self
            .large
            .iter()
            .position(|slot| slot.pages.is_none())
            .filter(|_| self.pages + pages <= QUOTA_PAGES - RESERVE_PAGES)
            .ok_or(STATUS_INSUFFICIENT_RESOURCES)?;
        self.place_value(key, name, kind, now, |registry| {
            registry.large[slot] = Large {
                pages: Some(data.take().expect("the large data's pages")),
                held: true,
            };
            registry.pages += pages;
            Ok(Blob::large(slot as u16, length as u32))
        })
    }

    /// [`Registry::set_value`] of `data`, at most [`SMALL_DATA`] bytes, copied into a chunk
    /// (STATUS_INSUFFICIENT_RESOURCES for more): what the kernel's own writes take.
    pub fn set_bytes(
        &mut self,
        key: Key,
        name: &[u16],
        kind: u32,
        data: &[u8],
        now: u64,
    ) -> Result<(), NtStatus> {
        if data.len() > SMALL_DATA {
            return Err(STATUS_INSUFFICIENT_RESOURCES);
        }
        self.place_value(key, name, kind, now, |registry| registry.store(data))
    }

    /// [`Registry::set_value`]'s work, `data` making the value's data block once everything else
    /// the value needs is taken: nothing changes when either fails.
    pub(super) fn place_value(
        &mut self,
        key: Key,
        name: &[u16],
        kind: u32,
        now: u64,
        data: impl FnOnce(&mut Self) -> Result<Blob, NtStatus>,
    ) -> Result<(), NtStatus> {
        let index = self.check(key)?;
        // The value's record, and its name if it is new: a new record is live from here on, its
        // data still empty.
        let (slot, fresh) = match self.find_value(index, name) {
            Some(slot) => (slot, false),
            None => {
                Self::room(&self.values, &mut self.need, Need::Values)?;
                let name = self.store_units(name)?;
                // A chunk is made (`room`), so only the records' limit refuses.
                let Ok((slot, value)) = self.values.allocate(0) else {
                    self.free(name);
                    return Err(STATUS_INSUFFICIENT_RESOURCES);
                };
                *value = Value {
                    key: index,
                    order: self.next_order,
                    kind,
                    name,
                    data: Blob::EMPTY,
                };
                (slot, true)
            }
        };
        let data = match data(self) {
            Ok(data) => data,
            Err(status) => {
                if fresh {
                    let name = self.value_mut(slot).name.take();
                    self.free(name);
                    self.values.free(slot);
                }
                return Err(status);
            }
        };
        if fresh {
            self.next_order = self.next_order.wrapping_add(1);
        }
        let value = self.value_mut(slot);
        value.kind = kind;
        let old = core::mem::replace(&mut value.data, data);
        self.free(old);
        self.node_mut(index).last_write = now;
        Ok(())
    }

    /// Delete `key`'s value `name` (at `now`): STATUS_OBJECT_NAME_NOT_FOUND when it has none.
    pub fn delete_value(&mut self, key: Key, name: &[u16], now: u64) -> Result<(), NtStatus> {
        let index = self.check(key)?;
        let slot = self
            .find_value(index, name)
            .ok_or(STATUS_OBJECT_NAME_NOT_FOUND)?;
        self.drop_value(slot);
        self.node_mut(index).last_write = now;
        Ok(())
    }

    pub(super) fn drop_value(&mut self, slot: u32) {
        let value = self.value_mut(slot);
        let (name, data) = (value.name.take(), value.data.take());
        self.free(name);
        self.free(data);
        self.values.free(slot);
    }
}

#[cfg(test)]
mod tests {
    //! Values over a registry of the tests' own: set, replaced, listed, deleted, and their size
    //! limit.

    use rtl::testing::wide;

    use super::super::testkit::*;
    use super::*;

    #[test]
    fn values_set_replace_and_list_in_order() {
        let r = registry();
        let user = r.open(r.root(), &wide("USER\\jeb")).unwrap();
        let set = |r: &mut Registry, name: &str, kind: u32, bytes: &[u8]| {
            r.set_value(user, &wide(name), kind, &mut data(bytes), 5)
                .unwrap()
        };
        set(r, "one", 4, &[1, 0, 0, 0]);
        set(r, "", REG_SZ, b"d\0\0\0");
        set(r, "Two", 3, &[]);
        set(r, "ONE", 3, &[9, 9]);
        let one = r.query_value(user, &wide("one")).unwrap();
        assert_eq!(
            (one.kind, one.data, text(one.name)),
            (3, &[9u8, 9][..], "one".into())
        );
        assert_eq!(r.query_value(user, &wide("")).unwrap().data, b"d\0\0\0");
        assert_eq!(r.query_value(user, &wide("two")).unwrap().data, b"");
        let order: Vec<String> = (0..)
            .map_while(|position| r.value_at(user, position).unwrap())
            .map(|value| text(value.name))
            .collect();
        assert_eq!(order, ["one", "", "Two"]);
        let info = r.info(user).unwrap();
        assert_eq!(
            (info.values, info.max_value_name, info.max_value_data),
            (3, 6, 4)
        );
        r.delete_value(user, &wide("TWO"), 6).unwrap();
        assert_eq!(
            r.query_value(user, &wide("Two")).err(),
            Some(STATUS_OBJECT_NAME_NOT_FOUND)
        );
        assert_eq!(
            r.delete_value(user, &wide("Two"), 6),
            Err(STATUS_OBJECT_NAME_NOT_FOUND)
        );
        assert_eq!(r.info(user).unwrap().last_write, 6);
        // A failed set leaves the value as it was, and gives its data back.
        let (gone, _) = r.create(user, &wide("gone"), &[], false, 7).unwrap();
        r.delete(gone, 7).unwrap();
        let mut kept = data(&[1, 2, 3, 4]);
        assert_eq!(
            r.set_value(gone, &wide("one"), 1, &mut kept, 7),
            Err(STATUS_KEY_DELETED)
        );
        assert!(kept.is_some(), "the data stays the caller's");
        assert_eq!(r.query_value(user, &wide("one")).unwrap().data, &[9, 9]);
        assert!(r.audit());
    }

    /// A value's data is 1 MiB at most; past it, nothing changes and the pages stay the caller's.
    #[test]
    fn a_value_holds_a_megabyte_at_most() {
        let r = registry();
        let user = r.open(r.root(), &wide("USER\\jeb")).unwrap();
        let mut over = data(&vec![7; MAX_VALUE_DATA + 1]);
        assert_eq!(
            r.set_value(user, &wide("big"), 3, &mut over, 0),
            Err(STATUS_INSUFFICIENT_RESOURCES)
        );
        assert!(over.is_some(), "the pages stay the caller's");
        assert_eq!(
            r.query_value(user, &wide("big")).err(),
            Some(STATUS_OBJECT_NAME_NOT_FOUND)
        );
        let mut most = data(&vec![7; MAX_VALUE_DATA]);
        r.set_value(user, &wide("big"), 3, &mut most, 0).unwrap();
        assert!(most.is_none(), "the value's own pages");
        let value = r.query_value(user, &wide("BIG")).unwrap();
        assert!(value.data.len() == MAX_VALUE_DATA && value.data.iter().all(|&b| b == 7));
        assert_eq!(
            r.set_bytes(user, &wide("b"), 3, &[0; SMALL_DATA + 1], 0),
            Err(STATUS_INSUFFICIENT_RESOURCES),
            "the kernel's own writes are small"
        );
    }
}
