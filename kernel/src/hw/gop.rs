//! The GOP framebuffer: the screen a UEFI boot hands over, in the one mode the firmware's Graphics
//! Output Protocol set before the boot loader left boot services.
//!
//! After ExitBootServices nothing can change that mode: the GOP is a boot service, and there is no
//! BIOS for `int 10h`. So on a UEFI boot the display driver ([`super::vbe`]) has one mode, this
//! one, as bootvid and the VGA miniport have only what the firmware left on a machine without a
//! video BIOS. Its geometry and pixel format come from the boot record's framebuffer (the Multiboot
//! 2 framebuffer tag, [`crate::boot::handoff::Framebuffer`]), never assumed, and the framebuffer is
//! mapped into [`crate::mem::layout::FRAMEBUFFER`] as the VBE mode's linear framebuffer is.
//!
//! What the driver takes: a direct-colour framebuffer of 32 bits per pixel, 8 bits per channel,
//! red, green and blue at bits 0, 8, 16 (RGBx, the GOP's PixelRedGreenBlueReserved8BitPerColor) or
//! 16, 8, 0 (BGRx, PixelBlueGreenRedReserved8BitPerColor, OVMF's and most PCs'), the reserved byte
//! on top; whole below 4 GiB, which is what 32-bit paging maps until PAE; and no larger than the
//! framebuffer region. Anything else is refused ([`Refusal`], whose message says why), and the
//! display then has no graphics mode.

use core::fmt;

use super::vbe::Geometry;
use crate::boot::handoff::{Framebuffer, PixelLayout};
use crate::mem::phys::PhysAddr;

/// Why the boot loader's framebuffer cannot be the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The boot loader handed over no framebuffer.
    Missing,
    /// It is a palette's or the VGA text page, not direct colour.
    NotDirectColour,
    /// Direct colour of other than 32 bits per pixel.
    Depth(u8),
    /// 32 bits per pixel, but neither RGBx nor BGRx: each channel's (position, size).
    Layout {
        red: (u8, u8),
        green: (u8, u8),
        blue: (u8, u8),
    },
    /// Some of it lies at or above 4 GiB: its address and its length.
    AboveFourGiB { address: u64, bytes: u64 },
    /// A width, a height or a pitch that is no screen's.
    Geometry { width: u32, height: u32, pitch: u32 },
    /// Larger than the framebuffer region maps: its bytes, and the region's.
    TooLarge { bytes: u64, room: u64 },
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Refusal::Missing => write!(f, "the boot loader handed over no framebuffer"),
            Refusal::NotDirectColour => {
                write!(f, "the framebuffer is indexed or text, not direct colour")
            }
            Refusal::Depth(bits) => write!(
                f,
                "the framebuffer is {bits} bits per pixel; the driver takes 32"
            ),
            Refusal::Layout { red, green, blue } => write!(
                f,
                "the framebuffer's channels (red {}:{}, green {}:{}, blue {}:{}) are neither RGBx \
                 nor BGRx",
                red.0, red.1, green.0, green.1, blue.0, blue.1
            ),
            Refusal::AboveFourGiB { address, bytes } => write!(
                f,
                "the framebuffer at {address:#x} ({bytes} bytes) reaches above 4 GiB, which F2K \
                 does not map until PAE"
            ),
            Refusal::Geometry {
                width,
                height,
                pitch,
            } => write!(
                f,
                "the framebuffer's geometry ({width}x{height}, pitch {pitch}) is no screen's"
            ),
            Refusal::TooLarge { bytes, room } => write!(
                f,
                "the framebuffer ({bytes} bytes) is larger than its region ({room} bytes)"
            ),
        }
    }
}

/// The channel order of a 32-bpp framebuffer the driver takes, by the red channel's place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// Red in the low byte: PixelRedGreenBlueReserved8BitPerColor.
    Rgbx,
    /// Blue in the low byte: PixelBlueGreenRedReserved8BitPerColor.
    Bgrx,
}

impl Order {
    /// Its name, as the mode line prints it.
    pub fn name(self) -> &'static str {
        match self {
            Order::Rgbx => "RGBx",
            Order::Bgrx => "BGRx",
        }
    }
}

/// The screen the boot loader's `framebuffer` is, as the display driver's geometry, and its channel
/// order; refused ([`Refusal`]) when it is none, not one the driver takes, or larger than `room`
/// bytes (the framebuffer region's size).
pub fn screen(framebuffer: Option<&Framebuffer>, room: u64) -> Result<(Geometry, Order), Refusal> {
    let fb = framebuffer.ok_or(Refusal::Missing)?;
    let PixelLayout::Rgb { red, green, blue } = fb.layout else {
        return Err(Refusal::NotDirectColour);
    };
    if fb.bits_per_pixel != 32 {
        return Err(Refusal::Depth(fb.bits_per_pixel));
    }
    let order = match (red, green, blue) {
        ((0, 8), (8, 8), (16, 8)) => Order::Rgbx,
        ((16, 8), (8, 8), (0, 8)) => Order::Bgrx,
        _ => return Err(Refusal::Layout { red, green, blue }),
    };
    let geometry = Refusal::Geometry {
        width: fb.width,
        height: fb.height,
        pitch: fb.pitch,
    };
    // Every size the mode list and DEVMODE carry fits 16 bits; a scan line holds its pixels.
    let fits = |value: u32| (1..=u32::from(u16::MAX)).contains(&value);
    if !fits(fb.width) || !fits(fb.height) || u64::from(fb.pitch) < u64::from(fb.width) * 4 {
        return Err(geometry);
    }
    let bytes = u64::from(fb.pitch) * u64::from(fb.height);
    let end = fb.address.checked_add(bytes);
    let Some(address) = end
        .filter(|&end| end <= 1 << 32)
        .and_then(|_| u32::try_from(fb.address).ok())
    else {
        return Err(Refusal::AboveFourGiB {
            address: fb.address,
            bytes,
        });
    };
    // The region maps from the framebuffer's page: its offset in that page counts too.
    let mapped = bytes + u64::from(address & 0xFFF);
    if mapped > room {
        return Err(Refusal::TooLarge { bytes, room });
    }
    let fields = match order {
        Order::Rgbx => (0, 8, 16),
        Order::Bgrx => (16, 8, 0),
    };
    Ok((
        Geometry::new(
            fb.width as usize,
            fb.height as usize,
            fb.pitch as usize,
            PhysAddr::new(address),
            fields,
        ),
        order,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The framebuffer region's size: 32 MiB.
    const ROOM: u64 = 32 << 20;

    /// OVMF's under QEMU: 1280x800, BGRx, at 0x80000000, pitch 5120 (the U2 hand-off's).
    fn ovmf() -> Framebuffer {
        Framebuffer {
            address: 0x8000_0000,
            pitch: 5120,
            width: 1280,
            height: 800,
            bits_per_pixel: 32,
            layout: PixelLayout::Rgb {
                red: (16, 8),
                green: (8, 8),
                blue: (0, 8),
            },
        }
    }

    /// OVMF's framebuffer is the screen: its geometry, its address, its BGRx masks.
    #[test]
    fn ovmfs_framebuffer_is_the_screen() {
        let (geometry, order) = screen(Some(&ovmf()), ROOM).unwrap();
        assert_eq!(order, Order::Bgrx);
        assert_eq!(
            (geometry.width, geometry.height, geometry.pitch),
            (1280, 800, 5120)
        );
        assert_eq!(geometry.lfb_phys, PhysAddr::new(0x8000_0000));
        assert_eq!(geometry.bytes(), 5120 * 800);
        assert_eq!(geometry.pixel(0x003A_6EA5), 0x003A_6EA5, "BGRx: red on top");
    }

    /// RGBx is taken too, red in the low byte.
    #[test]
    fn rgbx_is_taken() {
        let mut fb = ovmf();
        fb.layout = PixelLayout::Rgb {
            red: (0, 8),
            green: (8, 8),
            blue: (16, 8),
        };
        let (geometry, order) = screen(Some(&fb), ROOM).unwrap();
        assert_eq!(order, Order::Rgbx);
        assert_eq!(geometry.pixel(0x0011_2233), 0x0033_2211);
        assert_eq!(geometry.rgb(0x0033_2211), 0x0011_2233);
    }

    /// No framebuffer, a palette, text, another depth or another channel layout is refused, and
    /// each refusal says why.
    #[test]
    fn other_formats_are_refused() {
        assert_eq!(screen(None, ROOM), Err(Refusal::Missing));
        for layout in [PixelLayout::Indexed, PixelLayout::Text] {
            let mut fb = ovmf();
            fb.layout = layout;
            assert_eq!(screen(Some(&fb), ROOM), Err(Refusal::NotDirectColour));
        }
        let mut fb = ovmf();
        fb.bits_per_pixel = 24;
        assert_eq!(screen(Some(&fb), ROOM), Err(Refusal::Depth(24)));
        let mut fb = ovmf();
        let layout = (11, 5);
        fb.layout = PixelLayout::Rgb {
            red: layout,
            green: (5, 6),
            blue: (0, 5),
        };
        let refusal = screen(Some(&fb), ROOM).unwrap_err();
        assert_eq!(
            std::format!("{refusal}"),
            "the framebuffer's channels (red 11:5, green 5:6, blue 0:5) are neither RGBx nor BGRx"
        );
    }

    /// A framebuffer reaching 4 GiB is refused, saying so; one ending exactly there is taken.
    #[test]
    fn above_four_gib_is_refused_until_pae() {
        let mut fb = ovmf();
        fb.address = 0x40_0000_0000;
        let refusal = screen(Some(&fb), ROOM).unwrap_err();
        assert_eq!(
            refusal,
            Refusal::AboveFourGiB {
                address: 0x40_0000_0000,
                bytes: 5120 * 800
            }
        );
        assert!(std::format!("{refusal}").contains("above 4 GiB, which F2K does not map until PAE"));
        fb.address = (1 << 32) - 4096;
        assert!(matches!(
            screen(Some(&fb), ROOM),
            Err(Refusal::AboveFourGiB { .. })
        ));
        fb.address = (1 << 32) - 5120 * 800;
        assert!(screen(Some(&fb), ROOM).is_ok());
        fb.address = u64::MAX;
        assert!(matches!(
            screen(Some(&fb), ROOM),
            Err(Refusal::AboveFourGiB { .. })
        ));
    }

    /// A zero or oversized dimension, or a pitch shorter than a line of pixels, is no screen; a
    /// framebuffer the region cannot hold is refused.
    #[test]
    fn bad_geometry_and_size_are_refused() {
        for (width, height, pitch) in [(0, 800, 5120), (1280, 0, 5120), (1280, 800, 5116)] {
            let mut fb = ovmf();
            (fb.width, fb.height, fb.pitch) = (width, height, pitch);
            assert!(matches!(
                screen(Some(&fb), ROOM),
                Err(Refusal::Geometry { .. })
            ));
        }
        let mut fb = ovmf();
        (fb.width, fb.pitch) = (70_000, 280_000);
        assert!(matches!(
            screen(Some(&fb), ROOM),
            Err(Refusal::Geometry { .. })
        ));
        assert_eq!(
            screen(Some(&ovmf()), 1 << 20),
            Err(Refusal::TooLarge {
                bytes: 5120 * 800,
                room: 1 << 20
            })
        );
    }
}
