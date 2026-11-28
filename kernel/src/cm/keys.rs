//! Keys: paths and their names, open, create, delete, the listing of subkeys and what the
//! information classes report.

use core::cmp::Ordering;

use rtl::text::{cmp_ignore_case, eq_ignore_case};

use super::records::{Key, Node};
use super::registry::{Need, Registry};
use crate::status::*;

/// The longest key name, in units: the documented limit, 255 characters.
pub const MAX_KEY_NAME: usize = 255;

/// What separates a path's key names.
pub const SEPARATOR: u16 = b'\\' as u16;

/// What a key's information classes report about it (sizes in bytes). The name and the class are
/// their UTF-16 units' bytes, little-endian, as the storage holds them and the information
/// structures carry them.
pub struct KeyInfo<'a> {
    pub last_write: u64,
    pub name: &'a [u8],
    pub class: &'a [u8],
    pub subkeys: u32,
    pub max_subkey_name: u32,
    pub max_subkey_class: u32,
    pub values: u32,
    pub max_value_name: u32,
    pub max_value_data: u32,
}

/// A relative path's key names, checked: one trailing separator is ignored; an empty name
/// elsewhere (a doubled separator, a leading one) or one past [`MAX_KEY_NAME`] is
/// STATUS_OBJECT_NAME_INVALID. The empty path has no names.
pub fn components(path: &[u16]) -> Result<Components<'_>, NtStatus> {
    let path = path.strip_suffix(&[SEPARATOR]).unwrap_or(path);
    if !path.is_empty()
        && path
            .split(|&unit| unit == SEPARATOR)
            .any(|name| name.is_empty() || name.len() > MAX_KEY_NAME)
    {
        return Err(STATUS_OBJECT_NAME_INVALID);
    }
    Ok(Components { rest: path })
}

/// A checked path's key names, first first (see [`components`]).
pub struct Components<'a> {
    rest: &'a [u16],
}

impl<'a> Iterator for Components<'a> {
    type Item = &'a [u16];

    fn next(&mut self) -> Option<&'a [u16]> {
        if self.rest.is_empty() {
            return None;
        }
        match self.rest.iter().position(|&unit| unit == SEPARATOR) {
            Some(at) => {
                let name = &self.rest[..at];
                self.rest = &self.rest[at + 1..];
                Some(name)
            }
            None => Some(core::mem::take(&mut self.rest)),
        }
    }
}

impl Registry {
    /// The live subkeys of record `parent`, in their records' order.
    pub(super) fn children(&self, parent: u16) -> impl Iterator<Item = u16> + '_ {
        self.nodes
            .iter()
            .filter(move |&(index, node)| index != 0 && node.parent == parent)
            .map(|(index, _)| index as u16)
    }

    /// The name of record `index`.
    pub(super) fn name(&self, index: u16) -> &[u16] {
        self.node(index).name.units()
    }

    /// The live subkey of record `parent` named `name`.
    pub(super) fn child(&self, parent: u16, name: &[u16]) -> Option<u16> {
        self.children(parent)
            .find(|&index| eq_ignore_case(self.name(index), name))
    }

    /// The key `path` names below `from` ("" names `from` itself): STATUS_OBJECT_NAME_NOT_FOUND
    /// when a key on the way is missing.
    pub fn open(&self, from: Key, path: &[u16]) -> Result<Key, NtStatus> {
        let mut index = self.check(from)?;
        for name in components(path)? {
            index = self
                .child(index, name)
                .ok_or(STATUS_OBJECT_NAME_NOT_FOUND)?;
        }
        Ok(self.key(index))
    }

    /// The key `path` names below `from`, made when its last name is missing (with `class`,
    /// `volatile` or not, at `now`), and whether it was: the keys on the way must exist
    /// (STATUS_OBJECT_NAME_NOT_FOUND), and a key made below a volatile one must be volatile
    /// (STATUS_CHILD_MUST_BE_VOLATILE). An existing key is opened whatever its volatility.
    pub fn create(
        &mut self,
        from: Key,
        path: &[u16],
        class: &[u16],
        volatile: bool,
        now: u64,
    ) -> Result<(Key, bool), NtStatus> {
        let mut index = self.check(from)?;
        let mut names = components(path)?.peekable();
        while let Some(name) = names.next() {
            match self.child(index, name) {
                Some(child) => index = child,
                None if names.peek().is_none() => {
                    if self.node(index).volatile && !volatile {
                        return Err(STATUS_CHILD_MUST_BE_VOLATILE);
                    }
                    return self
                        .make_key(index, name, class, volatile, now)
                        .map(|key| (key, true));
                }
                None => return Err(STATUS_OBJECT_NAME_NOT_FOUND),
            }
        }
        Ok((self.key(index), false))
    }

    /// A new key named `name` below record `parent`.
    pub(super) fn make_key(
        &mut self,
        parent: u16,
        name: &[u16],
        class: &[u16],
        volatile: bool,
        now: u64,
    ) -> Result<Key, NtStatus> {
        Self::room(&self.nodes, &mut self.need, Need::Keys)?;
        let name = self.store_units(name)?;
        let class = match self.store_units(class) {
            Ok(class) => class,
            Err(status) => {
                self.free(name);
                return Err(status);
            }
        };
        // A chunk is made (`room`), so only the records' limit refuses.
        let Ok((index, node)) = self.nodes.allocate(0) else {
            self.free(name);
            self.free(class);
            return Err(STATUS_INSUFFICIENT_RESOURCES);
        };
        *node = Node {
            generation: node.generation,
            parent,
            permanent: false,
            volatile,
            name,
            class,
            last_write: now,
        };
        self.node_mut(parent).last_write = now;
        Ok(self.key(index as u16))
    }

    /// Delete `key` with its values (at `now`): STATUS_CANNOT_DELETE for a key with subkeys or a
    /// hive's root. Its record moves on to a new generation, so its key objects find it gone.
    pub fn delete(&mut self, key: Key, now: u64) -> Result<(), NtStatus> {
        let index = self.check(key)?;
        if self.node(index).permanent || self.children(index).next().is_some() {
            return Err(STATUS_CANNOT_DELETE);
        }
        for slot in 0..self.values.high_water() {
            if self
                .values
                .get(slot)
                .is_some_and(|value| value.key == index)
            {
                self.drop_value(slot);
            }
        }
        let node = self.node_mut(index);
        let (name, class, parent) = (node.name.take(), node.class.take(), node.parent);
        *node = Node {
            generation: node.generation.wrapping_add(1),
            ..Node::FRESH
        };
        self.free(name);
        self.free(class);
        self.nodes.free(index.into());
        self.node_mut(parent).last_write = now;
        Ok(())
    }

    /// Subkey `position` of `key`, in the listing's order (its folded name's); none past the last.
    /// Siblings' names differ once folded, so the subkey at `position` is the one with exactly
    /// `position` siblings named before it.
    pub fn subkey(&self, key: Key, position: u32) -> Result<Option<Key>, NtStatus> {
        let index = self.check(key)?;
        let before = |child: u16| {
            self.children(index)
                .filter(|&other| {
                    cmp_ignore_case(self.name(other), self.name(child)) == Ordering::Less
                })
                .count()
        };
        Ok(self
            .children(index)
            .find(|&child| before(child) == position as usize)
            .map(|child| self.key(child)))
    }

    /// What the information classes report about `key`.
    pub fn info(&self, key: Key) -> Result<KeyInfo<'_>, NtStatus> {
        let index = self.check(key)?;
        let node = self.node(index);
        let mut info = KeyInfo {
            last_write: node.last_write,
            name: self.bytes(&node.name),
            class: self.bytes(&node.class),
            subkeys: 0,
            max_subkey_name: 0,
            max_subkey_class: 0,
            values: 0,
            max_value_name: 0,
            max_value_data: 0,
        };
        for child in self.children(index) {
            let child = self.node(child);
            info.subkeys += 1;
            info.max_subkey_name = info.max_subkey_name.max(child.name.len());
            info.max_subkey_class = info.max_subkey_class.max(child.class.len());
        }
        for (_, value) in self.values.iter().filter(|(_, value)| value.key == index) {
            info.values += 1;
            info.max_value_name = info.max_value_name.max(value.name.len());
            info.max_value_data = info.max_value_data.max(value.data.len());
        }
        Ok(info)
    }
}

#[cfg(test)]
mod tests {
    //! Keys over a registry of the tests' own: names, the listing's order, deletes and their stale
    //! keys.

    use rtl::testing::wide;

    use super::super::testkit::*;
    use super::super::values::REG_SZ;
    use super::*;

    #[test]
    fn names_fold_case_and_keep_their_spelling() {
        let r = registry();
        let user = r.open(r.root(), &wide("USER\\jeb")).unwrap();
        let (made, created) = r.create(user, &wide("Software"), &[], false, 1).unwrap();
        assert!(created);
        let (again, created) = r.create(user, &wide("SOFTWARE"), &[], false, 2).unwrap();
        assert_eq!((again, created), (made, false));
        assert_eq!(text(r.info(again).unwrap().name), "Software");
        assert_eq!(
            r.open(user, &wide("software\\")).unwrap(),
            made,
            "a trailing separator"
        );
        assert_eq!(r.open(user, &wide("")).unwrap(), user, "the empty path");
        assert_eq!(
            r.open(user, &wide("\\software")),
            Err(STATUS_OBJECT_NAME_INVALID)
        );
        assert_eq!(
            r.open(user, &wide("a\\\\b")),
            Err(STATUS_OBJECT_NAME_INVALID)
        );
        assert_eq!(
            r.open(user, &wide("Missing\\x")),
            Err(STATUS_OBJECT_NAME_NOT_FOUND)
        );
        assert_eq!(
            r.create(user, &wide("Missing\\x"), &[], false, 0),
            Err(STATUS_OBJECT_NAME_NOT_FOUND),
            "the keys on the way exist"
        );
        let long = vec![b'k' as u16; MAX_KEY_NAME + 1];
        assert_eq!(
            r.create(user, &long, &[], false, 0),
            Err(STATUS_OBJECT_NAME_INVALID)
        );
    }

    /// Beyond Latin-1's block too: ÿ, œ, š and ž fold to Ÿ, Œ, Š and Ž (NT's upcase rule), so a
    /// key named with one is opened by the other case.
    #[test]
    fn names_fold_the_letters_beyond_latin_1() {
        let r = registry();
        let user = r.open(r.root(), &wide("USER\\jeb")).unwrap();
        let (made, created) = r.create(user, &wide("Mašina"), &[], false, 0).unwrap();
        assert!(created);
        assert_eq!(r.open(user, &wide("MAŠINA")).unwrap(), made);
        let (again, created) = r.create(user, &wide("MAŠINA"), &[], false, 0).unwrap();
        assert_eq!((again, created), (made, false));
        assert_eq!(
            r.open(user, &wide("Masina")),
            Err(STATUS_OBJECT_NAME_NOT_FOUND),
            "s is not š"
        );
        let (made, _) = r.create(user, &wide("œÿž"), &[], false, 0).unwrap();
        assert_eq!(r.open(user, &wide("ŒŸŽ")).unwrap(), made);
    }

    #[test]
    fn subkeys_list_in_folded_order() {
        let r = registry();
        let jeb = r.open(r.root(), &wide("USER\\jeb")).unwrap();
        // A key of the test's own: the user's hive holds the seed's keys.
        let (user, _) = r.create(jeb, &wide("List"), &[], false, 0).unwrap();
        for name in ["delta", "Alpha", "charlie", "bravo", "Echo"] {
            r.create(user, &wide(name), &[], false, 0).unwrap();
        }
        let listed: Vec<String> = (0..)
            .map_while(|position| r.subkey(user, position).unwrap())
            .map(|key| text(r.info(key).unwrap().name))
            .collect();
        assert_eq!(listed, ["Alpha", "bravo", "charlie", "delta", "Echo"]);
        let info = r.info(user).unwrap();
        assert_eq!((info.subkeys, info.max_subkey_name), (5, 14));
    }

    #[test]
    fn a_deleted_key_is_gone_for_its_holders() {
        let r = registry();
        let user = r.open(r.root(), &wide("USER\\jeb")).unwrap();
        let (a, _) = r.create(user, &wide("a"), &[], false, 0).unwrap();
        let (b, _) = r.create(a, &wide("b"), &[], false, 0).unwrap();
        assert_eq!(
            r.delete(a, 0),
            Err(STATUS_CANNOT_DELETE),
            "a key with a subkey"
        );
        r.set_value(b, &wide("x"), REG_SZ, &mut data(&[0, 0]), 0)
            .unwrap();
        r.delete(b, 0).unwrap();
        assert_eq!(r.check(b), Err(STATUS_KEY_DELETED));
        assert_eq!(r.query_value(b, &wide("x")).err(), Some(STATUS_KEY_DELETED));
        assert_eq!(
            r.create(b, &wide("c"), &[], false, 0).err(),
            Some(STATUS_KEY_DELETED)
        );
        assert_eq!(r.subkey(b, 0).err(), Some(STATUS_KEY_DELETED));
        assert_eq!(r.delete(b, 0), Err(STATUS_KEY_DELETED));
        // The name made anew is another key, even in the same record.
        let (again, created) = r.create(a, &wide("b"), &[], false, 0).unwrap();
        assert!(created);
        assert_ne!(again, b);
        assert_eq!(r.check(b), Err(STATUS_KEY_DELETED));
        r.delete(again, 0).unwrap();
        r.delete(a, 0).unwrap();
    }

    /// A volatile key's subkeys must be volatile; a non-volatile key's may be either, and an
    /// existing key opens whatever the option.
    #[test]
    fn a_volatile_keys_subkeys_are_volatile() {
        let r = registry();
        let user = r.open(r.root(), &wide("USER\\jeb")).unwrap();
        let (volatile, _) = r.create(user, &wide("v"), &[], true, 0).unwrap();
        assert_eq!(
            r.create(volatile, &wide("lasting"), &[], false, 0),
            Err(STATUS_CHILD_MUST_BE_VOLATILE)
        );
        assert_eq!(
            r.open(volatile, &wide("lasting")),
            Err(STATUS_OBJECT_NAME_NOT_FOUND)
        );
        let (inner, created) = r.create(volatile, &wide("passing"), &[], true, 0).unwrap();
        assert!(created);
        assert_eq!(
            r.create(user, &wide("V"), &[], false, 0),
            Ok((volatile, false)),
            "an existing key opens"
        );
        let (lasting, _) = r.create(user, &wide("lasting"), &[], false, 0).unwrap();
        assert!(r.create(lasting, &wide("passing"), &[], true, 0).unwrap().1);
        r.delete(inner, 0).unwrap();
    }

    /// A record deleted more often than a 16-bit generation counts still finds its first key gone.
    #[test]
    fn a_stale_key_outlives_many_reuses_of_its_record() {
        let r = registry();
        let user = r.open(r.root(), &wide("USER\\jeb")).unwrap();
        let (first, _) = r.create(user, &wide("k"), &[], false, 0).unwrap();
        r.delete(first, 0).unwrap();
        for _ in 0..=u16::MAX as u32 {
            let (again, _) = r.create(user, &wide("k"), &[], false, 0).unwrap();
            r.delete(again, 0).unwrap();
        }
        let (last, _) = r.create(user, &wide("k"), &[], false, 0).unwrap();
        assert_eq!(last.index, first.index, "the same record, reused");
        assert_eq!(r.check(first), Err(STATUS_KEY_DELETED));
    }

    /// The listing's order is the folded names', whatever the records' order; a subkey's position
    /// counts its siblings named before it.
    #[test]
    fn subkeys_select_by_position() {
        let r = registry();
        let jeb = r.open(r.root(), &wide("USER\\jeb")).unwrap();
        // A key of the test's own: the user's hive holds the seed's keys.
        let (user, _) = r.create(jeb, &wide("List"), &[], false, 0).unwrap();
        for name in ["c", "A", "b"] {
            r.create(user, &wide(name), &[], false, 0).unwrap();
        }
        let b = r.open(user, &wide("B")).unwrap();
        r.delete(b, 0).unwrap();
        r.create(user, &wide("aa"), &[], false, 0).unwrap();
        let listed: Vec<String> = (0..)
            .map_while(|position| r.subkey(user, position).unwrap())
            .map(|key| text(r.info(key).unwrap().name))
            .collect();
        assert_eq!(listed, ["A", "aa", "c"]);
    }
}
