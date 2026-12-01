//! The stock icons' images (IDI_*), F2K's own art: Windows 2000 loads its stock icons from
//! user32's resources, which F2K's user32 has none of. Each is drawn 16 by 16 in the VGA's colors
//! and stretched to the size asked (32 by 32 doubles it): the window of IDI_APPLICATION, the red
//! stop of IDI_HAND, the balloons of IDI_QUESTION and IDI_ASTERISK, the yellow triangle of
//! IDI_EXCLAMATION, the four panes of IDI_WINLOGO's waving flag.
//!
//! The menus capture's `capicon` reads the default caption icon (IDI_WINLOGO, small) of a window
//! whose class has none: of the pure colors, 5 lime pixels (rows 4 to 6, columns 12 and 13) and 10
//! blue ones (rows 8 to 11, columns 0 to 10); the flag's other pixels are darker. The art holds
//! exactly those.
//!
//! The drawhelp capture reads the application icon's colors: its small icon drawn on an active
//! caption (DrawCaption's DC_ICON) shows the default INACTIVECAPTION gray (0x808080) and
//! GRADIENTINACTIVECAPTION silver (0xC0C0C0), and no 3DFACE; its 32 by 32 one disabled
//! (DrawState's DSS_DISABLED) embosses.

use rtl::dib::sample;
use rtl::icon::image::write_image;

/// The art of each stock icon, by IDI_ id: rows of `.` transparent, `#` black, `w` white, `g` gray,
/// `s` silver, `n` navy, `b` blue, `r` red, `m` maroon, `y` yellow, `o` olive, `l` lime, `G` green,
/// `c` cyan.
const ART: [(u16, [&str; 16]); 6] = [
    (
        32512, // IDI_APPLICATION
        [
            "................",
            "................",
            "##############..",
            "#nnnnnnnnnnnn#g.",
            "#nnnnnnnnnwsw#g.",
            "##############g.",
            "#swwwwwwwwwwws#g",
            "#swwwwwwwwwwws#g",
            "#swwwwwwwwwwws#g",
            "#swwwwwwwwwwws#g",
            "#swwwwwwwwwwws#g",
            "#swwwwwwwwwwws#g",
            "#sssssssssssss#g",
            "###############g",
            ".gggggggggggggg.",
            "................",
        ],
    ),
    (
        32513, // IDI_HAND
        [
            ".....######.....",
            "...##rrrrrr##...",
            "..#rrrrrrrrrr#..",
            ".#rrrrrrrrrrrrg.",
            ".#rrrwwrrwwrrr#g",
            "#rrrrwwwwwwrrrr#",
            "#rrrrrwwwwrrrrr#",
            "#rrrrrwwwwrrrrr#",
            "#rrrrwwwwwwrrrr#",
            "#rrrwwwrrwwwrrr#",
            ".#rrrwrrrrwrrr#g",
            ".#rrrrrrrrrrrr#g",
            "..#rrrrrrrrrr#g.",
            "...##rrrrrr##g..",
            ".....######gg...",
            "................",
        ],
    ),
    (
        32514, // IDI_QUESTION
        [
            "....########....",
            "..##wwwwwwww##..",
            ".#wwwwbbbbwwww#.",
            "#wwwwbbwwbbwwww#",
            "#wwwwwwwwbbwwww#",
            "#wwwwwwwbbwwwww#",
            "#wwwwwwbbwwwwww#",
            "#wwwwwwbbwwwwww#",
            ".#wwwwwwwwwwww#g",
            "..##wwwbbwww##g.",
            "....##wbbw##g...",
            "......#ww#g.....",
            ".......#w#g.....",
            "........##g.....",
            ".........gg.....",
            "................",
        ],
    ),
    (
        32515, // IDI_EXCLAMATION
        [
            ".......##.......",
            "......#yy#......",
            "......#yy#......",
            ".....#yyyy#.....",
            ".....#y##y#.....",
            "....#yy##yy#....",
            "....#yy##yy#....",
            "...#yyy##yyy#...",
            "...#yyy##yyy#...",
            "..#yyyy##yyyy#..",
            "..#yyyyyyyyyy#g.",
            ".#yyyyy##yyyyy#g",
            ".#yyyyy##yyyyy#g",
            "#yyyyyyyyyyyyyy#",
            "################",
            ".gggggggggggggg.",
        ],
    ),
    (
        32516, // IDI_ASTERISK
        [
            "....########....",
            "..##wwwwwwww##..",
            ".#wwwwwbbwwwww#.",
            "#wwwwwwbbwwwwww#",
            "#wwwwwwwwwwwwww#",
            "#wwwwwbbbwwwwww#",
            "#wwwwwwbbwwwwww#",
            "#wwwwwwbbwwwwww#",
            ".#wwwwwbbwwwww#g",
            "..##wwbbbbww##g.",
            "....##wwww##g...",
            "......#ww#g.....",
            ".......#w#g.....",
            "........##g.....",
            ".........gg.....",
            "................",
        ],
    ),
    (
        32517, // IDI_WINLOGO
        [
            "................",
            "....#rrrr#GGGG#.",
            "...#rrrrr#GGGG#.",
            "...#rrrrr#GGGG#.",
            "..#rrrrr#GGGll#.",
            "..#rrrrr#GGGll#.",
            ".#rrrrr#GGGGGl#.",
            "................",
            "...#nnnnbbb#yyy.",
            "..#nnnbbbnn#yyy.",
            ".#nbbbnnnn#yyyy.",
            "bnnnnnnnn#yyyy..",
            "#nnnnnnn#yyyy...",
            "................",
            "................",
            "................",
        ],
    ),
];

/// The color of an art character; none for a transparent one.
fn color(character: u8) -> Option<u32> {
    Some(match character {
        b'#' => 0x000000,
        b'w' => 0xFFFFFF,
        b'g' => 0x808080,
        b's' => 0xC0C0C0,
        b'n' => 0x000080,
        b'b' => 0x0000FF,
        b'r' => 0xFF0000,
        b'm' => 0x800000,
        b'y' => 0xFFFF00,
        b'o' => 0x808000,
        b'l' => 0x00FF00,
        b'G' => 0x008000,
        b'c' => 0x00FFFF,
        _ => return None,
    })
}

/// Whether `id` names a stock icon (an IDI_ id F2K has art for).
pub fn is_stock(id: u32) -> bool {
    ART.iter().any(|&(art, _)| u32::from(art) == id)
}

/// The stock icon `id`'s image at `width` by `height` (rtl::icon::image's bytes) into `out`, which
/// holds exactly a color image of that size; none for an id with no art.
pub fn write(id: u32, width: i32, height: i32, out: &mut [u8]) -> Option<()> {
    let (_, rows) = ART.iter().find(|&&(art, _)| u32::from(art) == id)?;
    write_image(width, height, true, out, |x, y| {
        let (sx, sy) = (sample(x, width, 16), sample(y, height, 16));
        match color(rows[sy as usize].as_bytes()[sx as usize]) {
            Some(rgb) => (false, rgb),
            None => (true, 0),
        }
    })
}

#[cfg(test)]
mod tests {
    use rtl::icon::image::{Image, ImageHeader};

    use super::*;

    /// Every row is 16 characters of the palette; the small application icon holds the gray and
    /// the silver DrawCaption's capture reads, and no 3DFACE.
    #[test]
    fn the_art_is_whole() {
        for (id, rows) in ART {
            for row in rows {
                assert_eq!(row.len(), 16, "icon {id}");
                assert!(row.bytes().all(|c| c == b'.' || color(c).is_some()));
            }
        }
        let mut out = std::vec![0u8; ImageHeader::new(16, 16, true).byte_len()];
        write(32512, 16, 16, &mut out).unwrap();
        let image = Image::parse(&out).unwrap();
        let colors: std::vec::Vec<u32> = (0..256)
            .filter(|i| !image.and(i % 16, i / 16))
            .map(|i| image.xor(i % 16, i / 16))
            .collect();
        assert!(colors.contains(&0x808080) && colors.contains(&0xC0C0C0));
        assert!(!colors.contains(&0xD4D0C8));
        assert!(write(1, 16, 16, &mut out).is_none());
    }

    /// The small IDI_WINLOGO holds the menus capture's pure lime and blue pixels: 5 lime at rows 4
    /// to 6 and columns 12 and 13, 10 blue at rows 8 to 11 and columns 0 to 10.
    #[test]
    fn the_logo_shows_the_captured_colors() {
        let mut out = std::vec![0u8; ImageHeader::new(16, 16, true).byte_len()];
        write(32517, 16, 16, &mut out).unwrap();
        let image = Image::parse(&out).unwrap();
        let ink = |rgb: u32| {
            let at: std::vec::Vec<(i32, i32)> = (0..256)
                .map(|i| (i % 16, i / 16))
                .filter(|&(x, y)| !image.and(x, y) && image.xor(x, y) == rgb)
                .collect();
            let rows = at.iter().map(|p| p.1);
            let columns = at.iter().map(|p| p.0);
            (
                at.len(),
                (rows.clone().min(), rows.max()),
                (columns.clone().min(), columns.max()),
            )
        };
        assert_eq!(ink(0x00FF00), (5, (Some(4), Some(6)), (Some(12), Some(13))));
        assert_eq!(
            ink(0x0000FF),
            (10, (Some(8), Some(11)), (Some(0), Some(10)))
        );
    }
}
