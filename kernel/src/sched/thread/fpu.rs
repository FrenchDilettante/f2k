//! A thread's saved floating-point state: the `fxsave`/`fxrstor` image the context switch keeps in
//! each thread record.

/// A thread's saved floating-point state, the `fxsave`/`fxrstor` image (the 32-bit layout): the
/// x87 control, status and abridged tag words, the last instruction and operand pointers, MXCSR,
/// the eight x87 registers and the eight XMM registers. The system DLLs are compiled for SSE2, so
/// the XMM registers and MXCSR are live in user code as much as the x87 registers are. The context
/// switch saves the outgoing thread's and restores the incoming one's on every switch, so a
/// preempted computation never resumes on another thread's registers. The instructions fault on an
/// image that is not 16-byte aligned.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(C, align(16))]
pub struct FxSaveArea {
    /// The x87 control word.
    pub fcw: u16,
    /// The x87 status word.
    pub fsw: u16,
    /// The abridged tag byte: a bit per register, set when it holds a value.
    pub ftw: u8,
    reserved0: u8,
    /// The last x87 instruction's opcode.
    pub fop: u16,
    /// The last x87 instruction's address: offset and code segment.
    pub fip: u32,
    pub fcs: u16,
    reserved1: u16,
    /// The last x87 operand's address: offset and data segment.
    pub fdp: u32,
    pub fds: u16,
    reserved2: u16,
    /// The SIMD control and status register, and the mask of its writable bits.
    pub mxcsr: u32,
    pub mxcsr_mask: u32,
    /// The x87/MMX registers, 16 bytes each (the 80-bit value and 6 reserved bytes).
    pub st: [[u8; 16]; 8],
    /// The XMM registers.
    pub xmm: [[u8; 16]; 8],
    /// The rest of the image, unused in 32-bit mode.
    reserved: [u8; 224],
}

/// The alignment `fxsave` and `fxrstor` need.
pub const FPU_STATE_ALIGN: usize = 16;

// The image is the 512 bytes `fxsave` writes, with no padding of its own.
const _: () = assert!(core::mem::size_of::<FxSaveArea>() == 512);
const _: () = assert!(core::mem::align_of::<FxSaveArea>() == FPU_STATE_ALIGN);

// SAFETY: integer fields and byte arrays only, laid out back to back with no padding (their
// offsets add up to the 512 bytes asserted above), so every byte is initialized and any bit
// pattern is an image.
unsafe impl rtl::pod::Pod for FxSaveArea {}

/// The control word a new thread starts with: every exception masked, 53-bit precision, round to
/// nearest — the value Windows NT gives a fresh thread (`fninit` alone would leave 64-bit
/// precision).
pub const INITIAL_FPU_CONTROL: u16 = 0x027F;

/// The MXCSR a new thread starts with: every SIMD exception masked, round to nearest, denormals
/// kept (the processor's reset value).
pub const INITIAL_MXCSR: u32 = 0x1F80;

impl FxSaveArea {
    /// A fresh thread's image: the initial control word and MXCSR, a clear status word, every
    /// register empty (an abridged tag of zero), everything else zero.
    pub const fn initial() -> Self {
        FxSaveArea {
            fcw: INITIAL_FPU_CONTROL,
            fsw: 0,
            ftw: 0,
            reserved0: 0,
            fop: 0,
            fip: 0,
            fcs: 0,
            reserved1: 0,
            fdp: 0,
            fds: 0,
            reserved2: 0,
            mxcsr: INITIAL_MXCSR,
            mxcsr_mask: 0,
            st: [[0; 16]; 8],
            xmm: [[0; 16]; 8],
            reserved: [0; 224],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The image's layout: the field offsets, the eight x87/MMX registers between the header and
    /// the eight XMM registers, all inside the image.
    #[test]
    fn the_fpu_image_layout() {
        use core::mem::offset_of;
        assert_eq!(
            (
                offset_of!(FxSaveArea, fcw),
                offset_of!(FxSaveArea, fsw),
                offset_of!(FxSaveArea, ftw),
                offset_of!(FxSaveArea, fop)
            ),
            (0, 2, 4, 6)
        );
        assert_eq!(
            (
                offset_of!(FxSaveArea, fip),
                offset_of!(FxSaveArea, fcs),
                offset_of!(FxSaveArea, fdp),
                offset_of!(FxSaveArea, fds)
            ),
            (8, 12, 16, 20)
        );
        assert_eq!(
            (
                offset_of!(FxSaveArea, mxcsr),
                offset_of!(FxSaveArea, mxcsr_mask)
            ),
            (24, 28)
        );
        assert_eq!(offset_of!(FxSaveArea, st), 32);
        assert_eq!(
            offset_of!(FxSaveArea, st) + 8 * 16,
            offset_of!(FxSaveArea, xmm)
        );
        assert_eq!(offset_of!(FxSaveArea, xmm) + 8 * 16, 288);
        assert_eq!(core::mem::size_of::<FxSaveArea>(), 512);
    }
}
