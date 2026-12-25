//! Tables that say which colour another one becomes, as colour grading programs write them.

/// The most colours along an edge.
const LARGEST: usize = 128;

#[derive(Clone, PartialEq, Debug)]
pub struct Cube {
    /// How many colours along each edge.
    pub edge: usize,
    /// Red, green and blue from 0 to 1: red changes from each to the next, blue slowest.
    pub colors: Vec<[f32; 3]>,
}

impl Cube {
    /// The text of a `.cube` file.
    pub fn parse(text: &str) -> Result<Self, String> {
        let (mut edge, mut colors) = (0, Vec::new());
        for line in text.lines().map(|l| l.split('#').next().unwrap_or_default().trim()).filter(|l| !l.is_empty()) {
            let mut words = line.split_whitespace();
            match words.next().unwrap_or_default() {
                "LUT_3D_SIZE" => edge = words.next().and_then(|n| n.parse().ok()).filter(|n| (2..=LARGEST).contains(n)).ok_or(format!("Its size has to be from 2 to {LARGEST}."))?,
                "LUT_1D_SIZE" => return Err("It has a table for each color of its own (1D). Only 3D tables can be used.".into()),
                "DOMAIN_MIN" if words.clone().any(|w| w.parse() != Ok(0.0f32)) => return Err("Its colors do not begin at 0.".into()),
                "DOMAIN_MAX" if words.clone().any(|w| w.parse() != Ok(1.0f32)) => return Err("Its colors do not end at 1.".into()),
                word if word.starts_with(|c: char| c.is_ascii_digit() || "+-.".contains(c)) => {
                    let mut numbers = line.split_whitespace().map(|w| w.parse::<f32>().ok().filter(|n| n.is_finite()).map(|n| n.clamp(0.0, 1.0)));
                    let mut next = || numbers.next().flatten().ok_or(format!("\"{line}\" is not a color."));
                    colors.push([next()?, next()?, next()?]);
                }
                _ => {}
            }
        }
        if edge == 0 || colors.len() != edge * edge * edge {
            return Err("It is not a 3D table, or it is not complete.".into());
        }
        Ok(Self { edge, colors })
    }

    /// From a picture of 8 by 8 squares with 64 by 64 colours each, blue first in each pixel. Many tables are
    /// given away like this.
    pub fn from_picture((wide, high): (u32, u32), pixels: &[u8]) -> Result<Self, String> {
        if (wide, high) != (512, 512) || pixels.len() < 512 * 512 * 4 {
            return Err("A picture of a color table has to be 512×512.".into());
        }
        let at = |r: usize, g: usize, b: usize| {
            let from = ((b / 8 * 64 + g) * 512 + b % 8 * 64 + r) * 4;
            [pixels[from + 2], pixels[from + 1], pixels[from]].map(|c| f32::from(c) / 255.0)
        };
        let colors = (0..64 * 64 * 64).map(|n| at(n % 64, n / 64 % 64, n / 4096)).collect();
        Ok(Self { edge: 64, colors })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_is_read_and_a_broken_one_is_not() {
        let text = "TITLE \"x\"\n# a word\nLUT_3D_SIZE 2\nDOMAIN_MIN 0 0 0\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1.5 1 1e0\n";
        let cube = Cube::parse(text).unwrap();
        assert_eq!((cube.edge, cube.colors.len(), cube.colors[1], cube.colors[7]), (2, 8, [1.0, 0.0, 0.0], [1.0; 3]));
        for bad in ["", "LUT_3D_SIZE 2\n0 0 0", "LUT_3D_SIZE 9999", "LUT_3D_SIZE 2\n0 x 0", "LUT_1D_SIZE 2\n0 0 0\n1 1 1", "LUT_3D_SIZE 2\nDOMAIN_MAX 2 2 2"] {
            assert!(Cube::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_picture_is_a_table_too() {
        let pixels: Vec<u8> = (0..512 * 512usize).flat_map(|n| { let (x, y) = (n % 512, n / 512); [((y / 64 * 8 + x / 64) * 4) as u8, (y % 64 * 4) as u8, (x % 64 * 4) as u8, 255] }).collect();
        let cube = Cube::from_picture((512, 512), &pixels).unwrap();
        let color = |r: usize, g: usize, b: usize| cube.colors[(b * 64 + g) * 64 + r].map(|c| (c * 255.0 / 4.0).round() as usize);
        assert_eq!((color(5, 0, 0), color(0, 9, 0), color(63, 1, 20)), ([5, 0, 0], [0, 9, 0], [63, 1, 20]));
        assert!(Cube::from_picture((64, 64), &pixels).is_err());
    }
}
