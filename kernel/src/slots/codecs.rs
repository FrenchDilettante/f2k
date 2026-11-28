//! The codecs: how kernel ids, NT, USER and GDI handles and client ids carry a slot.

use core::marker::PhantomData;

use super::{Codec, Match, Reuse};

/// A kernel-internal id of kind `K`: a u16 index and a u16 uniqueness count.
pub struct Id<K> {
    pub index: u16,
    pub uniq: u16,
    _kind: PhantomData<fn() -> K>,
}

impl<K> Id<K> {
    pub const fn new(index: u16, uniq: u16) -> Self {
        Id {
            index,
            uniq,
            _kind: PhantomData,
        }
    }
}

impl<K> Clone for Id<K> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K> Copy for Id<K> {}

impl<K> PartialEq for Id<K> {
    fn eq(&self, other: &Self) -> bool {
        (self.index, self.uniq) == (other.index, other.uniq)
    }
}

impl<K> Eq for Id<K> {}

impl<K> core::fmt::Debug for Id<K> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Id({}#{})", self.index, self.uniq)
    }
}

/// Kernel-internal ids ([`Id`]): ob's objects, win32k's records, cm, io. Never reach a program.
pub struct KernelId<K>(PhantomData<fn() -> K>);

impl<K> Codec for KernelId<K> {
    type Id = Id<K>;

    const LANES: usize = 1;
    /// The u16 index: 65,535 per kind, far more than memory backs.
    const MAX_INDEX: u32 = 0xFFFE;
    const MAX_UNIQ: u16 = 0xFFFE;
    const RESERVED_LOW: u32 = 0;
    const REUSE: Reuse = Reuse::Fifo;

    fn encode(index: u32, uniq: u16) -> Id<K> {
        Id::new(index as u16, uniq)
    }

    fn decode(id: Id<K>) -> Option<(u32, Match)> {
        Some((id.index as u32, Match::Exact(id.uniq)))
    }
}

/// Kernel-internal ids ([`Id`]) reused lowest index first ([`Reuse::Lowest`]): the window
/// manager's windows, classes, cursors and update regions, whose walks (an exposed area's repaint,
/// the WM_PAINT search) follow their fixed arrays' order.
pub struct LowestFirst<K>(PhantomData<fn() -> K>);

impl<K> Codec for LowestFirst<K> {
    type Id = Id<K>;

    const LANES: usize = 1;
    /// The u16 index: 65,535 per kind, far more than memory backs.
    const MAX_INDEX: u32 = 0xFFFE;
    const MAX_UNIQ: u16 = 0xFFFE;
    const RESERVED_LOW: u32 = 0;
    const REUSE: Reuse = Reuse::Lowest;

    fn encode(index: u32, uniq: u16) -> Id<K> {
        Id::new(index as u16, uniq)
    }

    fn decode(id: Id<K>) -> Option<(u32, Match)> {
        Some((id.index as u32, Match::Exact(id.uniq)))
    }
}

/// A process's NT handles: the index shifted left two, the low two bits (the tag bits) ignored;
/// the value carries no uniqueness, so a closed handle names whatever takes its slot next, as on
/// Windows 2000.
pub struct NtHandle;

impl Codec for NtHandle {
    type Id = u32;

    const LANES: usize = 1;
    /// Windows' ~2^24 handles per process; memory runs out long before.
    const MAX_INDEX: u32 = (1 << 24) - 1;
    const MAX_UNIQ: u16 = 0xFFFE;
    const RESERVED_LOW: u32 = 1;
    const REUSE: Reuse = Reuse::Lifo;

    fn encode(index: u32, _: u16) -> u32 {
        index << 2
    }

    fn decode(handle: u32) -> Option<(u32, Match)> {
        Some((handle >> 2, Match::Any))
    }
}

/// USER handles: the index in the low word, the uniqueness in the high word, where 0 and 0xFFFF
/// name whatever the slot holds (the menus capture). Lane 0 (even) for windows, lane 1 (odd) for
/// the other kinds.
pub struct UserHandle;

impl Codec for UserHandle {
    type Id = u32;

    const LANES: usize = 2;
    /// The 16-bit low word: Windows' ~64K USER handles system-wide.
    const MAX_INDEX: u32 = 0xFFFF;
    const MAX_UNIQ: u16 = 0xFFFE;
    const RESERVED_LOW: u32 = 1;
    const REUSE: Reuse = Reuse::Lifo;

    fn encode(index: u32, uniq: u16) -> u32 {
        index | (uniq as u32) << 16
    }

    fn decode(handle: u32) -> Option<(u32, Match)> {
        let uniq = match (handle >> 16) as u16 {
            0 | 0xFFFF => Match::Any,
            uniq => Match::Exact(uniq),
        };
        Some((handle & 0xFFFF, uniq))
    }
}

/// GDI handles: the index in the low word, the kind in bits 16–22 (the owner's, ignored here),
/// the stock bit 23 clear, an 8-bit uniqueness in bits 24–31.
pub struct GdiHandle;

/// A GDI handle's stock bit: a stock object, never a table slot.
pub const GDI_STOCK: u32 = 1 << 23;

impl Codec for GdiHandle {
    type Id = u32;

    const LANES: usize = 1;
    /// Windows 2000's GDI table: 16,384 entries system-wide.
    const MAX_INDEX: u32 = 0x3FFF;
    const MAX_UNIQ: u16 = 0xFF;
    const RESERVED_LOW: u32 = 1;
    const REUSE: Reuse = Reuse::Lifo;

    fn encode(index: u32, uniq: u16) -> u32 {
        index | (uniq as u32) << 24
    }

    fn decode(handle: u32) -> Option<(u32, Match)> {
        (handle & GDI_STOCK == 0).then_some((handle & 0xFFFF, Match::Exact((handle >> 24) as u16)))
    }
}

/// Client ids (PIDs and TIDs): the index shifted left two, the low two bits ignored as a handle's;
/// 0 (the idle process), 4 and 8 (the System process) never handed out; the id freed last comes
/// back first, as Windows 2000's PspCidTable (a handle table) does.
pub struct ClientId;

impl Codec for ClientId {
    type Id = u32;

    const LANES: usize = 1;
    /// PspCidTable is a handle table: ~2^24 ids; memory runs out long before.
    const MAX_INDEX: u32 = (1 << 24) - 1;
    const MAX_UNIQ: u16 = 0xFFFE;
    const RESERVED_LOW: u32 = 3;
    const REUSE: Reuse = Reuse::Lifo;

    fn encode(index: u32, _: u16) -> u32 {
        index << 2
    }

    fn decode(id: u32) -> Option<(u32, Match)> {
        Some((id >> 2, Match::Any))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::slots::testkit::*;
    use crate::slots::*;

    /// Every value decodes without a panic, whatever it names.
    #[test]
    fn forged_values_never_panic() {
        let pages = HostPages::new();
        let mut kernel = boxed(Kernel::<16, 4>::new());
        let mut nt = boxed(Slots::<Rec, NtHandle, 16, Inline<4>>::new());
        let mut user = boxed(Slots::<Rec, UserHandle, 16, Inline<4>>::new());
        let mut gdi = boxed(Slots::<Rec, GdiHandle, 16, Inline<4>>::new());
        let mut cid = boxed(Slots::<Rec, ClientId, 16, Inline<4>>::new());
        for _ in 0..20 {
            kernel.allocate_or_grow(0, &pages).unwrap();
            nt.allocate_or_grow(0, &pages).unwrap();
            user.allocate_or_grow(0, &pages).unwrap();
            gdi.allocate_or_grow(0, &pages).unwrap();
            cid.allocate_or_grow(0, &pages).unwrap();
        }
        let mut probe = |value: u32| {
            let _ = kernel.get(Id::new(value as u16, (value >> 16) as u16));
            let _ = kernel.get_mut(Id::new((value >> 16) as u16, value as u16));
            let _ = nt.get(value);
            let _ = user.get(value);
            let _ = gdi.get(value);
            let _ = cid.get(value);
            let _ = user.free(value ^ 0x8000_0000);
        };
        let edges = [
            0,
            4,
            0xFFFF,
            0xFFFF_0000,
            0xFFFF_FFFC,
            0xFFFF_FFFF,
            21 << 2,
            33 << 2,
            64 << 2,
        ];
        edges.into_iter().for_each(&mut probe);
        let mut x: u32 = 0x1234_5678;
        for _ in 0..if cfg!(miri) { 1 << 10 } else { 1 << 20 } {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            probe(x);
        }
        assert!(nt.get(20 << 2).is_some());
        assert!(nt.get(21 << 2).is_none(), "an index never handed out");
        assert!(nt.get(64 << 2).is_none(), "an index in an unmade chunk");
    }

    /// Each codec's shape.
    #[test]
    fn codecs() {
        assert_eq!(UserHandle::encode(3, 1), 0x0001_0003);
        assert_eq!(UserHandle::decode(0xFFFF_0003), Some((3, Match::Any)));
        assert_eq!(UserHandle::decode(0x0000_0003), Some((3, Match::Any)));
        assert_eq!(UserHandle::decode(0x0002_0003), Some((3, Match::Exact(2))));
        let kind = 0x0005_0000;
        assert_eq!(GdiHandle::encode(7, 0x12) | kind, 0x1205_0007);
        assert_eq!(
            GdiHandle::decode(0x1205_0007),
            Some((7, Match::Exact(0x12)))
        );
        assert_eq!(
            GdiHandle::decode(0x1205_0007 | GDI_STOCK),
            None,
            "a stock object's"
        );
        assert_eq!(
            NtHandle::decode(0x13),
            Some((4, Match::Any)),
            "tag bits ignored"
        );
        let pages = HostPages::new();
        let mut cid = boxed(Slots::<Rec, ClientId, 8, Inline<4>>::new());
        let a = cid.allocate_or_grow(0, &pages).unwrap().0;
        let b = cid.allocate(0).unwrap().0;
        assert_eq!((a, b), (12, 16), "0, 4 and 8 reserved");
        cid.free(a);
        cid.free(b);
        assert_eq!(cid.allocate(0).unwrap().0, 16, "Lifo");
        assert!(cid.get(12).is_none() && cid.get(16).is_some());
    }
}
