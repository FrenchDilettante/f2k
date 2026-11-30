//! The capability list: the chain of capability structures a function keeps in its
//! configuration space past the common header, found through the status register's
//! capabilities-list bit (bit 4) and the capabilities pointer (0x34; 0x14 in a CardBus header).
//!
//! Each structure starts with its ID byte and the next structure's offset. The walk masks each
//! pointer's two low bits (they are reserved), stops at a pointer of zero or one into the common
//! header (below 0x40), and stops after the 48 structures the 192 bytes past the header can hold,
//! so a malformed list that loops ends the walk rather than the machine.

use super::config::{
    ConfigIo,
    Function,
    CAPABILITIES_POINTER,
    CARDBUS_CAPABILITIES_POINTER,
    COMMAND_STATUS,
    HEADER_LAYOUT_MASK,
    HEADER_TYPE,
    STATUS_CAPABILITIES_LIST,
};

/// Power management.
pub const CAP_POWER_MANAGEMENT: u8 = 0x01;
/// Message signalled interrupts.
pub const CAP_MSI: u8 = 0x05;
/// PCI Express.
pub const CAP_PCI_EXPRESS: u8 = 0x10;
/// MSI-X.
pub const CAP_MSIX: u8 = 0x11;

/// The first offset past the common header: a pointer below it ends the list.
const FIRST_CAPABILITY: u8 = 0x40;
/// The most structures the 192 bytes from 0x40 to 0xFF hold, one per dword: the loop guard.
const MAX_CAPABILITIES: u8 = 48;

/// One capability structure: its ID and its offset in the function's configuration space.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Capability {
    pub id: u8,
    pub offset: u8,
}

/// The walk over a function's capability list ([`capabilities`]).
pub struct Capabilities<'a, C: ConfigIo> {
    cfg: &'a mut C,
    function: Function,
    next: u8,
    remaining: u8,
}

impl<C: ConfigIo> Iterator for Capabilities<'_, C> {
    type Item = Capability;

    fn next(&mut self) -> Option<Capability> {
        let offset = self.next & 0xFC;
        if offset < FIRST_CAPABILITY || self.remaining == 0 {
            return None;
        }
        self.remaining -= 1;
        let header = self.cfg.read_config(self.function.reg(offset));
        self.next = (header >> 8) as u8;
        Some(Capability {
            id: header as u8,
            offset,
        })
    }
}

/// Walk the function's capability list; a function whose status register does not announce one
/// has none.
pub fn capabilities<C: ConfigIo>(cfg: &mut C, function: Function) -> Capabilities<'_, C> {
    let status = cfg.read_config(function.reg(COMMAND_STATUS));
    let first = if status & STATUS_CAPABILITIES_LIST == 0 {
        0
    } else {
        let layout = (cfg.read_config(function.reg(HEADER_TYPE)) >> 16) as u8 & HEADER_LAYOUT_MASK;
        let pointer = match layout {
            0 | 1 => CAPABILITIES_POINTER,
            2 => CARDBUS_CAPABILITIES_POINTER,
            _ => return empty(cfg, function),
        };
        cfg.read_config(function.reg(pointer)) as u8
    };
    Capabilities {
        cfg,
        function,
        next: first,
        remaining: MAX_CAPABILITIES,
    }
}

fn empty<C: ConfigIo>(cfg: &mut C, function: Function) -> Capabilities<'_, C> {
    Capabilities {
        cfg,
        function,
        next: 0,
        remaining: 0,
    }
}

/// The offset of the function's first capability with ID `id`.
pub fn find_capability<C: ConfigIo>(cfg: &mut C, function: Function, id: u8) -> Option<u8> {
    capabilities(cfg, function)
        .find(|c| c.id == id)
        .map(|c| c.offset)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hw::pci::testkit::*;

    const F: Function = Function::new(0, 4, 0);

    fn device() -> SimConfig {
        let mut sim = SimConfig::new();
        program_device(&mut sim, 0, 4, 0, 0x8086, 0x10D3, 0x00, 0x020000, 0x00);
        sim
    }

    fn walk(sim: &mut SimConfig) -> std::vec::Vec<Capability> {
        capabilities(sim, F).collect()
    }

    /// The list is followed from the pointer at 0x34 through each structure's next byte to the
    /// zero that ends it; the pointers' reserved low bits are masked.
    #[test]
    fn the_list_is_walked_in_order() {
        let mut sim = device();
        set_capabilities(&mut sim, 0, 4, 0, 0xC8);
        set_capability(&mut sim, 0, 4, 0, 0xC8, CAP_POWER_MANAGEMENT, 0xD3, 0x0022);
        set_capability(&mut sim, 0, 4, 0, 0xD0, CAP_MSI, 0xE0, 0x0080);
        set_capability(&mut sim, 0, 4, 0, 0xE0, CAP_PCI_EXPRESS, 0xA0, 0x0002);
        set_capability(&mut sim, 0, 4, 0, 0xA0, CAP_MSIX, 0x00, 0x0004);
        let ids: std::vec::Vec<_> = walk(&mut sim).iter().map(|c| (c.id, c.offset)).collect();
        assert_eq!(
            ids,
            [
                (CAP_POWER_MANAGEMENT, 0xC8),
                (CAP_MSI, 0xD0),
                (CAP_PCI_EXPRESS, 0xE0),
                (CAP_MSIX, 0xA0)
            ]
        );
        assert_eq!(find_capability(&mut sim, F, CAP_MSIX), Some(0xA0));
        assert_eq!(find_capability(&mut sim, F, 0x09), None);
        assert!(sim.writes.is_empty(), "the walk only reads");
    }

    /// Without the status register's capabilities-list bit the pointer is not read: a function
    /// may leave junk there.
    #[test]
    fn no_list_without_the_status_bit() {
        let mut sim = device();
        sim.set(0, 4, 0, CAPABILITIES_POINTER, 0x50);
        set_capability(&mut sim, 0, 4, 0, 0x50, CAP_MSI, 0x00, 0);
        assert!(walk(&mut sim).is_empty());
        assert_eq!(find_capability(&mut sim, F, CAP_MSI), None);
    }

    /// A malformed list ends: one that loops stops after the 48 structures the space can hold,
    /// a pointer into the common header ends the walk, and so does an empty pointer.
    #[test]
    fn a_malformed_list_ends() {
        let mut sim = device();
        set_capabilities(&mut sim, 0, 4, 0, 0x40);
        set_capability(&mut sim, 0, 4, 0, 0x40, CAP_POWER_MANAGEMENT, 0x48, 0);
        set_capability(&mut sim, 0, 4, 0, 0x48, CAP_PCI_EXPRESS, 0x40, 0); // back to the first
        let found = walk(&mut sim);
        assert_eq!(found.len(), MAX_CAPABILITIES as usize);
        assert_eq!(
            find_capability(&mut sim, F, CAP_MSI),
            None,
            "a loop ends the search"
        );

        // A structure pointing at itself.
        set_capability(&mut sim, 0, 4, 0, 0x40, CAP_POWER_MANAGEMENT, 0x40, 0);
        assert_eq!(walk(&mut sim).len(), MAX_CAPABILITIES as usize);

        // A next pointer into the header (0x34) ends the list after the structure holding it.
        set_capability(&mut sim, 0, 4, 0, 0x40, CAP_MSI, 0x34, 0);
        assert_eq!(
            walk(&mut sim),
            [Capability {
                id: CAP_MSI,
                offset: 0x40
            }]
        );

        // The status bit set over a zero pointer: no list.
        set_capabilities(&mut sim, 0, 4, 0, 0x00);
        assert!(walk(&mut sim).is_empty());
        // An absent function reads all ones: header layout 0x7F has no pointer, so no list.
        let mut gone = SimConfig::new();
        assert_eq!(capabilities(&mut gone, F).count(), 0);
    }

    /// A CardBus bridge keeps its pointer at 0x14; a layout with no pointer has no list.
    #[test]
    fn the_cardbus_pointer_is_at_0x14() {
        let mut sim = SimConfig::new();
        program_device(&mut sim, 0, 4, 0, 0x104C, 0xAC56, 0x00, 0x060700, 0x02);
        set_capabilities(&mut sim, 0, 4, 0, 0x00);
        sim.set(0, 4, 0, CARDBUS_CAPABILITIES_POINTER, 0x80);
        set_capability(&mut sim, 0, 4, 0, 0x80, CAP_POWER_MANAGEMENT, 0x00, 0);
        assert_eq!(
            find_capability(&mut sim, F, CAP_POWER_MANAGEMENT),
            Some(0x80)
        );

        let mut odd = SimConfig::new();
        program_device(&mut odd, 0, 4, 0, 0x1234, 0x5678, 0x00, 0x000000, 0x03);
        set_capabilities(&mut odd, 0, 4, 0, 0x40);
        set_capability(&mut odd, 0, 4, 0, 0x40, CAP_MSI, 0x00, 0);
        assert!(walk(&mut odd).is_empty());
    }
}
