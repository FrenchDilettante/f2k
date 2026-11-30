//! The local APIC registers' fields: what each register's bits mean, decoded and encoded.

use super::Register;

/// The spurious-interrupt vector register's software enable.
const SPURIOUS_ENABLE: u32 = 1 << 8;
/// The spurious-interrupt vector register's focus-processor checking disable.
const SPURIOUS_FOCUS_DISABLED: u32 = 1 << 9;
/// The spurious-interrupt vector register's EOI-broadcast suppression.
const SPURIOUS_SUPPRESS_EOI_BROADCAST: u32 = 1 << 12;

// LVT entry fields.
const LVT_VECTOR: u32 = 0xFF;
const LVT_DELIVERY_SHIFT: u32 = 8;
const LVT_DELIVERY: u32 = 7 << LVT_DELIVERY_SHIFT;
const LVT_PENDING: u32 = 1 << 12;
const LVT_ACTIVE_LOW: u32 = 1 << 13;
const LVT_REMOTE_IRR: u32 = 1 << 14;
const LVT_LEVEL: u32 = 1 << 15;
const LVT_MASKED: u32 = 1 << 16;
const LVT_TIMER_SHIFT: u32 = 17;
const LVT_TIMER: u32 = 3 << LVT_TIMER_SHIFT;

/// The version register.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Version {
    /// 0x1X for an integrated APIC (every processor since the P6), 0x0X for a discrete 82489DX.
    pub version: u8,
    /// The highest LVT entry's index: 3 to 6 (timer, LINT0, LINT1, error, then performance
    /// counters, thermal sensor, CMCI).
    pub max_lvt: u8,
    /// Whether the spurious register's EOI-broadcast suppression bit is implemented.
    pub eoi_broadcast_suppression: bool,
}

impl Version {
    pub fn decode(value: u32) -> Self {
        Self {
            version: value as u8,
            max_lvt: (value >> 16) as u8,
            eoi_broadcast_suppression: value & (1 << 24) != 0,
        }
    }

    /// An integrated APIC: the xAPIC architecture's register set.
    pub fn integrated(&self) -> bool {
        self.version & 0xF0 == 0x10
    }
}

/// The spurious-interrupt vector register.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Spurious {
    /// The vector a spurious interrupt arrives on. Before the Pentium 4 its low four bits are
    /// hardwired to 1, so a vector of the form 0xXF is the portable one (Windows 2000's halmps
    /// uses 0x1F; F2K's band puts it at 0xFF).
    pub vector: u8,
    /// The APIC software enable: clear, every LVT entry is held masked and only INIT, SIPI and NMI
    /// are taken.
    pub enabled: bool,
    pub focus_checking_disabled: bool,
    pub suppress_eoi_broadcast: bool,
}

impl Spurious {
    pub fn decode(value: u32) -> Self {
        Self {
            vector: value as u8,
            enabled: value & SPURIOUS_ENABLE != 0,
            focus_checking_disabled: value & SPURIOUS_FOCUS_DISABLED != 0,
            suppress_eoi_broadcast: value & SPURIOUS_SUPPRESS_EOI_BROADCAST != 0,
        }
    }

    pub fn encode(&self) -> u32 {
        u32::from(self.vector)
            | if self.enabled { SPURIOUS_ENABLE } else { 0 }
            | if self.focus_checking_disabled {
                SPURIOUS_FOCUS_DISABLED
            } else {
                0
            }
            | if self.suppress_eoi_broadcast {
                SPURIOUS_SUPPRESS_EOI_BROADCAST
            } else {
                0
            }
    }
}

/// An interrupt's delivery mode, as an LVT entry, a redirection entry or the command register
/// encodes it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum DeliveryMode {
    /// The entry's vector.
    #[default]
    Fixed,
    /// To the processor of lowest priority among the destination (I/O APIC and IPIs only).
    LowestPriority,
    Smi,
    Nmi,
    Init,
    /// As an 8259 interrupt: the vector comes from an external controller's acknowledge cycle.
    ExtInt,
    /// An encoding the architecture reserves (3 or 6).
    Reserved(u8),
}

impl DeliveryMode {
    pub fn decode(bits: u32) -> Self {
        match bits & 7 {
            0 => DeliveryMode::Fixed,
            1 => DeliveryMode::LowestPriority,
            2 => DeliveryMode::Smi,
            4 => DeliveryMode::Nmi,
            5 => DeliveryMode::Init,
            7 => DeliveryMode::ExtInt,
            other => DeliveryMode::Reserved(other as u8),
        }
    }

    pub fn encode(self) -> u32 {
        match self {
            DeliveryMode::Fixed => 0,
            DeliveryMode::LowestPriority => 1,
            DeliveryMode::Smi => 2,
            DeliveryMode::Nmi => 4,
            DeliveryMode::Init => 5,
            DeliveryMode::ExtInt => 7,
            DeliveryMode::Reserved(bits) => u32::from(bits & 7),
        }
    }
}

/// An interrupt input's active level, at the pin.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Polarity {
    #[default]
    High,
    Low,
}

/// An interrupt input's trigger mode, at the pin.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Trigger {
    #[default]
    Edge,
    Level,
}

/// The LVT timer's counting mode.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum TimerMode {
    /// Count down once from the initial count.
    #[default]
    OneShot,
    /// Reload the initial count at zero: the periodic tick.
    Periodic,
    /// Fire at IA32_TSC_DEADLINE (where CPUID leaf 1's ECX bit 24 says it exists).
    TscDeadline,
    Reserved,
}

/// The local vector table's entries.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lvt {
    Timer,
    Thermal,
    Performance,
    Lint0,
    Lint1,
    Error,
}

impl Lvt {
    pub fn register(self) -> Register {
        match self {
            Lvt::Timer => Register::LvtTimer,
            Lvt::Thermal => Register::LvtThermal,
            Lvt::Performance => Register::LvtPerformance,
            Lvt::Lint0 => Register::LvtLint0,
            Lvt::Lint1 => Register::LvtLint1,
            Lvt::Error => Register::LvtError,
        }
    }

    /// The fields the entry has: (delivery mode, polarity and trigger, timer mode). Every entry has
    /// a vector, a mask and a delivery status.
    fn fields(self) -> (bool, bool, bool) {
        match self {
            Lvt::Timer => (false, false, true),
            Lvt::Thermal | Lvt::Performance => (true, false, false),
            Lvt::Lint0 | Lvt::Lint1 => (true, true, false),
            Lvt::Error => (false, false, false),
        }
    }
}

/// One LVT entry, decoded. A field the entry does not have reads as its default and is not written.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct LvtEntry {
    pub vector: u8,
    pub delivery: DeliveryMode,
    /// Delivery status (read only): sent to the processor and not yet accepted.
    pub pending: bool,
    pub polarity: Polarity,
    /// Remote IRR (read only): a level-triggered fixed interrupt accepted and not yet ended.
    pub remote_irr: bool,
    pub trigger: Trigger,
    pub masked: bool,
    pub timer: TimerMode,
}

impl LvtEntry {
    /// A masked entry: what reset leaves in each.
    pub const MASKED: Self = Self {
        vector: 0,
        delivery: DeliveryMode::Fixed,
        pending: false,
        polarity: Polarity::High,
        remote_irr: false,
        trigger: Trigger::Edge,
        masked: true,
        timer: TimerMode::OneShot,
    };

    /// `value` read from `lvt`'s register.
    pub fn decode(lvt: Lvt, value: u32) -> Self {
        let (delivery, pin, timer) = lvt.fields();
        let mut entry = Self {
            vector: value as u8,
            pending: value & LVT_PENDING != 0,
            masked: value & LVT_MASKED != 0,
            ..Self::default()
        };
        if delivery {
            entry.delivery = DeliveryMode::decode(value >> LVT_DELIVERY_SHIFT);
        }
        if pin {
            entry.polarity = if value & LVT_ACTIVE_LOW != 0 {
                Polarity::Low
            } else {
                Polarity::High
            };
            entry.remote_irr = value & LVT_REMOTE_IRR != 0;
            entry.trigger = if value & LVT_LEVEL != 0 {
                Trigger::Level
            } else {
                Trigger::Edge
            };
        }
        if timer {
            entry.timer = match (value & LVT_TIMER) >> LVT_TIMER_SHIFT {
                0 => TimerMode::OneShot,
                1 => TimerMode::Periodic,
                2 => TimerMode::TscDeadline,
                _ => TimerMode::Reserved,
            };
        }
        entry
    }

    /// The value written to `lvt`'s register: the fields it has (the read-only ones never).
    pub fn encode(&self, lvt: Lvt) -> u32 {
        let (delivery, pin, timer) = lvt.fields();
        let mut value = u32::from(self.vector) & LVT_VECTOR;
        if self.masked {
            value |= LVT_MASKED;
        }
        if delivery {
            value |= (self.delivery.encode() << LVT_DELIVERY_SHIFT) & LVT_DELIVERY;
        }
        if pin {
            if self.polarity == Polarity::Low {
                value |= LVT_ACTIVE_LOW;
            }
            if self.trigger == Trigger::Level {
                value |= LVT_LEVEL;
            }
        }
        if timer {
            let mode = match self.timer {
                TimerMode::OneShot => 0,
                TimerMode::Periodic => 1,
                TimerMode::TscDeadline => 2,
                TimerMode::Reserved => 3,
            };
            value |= mode << LVT_TIMER_SHIFT;
        }
        value
    }
}

/// The timer's divide configuration: the bus clock over 1 to 128 drives the count.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Divide {
    By1,
    By2,
    By4,
    By8,
    By16,
    By32,
    By64,
    By128,
}

impl Divide {
    /// The register's encoding: bits 0, 1 and 3 (bit 2 is reserved), 2 to 128 counting up from
    /// 0b000, 1 at 0b111.
    pub fn encode(self) -> u32 {
        let code = match self {
            Divide::By2 => 0,
            Divide::By4 => 1,
            Divide::By8 => 2,
            Divide::By16 => 3,
            Divide::By32 => 4,
            Divide::By64 => 5,
            Divide::By128 => 6,
            Divide::By1 => 7,
        };
        (code & 3) | ((code & 4) << 1)
    }

    pub fn decode(value: u32) -> Self {
        match (value & 3) | ((value >> 1) & 4) {
            0 => Divide::By2,
            1 => Divide::By4,
            2 => Divide::By8,
            3 => Divide::By16,
            4 => Divide::By32,
            5 => Divide::By64,
            6 => Divide::By128,
            _ => Divide::By1,
        }
    }

    /// The divisor.
    pub fn divisor(self) -> u32 {
        match self {
            Divide::By1 => 1,
            Divide::By2 => 2,
            Divide::By4 => 4,
            Divide::By8 => 8,
            Divide::By16 => 16,
            Divide::By32 => 32,
            Divide::By64 => 64,
            Divide::By128 => 128,
        }
    }
}

/// The error status register's bits, as latched by the write that precedes the read.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct ErrorStatus(pub u32);

impl ErrorStatus {
    pub const ILLEGAL_REGISTER: u32 = 1 << 7;
    pub const RECEIVE_ACCEPT: u32 = 1 << 3;
    pub const RECEIVE_CHECKSUM: u32 = 1 << 1;
    pub const RECEIVE_ILLEGAL_VECTOR: u32 = 1 << 6;
    pub const REDIRECTABLE_IPI: u32 = 1 << 4;
    pub const SEND_ACCEPT: u32 = 1 << 2;
    pub const SEND_CHECKSUM: u32 = 1 << 0;
    pub const SEND_ILLEGAL_VECTOR: u32 = 1 << 5;

    pub fn is_clear(&self) -> bool {
        self.0 == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each LVT entry's encoding: the fields it has, at their bits; the read-only ones never
    /// written; fields an entry lacks neither written nor read.
    #[test]
    fn lvt_entries_encode_their_own_fields() {
        let lint = LvtEntry {
            vector: 0,
            delivery: DeliveryMode::ExtInt,
            polarity: Polarity::Low,
            trigger: Trigger::Level,
            masked: false,
            pending: true,
            remote_irr: true,
            timer: TimerMode::Periodic,
        };
        assert_eq!(lint.encode(Lvt::Lint0), 0x0000_A700);
        let nmi = LvtEntry {
            delivery: DeliveryMode::Nmi,
            ..LvtEntry::default()
        };
        assert_eq!(nmi.encode(Lvt::Lint1), 0x400);
        let timer = LvtEntry {
            vector: 0xD1,
            timer: TimerMode::Periodic,
            delivery: DeliveryMode::Nmi, // the timer has no delivery mode
            polarity: Polarity::Low,
            ..LvtEntry::default()
        };
        assert_eq!(timer.encode(Lvt::Timer), 0x0002_00D1);
        assert_eq!(
            LvtEntry {
                timer: TimerMode::TscDeadline,
                masked: true,
                ..LvtEntry::default()
            }
            .encode(Lvt::Timer),
            0x0005_0000
        );
        let error = LvtEntry {
            vector: 0xE3,
            trigger: Trigger::Level,
            ..LvtEntry::default()
        };
        assert_eq!(error.encode(Lvt::Error), 0xE3);
        assert_eq!(
            LvtEntry {
                vector: 0xFE,
                delivery: DeliveryMode::Nmi,
                ..LvtEntry::default()
            }
            .encode(Lvt::Performance),
            0x4FE
        );

        // Decoding reads the read-only bits, and only the entry's own fields.
        let read = LvtEntry::decode(Lvt::Lint0, 0x0001_F700 | 0x30);
        assert_eq!(
            read,
            LvtEntry {
                vector: 0x30,
                delivery: DeliveryMode::ExtInt,
                pending: true,
                polarity: Polarity::Low,
                remote_irr: true,
                trigger: Trigger::Level,
                masked: true,
                timer: TimerMode::OneShot,
            }
        );
        let read = LvtEntry::decode(Lvt::Error, 0x0001_F700 | 0x30);
        assert_eq!(
            read,
            LvtEntry {
                vector: 0x30,
                pending: true,
                masked: true,
                ..LvtEntry::default()
            }
        );
        assert_eq!(
            LvtEntry::decode(Lvt::Timer, 0x0004_0000).timer,
            TimerMode::TscDeadline
        );
        assert_eq!(
            LvtEntry::decode(Lvt::Timer, 0x0006_0000).timer,
            TimerMode::Reserved
        );
    }

    /// The divide register's encoding skips bit 2: every divisor round-trips, 1 is 0b1011, 2 is 0.
    #[test]
    fn the_timer_divide_encoding() {
        let all = [
            (Divide::By1, 0b1011, 1),
            (Divide::By2, 0b0000, 2),
            (Divide::By4, 0b0001, 4),
            (Divide::By8, 0b0010, 8),
            (Divide::By16, 0b0011, 16),
            (Divide::By32, 0b1000, 32),
            (Divide::By64, 0b1001, 64),
            (Divide::By128, 0b1010, 128),
        ];
        for (divide, bits, divisor) in all {
            assert_eq!(divide.encode(), bits, "{divide:?}");
            assert_eq!(Divide::decode(bits), divide);
            assert_eq!(Divide::decode(bits | 0b0100), divide, "bit 2 is ignored");
            assert_eq!(divide.divisor(), divisor);
        }
    }

    /// The delivery modes' three-bit codes, the reserved ones kept as read.
    #[test]
    fn delivery_modes_round_trip() {
        for bits in 0..8 {
            assert_eq!(DeliveryMode::decode(bits).encode(), bits);
        }
        assert_eq!(DeliveryMode::decode(3), DeliveryMode::Reserved(3));
        assert_eq!(DeliveryMode::decode(0xF), DeliveryMode::ExtInt);
    }
}
