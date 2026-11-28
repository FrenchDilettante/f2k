//! The port and memory-mapped register access: READ_PORT_*/WRITE_PORT_* over the port-I/O seam
//! ([`Io`]), READ_REGISTER_*/WRITE_REGISTER_* as volatile accesses, single and buffer forms — the
//! driver-facing primitives.

use crate::hal::Io;

// --- Port access --------------------------------------------------------------------------------

/// READ_PORT_UCHAR: one byte from a port.
pub fn read_port_uchar<IoT: Io>(io: &mut IoT, port: u16) -> u8 {
    io.read(port)
}

/// READ_PORT_USHORT: one word from a port, in a single access.
pub fn read_port_ushort<IoT: Io>(io: &mut IoT, port: u16) -> u16 {
    io.read_word(port)
}

/// READ_PORT_ULONG: one dword from a port, in a single access.
pub fn read_port_ulong<IoT: Io>(io: &mut IoT, port: u16) -> u32 {
    io.read_dword(port)
}

/// WRITE_PORT_UCHAR: one byte to a port.
pub fn write_port_uchar<IoT: Io>(io: &mut IoT, port: u16, value: u8) {
    io.out(port, value)
}

/// WRITE_PORT_USHORT: one word to a port, in a single access.
pub fn write_port_ushort<IoT: Io>(io: &mut IoT, port: u16, value: u16) {
    io.out_word(port, value)
}

/// WRITE_PORT_ULONG: one dword to a port, in a single access.
pub fn write_port_ulong<IoT: Io>(io: &mut IoT, port: u16, value: u32) {
    io.out_dword(port, value)
}

/// READ_PORT_BUFFER_UCHAR: `buffer.len()` bytes from a port.
pub fn read_port_buffer_uchar<IoT: Io>(io: &mut IoT, port: u16, buffer: &mut [u8]) {
    for byte in buffer.iter_mut() {
        *byte = io.read(port);
    }
}

/// READ_PORT_BUFFER_USHORT: `buffer.len()` words from a port.
pub fn read_port_buffer_ushort<IoT: Io>(io: &mut IoT, port: u16, buffer: &mut [u16]) {
    for word in buffer.iter_mut() {
        *word = io.read_word(port);
    }
}

/// READ_PORT_BUFFER_ULONG: `buffer.len()` dwords from a port.
pub fn read_port_buffer_ulong<IoT: Io>(io: &mut IoT, port: u16, buffer: &mut [u32]) {
    for dword in buffer.iter_mut() {
        *dword = io.read_dword(port);
    }
}

/// WRITE_PORT_BUFFER_UCHAR: `buffer` bytes to a port.
pub fn write_port_buffer_uchar<IoT: Io>(io: &mut IoT, port: u16, buffer: &[u8]) {
    for &byte in buffer {
        io.out(port, byte);
    }
}

/// WRITE_PORT_BUFFER_USHORT: `buffer` words to a port.
pub fn write_port_buffer_ushort<IoT: Io>(io: &mut IoT, port: u16, buffer: &[u16]) {
    for &word in buffer {
        io.out_word(port, word);
    }
}

/// WRITE_PORT_BUFFER_ULONG: `buffer` dwords to a port.
pub fn write_port_buffer_ulong<IoT: Io>(io: &mut IoT, port: u16, buffer: &[u32]) {
    for &dword in buffer {
        io.out_dword(port, dword);
    }
}

// --- Memory-mapped register access ---------------------------------------------------------------
//
// Each takes the register's address as the driver names it, so each is `unsafe`: its contract is
// the export's (READ_REGISTER_UCHAR and the rest trust the driver's address just as Windows' HAL
// does).

/// READ_REGISTER_UCHAR: one byte from a memory-mapped register (a volatile read).
///
/// # Safety
///
/// `register` is a mapped device register (or memory) of the caller's, valid for the access.
pub unsafe fn read_register_uchar(register: *const u8) -> u8 {
    // SAFETY: the caller's contract; a volatile read is the whole access.
    unsafe { core::ptr::read_volatile(register) }
}

/// READ_REGISTER_USHORT.
///
/// # Safety
///
/// As [`read_register_uchar`]'s.
pub unsafe fn read_register_ushort(register: *const u16) -> u16 {
    // SAFETY: as above.
    unsafe { core::ptr::read_volatile(register) }
}

/// READ_REGISTER_ULONG.
///
/// # Safety
///
/// As [`read_register_uchar`]'s.
pub unsafe fn read_register_ulong(register: *const u32) -> u32 {
    // SAFETY: as above.
    unsafe { core::ptr::read_volatile(register) }
}

/// WRITE_REGISTER_UCHAR: one byte to a memory-mapped register (a volatile write).
///
/// # Safety
///
/// As [`read_register_uchar`]'s.
pub unsafe fn write_register_uchar(register: *mut u8, value: u8) {
    // SAFETY: as above.
    unsafe { core::ptr::write_volatile(register, value) }
}

/// WRITE_REGISTER_USHORT.
///
/// # Safety
///
/// As [`read_register_uchar`]'s.
pub unsafe fn write_register_ushort(register: *mut u16, value: u16) {
    // SAFETY: as above.
    unsafe { core::ptr::write_volatile(register, value) }
}

/// WRITE_REGISTER_ULONG.
///
/// # Safety
///
/// As [`read_register_uchar`]'s.
pub unsafe fn write_register_ulong(register: *mut u32, value: u32) {
    // SAFETY: as above.
    unsafe { core::ptr::write_volatile(register, value) }
}

/// READ_REGISTER_BUFFER_UCHAR: `buffer` bytes from consecutive registers.
///
/// # Safety
///
/// `register` starts `buffer.len()` consecutive mapped registers of the caller's.
pub unsafe fn read_register_buffer_uchar(register: *const u8, buffer: &mut [u8]) {
    for (index, byte) in buffer.iter_mut().enumerate() {
        // SAFETY: the caller's contract: register `index` of the range; each read is volatile.
        *byte = unsafe { core::ptr::read_volatile(register.wrapping_add(index)) };
    }
}

/// READ_REGISTER_BUFFER_USHORT.
///
/// # Safety
///
/// As [`read_register_buffer_uchar`]'s.
pub unsafe fn read_register_buffer_ushort(register: *const u16, buffer: &mut [u16]) {
    for (index, word) in buffer.iter_mut().enumerate() {
        // SAFETY: as above.
        *word = unsafe { core::ptr::read_volatile(register.wrapping_add(index)) };
    }
}

/// READ_REGISTER_BUFFER_ULONG.
///
/// # Safety
///
/// As [`read_register_buffer_uchar`]'s.
pub unsafe fn read_register_buffer_ulong(register: *const u32, buffer: &mut [u32]) {
    for (index, dword) in buffer.iter_mut().enumerate() {
        // SAFETY: as above.
        *dword = unsafe { core::ptr::read_volatile(register.wrapping_add(index)) };
    }
}

/// WRITE_REGISTER_BUFFER_UCHAR: `buffer` bytes to consecutive registers.
///
/// # Safety
///
/// As [`read_register_buffer_uchar`]'s.
pub unsafe fn write_register_buffer_uchar(register: *mut u8, buffer: &[u8]) {
    for (index, &byte) in buffer.iter().enumerate() {
        // SAFETY: as above.
        unsafe { core::ptr::write_volatile(register.wrapping_add(index), byte) };
    }
}

/// WRITE_REGISTER_BUFFER_USHORT.
///
/// # Safety
///
/// As [`read_register_buffer_uchar`]'s.
pub unsafe fn write_register_buffer_ushort(register: *mut u16, buffer: &[u16]) {
    for (index, &word) in buffer.iter().enumerate() {
        // SAFETY: as above.
        unsafe { core::ptr::write_volatile(register.wrapping_add(index), word) };
    }
}

/// WRITE_REGISTER_BUFFER_ULONG.
///
/// # Safety
///
/// As [`read_register_buffer_uchar`]'s.
pub unsafe fn write_register_buffer_ulong(register: *mut u32, buffer: &[u32]) {
    for (index, &dword) in buffer.iter().enumerate() {
        // SAFETY: as above.
        unsafe { core::ptr::write_volatile(register.wrapping_add(index), dword) };
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    /// A simulated port space: each port is a queue — a write pushes a byte, a read pops one
    /// (the device end of a data port), and the word/dword accesses span consecutive bytes.
    #[derive(Default)]
    struct FakePorts {
        ports: BTreeMap<u16, std::collections::VecDeque<u8>>,
    }

    impl FakePorts {
        fn push(&mut self, port: u16, byte: u8) {
            self.ports.entry(port).or_default().push_back(byte);
        }

        fn pop(&mut self, port: u16) -> u8 {
            self.ports
                .get_mut(&port)
                .and_then(|queue| queue.pop_front())
                .unwrap_or(0)
        }
    }

    impl Io for FakePorts {
        fn out(&mut self, port: u16, byte: u8) {
            self.push(port, byte);
        }

        fn read(&mut self, port: u16) -> u8 {
            self.pop(port)
        }

        fn read_word(&mut self, port: u16) -> u16 {
            u16::from_le_bytes([self.pop(port), self.pop(port)])
        }

        fn out_word(&mut self, port: u16, word: u16) {
            for byte in word.to_le_bytes() {
                self.push(port, byte);
            }
        }

        fn read_dword(&mut self, port: u16) -> u32 {
            u32::from_le_bytes([
                self.pop(port),
                self.pop(port),
                self.pop(port),
                self.pop(port),
            ])
        }

        fn out_dword(&mut self, port: u16, value: u32) {
            for byte in value.to_le_bytes() {
                self.push(port, byte);
            }
        }
    }

    /// The port access runs through the Io seam: byte, word and dword, single and buffer forms.
    #[test]
    fn port_access_runs_through_the_io_seam() {
        let mut io = FakePorts::default();
        write_port_uchar(&mut io, 0x60, 0xA5);
        write_port_ushort(&mut io, 0xCF8, 0x1234);
        write_port_ulong(&mut io, 0xCFC, 0xDEAD_BEEF);
        assert_eq!(read_port_uchar(&mut io, 0x60), 0xA5);
        assert_eq!(read_port_ushort(&mut io, 0xCF8), 0x1234);
        assert_eq!(read_port_ulong(&mut io, 0xCFC), 0xDEAD_BEEF);

        let bytes = [0x11u8, 0x22, 0x33];
        write_port_buffer_uchar(&mut io, 0x300, &bytes);
        let mut read_back = [0u8; 3];
        read_port_buffer_uchar(&mut io, 0x300, &mut read_back);
        assert_eq!(read_back, bytes);

        let words = [0xBEEFu16, 0xCAFE];
        write_port_buffer_ushort(&mut io, 0x304, &words);
        let mut words_back = [0u16; 2];
        read_port_buffer_ushort(&mut io, 0x304, &mut words_back);
        assert_eq!(words_back, words);

        let dwords = [0x1234_5678u32, 0x9ABC_DEF0];
        write_port_buffer_ulong(&mut io, 0x308, &dwords);
        let mut dwords_back = [0u32; 2];
        read_port_buffer_ulong(&mut io, 0x308, &mut dwords_back);
        assert_eq!(dwords_back, dwords);
    }

    /// The memory-mapped register access is volatile against the named range, single and
    /// buffer forms.
    #[test]
    fn register_access_is_volatile_over_the_range() {
        let mut registers = [0u32; 4];
        // SAFETY: every access stays inside `registers`, plain memory standing in for a device's.
        unsafe {
            write_register_ulong(registers.as_mut_ptr(), 0xAABB_CCDD);
            assert_eq!(read_register_ulong(registers.as_ptr()), 0xAABB_CCDD);
            write_register_uchar(registers.as_mut_ptr() as *mut u8, 0x5A);
            assert_eq!(read_register_uchar(registers.as_ptr() as *const u8), 0x5A);
            assert_eq!(
                read_register_ushort(registers.as_ptr() as *const u16),
                0xCC5A
            );

            let written = [0x1111_2222u32, 0x3333_4444];
            write_register_buffer_ulong(registers.as_mut_ptr(), &written);
            let mut read_back = [0u32; 2];
            read_register_buffer_ulong(registers.as_ptr(), &mut read_back);
            assert_eq!(read_back, written);

            let bytes = [0x01u8, 0x02, 0x03];
            write_register_buffer_uchar(registers.as_mut_ptr() as *mut u8, &bytes);
            let mut bytes_back = [0u8; 3];
            read_register_buffer_uchar(registers.as_ptr() as *const u8, &mut bytes_back);
            assert_eq!(bytes_back, bytes);

            let words = [0xBEEFu16, 0xFEED];
            write_register_buffer_ushort(registers.as_mut_ptr() as *mut u16, &words);
            let mut words_back = [0u16; 2];
            read_register_buffer_ushort(registers.as_ptr() as *const u16, &mut words_back);
            assert_eq!(words_back, words);
        }
    }
}
