//! The tests' simulated PCI configuration space, shared by the pieces' tests.

use super::config::{
    ConfigAddress,
    ConfigIo,
    BAR,
    BAR_END,
    CAPABILITIES_POINTER,
    COMMAND_STATUS,
    HEADER_LAYOUT_MASK,
    HEADER_TYPE,
    INTERRUPT_LINE,
    REVISION_CLASS,
    STATUS_CAPABILITIES_LIST,
    VENDOR_DEVICE,
};

/// A simulated PCI configuration space: the programmed functions, each a 256-byte register
/// file. A BAR slot reads its stored value masked with the slot's size mask, so an all-ones
/// write reads back the mask and any other write the written base. An absent function
/// reads all ones.
pub struct SimConfig {
    funcs: Vec<SimFunc>,
    pub writes: Vec<(ConfigAddress, u32)>,
}

struct SimFunc {
    bus: u8,
    dev: u8,
    func: u8,
    regs: [u32; 64],
    bar_masks: [u32; 6],
}

impl SimConfig {
    pub fn new() -> Self {
        SimConfig {
            funcs: Vec::new(),
            writes: Vec::new(),
        }
    }

    pub fn add(&mut self, bus: u8, dev: u8, func: u8) {
        self.funcs.push(SimFunc {
            bus,
            dev,
            func,
            regs: [0; 64],
            bar_masks: [0; 6],
        });
    }

    fn func_mut(&mut self, bus: u8, dev: u8, func: u8) -> &mut SimFunc {
        self.funcs
            .iter_mut()
            .find(|f| f.bus == bus && f.dev == dev && f.func == func)
            .expect("the test programs this function first")
    }

    /// Store a raw register value (what a plain write leaves in the register).
    pub fn set(&mut self, bus: u8, dev: u8, func: u8, offset: u8, value: u32) {
        self.func_mut(bus, dev, func).regs[(offset / 4) as usize] = value;
    }

    /// A BAR slot's size mask: its hardwired type bits plus the address bits it
    /// implements, i.e. what an all-ones write reads back.
    pub fn set_bar_mask(&mut self, bus: u8, dev: u8, func: u8, slot: usize, mask: u32) {
        self.func_mut(bus, dev, func).bar_masks[slot] = mask;
    }

    /// A register's stored value, bypassing the BAR mask.
    pub fn raw(&self, bus: u8, dev: u8, func: u8, offset: u8) -> u32 {
        self.funcs
            .iter()
            .find(|f| f.bus == bus && f.dev == dev && f.func == func)
            .map(|f| f.regs[(offset / 4) as usize])
            .unwrap_or(0xFFFF_FFFF)
    }
}

impl ConfigIo for SimConfig {
    fn read_config(&mut self, addr: ConfigAddress) -> u32 {
        let Some(f) = self
            .funcs
            .iter_mut()
            .find(|f| f.bus == addr.bus && f.dev == addr.dev && f.func == addr.func)
        else {
            return 0xFFFF_FFFF; // an empty slot
        };
        let index = (addr.offset / 4) as usize;
        let value = f.regs[index];
        // Only the header layout's BAR slots mask: a bridge header has two BARs, and
        // past them (0x18 up) sit its plain bus-number registers.
        let header_type = (f.regs[HEADER_TYPE as usize / 4] >> 16) as u8;
        let bar_slots = match header_type & HEADER_LAYOUT_MASK {
            0 => 6,
            1 => 2,
            _ => 0,
        };
        if (BAR..BAR_END).contains(&addr.offset) && index - 4 < bar_slots {
            value & f.bar_masks[index - 4]
        } else {
            value
        }
    }

    fn write_config(&mut self, addr: ConfigAddress, value: u32) {
        self.writes.push((addr, value));
        if let Some(f) = self
            .funcs
            .iter_mut()
            .find(|f| f.bus == addr.bus && f.dev == addr.dev && f.func == addr.func)
        {
            let index = (addr.offset / 4) as usize;
            f.regs[index] = if addr.offset & 0xFC == COMMAND_STATUS {
                let status = (f.regs[index] >> 16) & !(value >> 16);
                status << 16 | value & 0xFFFF
            } else {
                value
            };
        }
    }
}

/// Program a function's common header fields.
pub fn program_device(
    sim: &mut SimConfig,
    bus: u8,
    dev: u8,
    func: u8,
    vendor: u16,
    device: u16,
    revision: u8,
    class_code: u32,
    header_type: u8,
) {
    sim.add(bus, dev, func);
    sim.set(
        bus,
        dev,
        func,
        VENDOR_DEVICE,
        (device as u32) << 16 | vendor as u32,
    );
    sim.set(
        bus,
        dev,
        func,
        REVISION_CLASS,
        class_code << 8 | revision as u32,
    );
    sim.set(bus, dev, func, HEADER_TYPE, (header_type as u32) << 16);
}

/// Program a BAR slot: `base` is the stored value, `mask` the all-ones read-back.
pub fn set_bar(sim: &mut SimConfig, bus: u8, dev: u8, func: u8, slot: usize, base: u32, mask: u32) {
    sim.set(bus, dev, func, BAR + 4 * slot as u8, base);
    sim.set_bar_mask(bus, dev, func, slot, mask);
}

pub fn set_interrupts(sim: &mut SimConfig, bus: u8, dev: u8, func: u8, line: u8, pin: u8) {
    sim.set(
        bus,
        dev,
        func,
        INTERRUPT_LINE,
        (pin as u32) << 8 | line as u32,
    );
}

/// Give a function a capability list starting at `first`: the status register's list bit and
/// the pointer at 0x34.
pub fn set_capabilities(sim: &mut SimConfig, bus: u8, dev: u8, func: u8, first: u8) {
    let status = sim.raw(bus, dev, func, COMMAND_STATUS);
    sim.set(
        bus,
        dev,
        func,
        COMMAND_STATUS,
        status | STATUS_CAPABILITIES_LIST,
    );
    sim.set(bus, dev, func, CAPABILITIES_POINTER, first as u32);
}

/// Store one capability's header dword: its ID, the next pointer and the 16 bits after them.
pub fn set_capability(
    sim: &mut SimConfig,
    bus: u8,
    dev: u8,
    func: u8,
    at: u8,
    id: u8,
    next: u8,
    control: u16,
) {
    sim.set(
        bus,
        dev,
        func,
        at,
        (control as u32) << 16 | (next as u32) << 8 | id as u32,
    );
}
