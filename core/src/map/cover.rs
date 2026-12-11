//! The ground cover grid: what the ground is made of, square by square (forest
//! floor, bare earth, rock, damp). Everything else is grass. The client
//! paints the ground from it; it says nothing (yet) about who can see whom.
//!
//! Stored in `ground.bin`, four bytes a square in that order (0 none .. 255
//! full), row by row along +Z (row 0 is the north edge), west to east.

use serde::{Deserialize, Serialize};

/// How the ground cover grid is laid out (the `ground` entry in `map.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroundDef {
    /// Squares per side.
    pub cells: usize,
    /// The file, relative to the map's folder.
    pub file: String,
}

/// What one square of ground is made of (each 0..1).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Ground {
    /// Forest floor: moss, needles, leaves.
    pub forest: f32,
    /// Bare, stony earth (a stream bed, worn ground).
    pub bare: f32,
    /// Rock showing through (steep ground).
    pub rock: f32,
    /// Damp.
    pub wet: f32,
}

impl Ground {
    pub fn to_bytes(self) -> [u8; 4] {
        [self.forest, self.bare, self.rock, self.wet]
            .map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
    }
}

/// The grid itself.
#[derive(Debug, Clone, PartialEq)]
pub struct GroundCover {
    pub cells: usize,
    /// `cells * cells * 4` bytes.
    pub bytes: Vec<u8>,
}

impl GroundCover {
    pub fn from_bytes(cells: usize, bytes: &[u8]) -> Result<Self, String> {
        if cells == 0 || bytes.len() != cells * cells * 4 {
            return Err(format!(
                "ground file has {} bytes, expected {} ({cells} x {cells} x 4)",
                bytes.len(),
                cells * cells * 4
            ));
        }
        Ok(Self {
            cells,
            bytes: bytes.to_vec(),
        })
    }

    /// The ground at a world position, on a map `size_m` across.
    pub fn at(&self, size_m: f32, x: f32, z: f32) -> Ground {
        let cell = |v: f32| {
            let i = (v / size_m + 0.5) * self.cells as f32;
            (i.max(0.0) as usize).min(self.cells - 1)
        };
        let i = (cell(z) * self.cells + cell(x)) * 4;
        let v = |k: usize| f32::from(self.bytes[i + k]) / 255.0;
        Ground {
            forest: v(0),
            bare: v(1),
            rock: v(2),
            wet: v(3),
        }
    }
}
