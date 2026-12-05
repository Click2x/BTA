//! BTA: an entity's place in the world, and moving it there with the title's own setter.
//!
//! An entity keeps a 4x4 matrix at 40h. Its fourth row holds two offsets within a square of 32 m, the height,
//! and in its fourth word which square that is (x in the low half, y in the high half, both signed). A write of
//! the three numbers alone therefore stays in the square the entity is in. A move anywhere goes through the
//! entity's own function (its table's entry at 170h), which keeps the title's other records of it right.
//!
//! The format and the call are taken from ReVictory-RDNA3 (`victory-hle/src/bench.rs`, VGLALALA and the
//! ReVIctory authors, GPL-3.0-or-later), whose title build is ours.

/// The side of a square, metres.
const SQUARE: f32 = 32.0;
/// Where the matrix starts in an entity.
pub const MATRIX_AT: usize = 0x40;
/// The entry of an entity's table that sets its matrix.
pub const SET_MATRIX_ENTRY: usize = 0x170;
/// A place in the title that calls that entry, and the bytes it must hold: if they differ, the executable is
/// another build and nothing is called.
pub const CALL_SITE: usize = 0x33b_d001;
pub const CALL_SITE_BYTES: [u8; 27] = [
    0x48, 0x8b, 0x03, 0x48, 0x8d, 0x56, 0x10, 0x48, 0x89, 0xd9, 0x41, 0xb0, 0x01, 0x41, 0xb1, 0x01, 0xc6, 0x44, 0x24,
    0x20, 0x01, 0xff, 0x90, 0x70, 0x01, 0x00, 0x00,
];

/// Four rows of four, as the title keeps them.
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix(pub [[f32; 4]; 4]);

impl Matrix {
    pub fn from_bytes(bytes: &[u8; 64]) -> Self {
        let mut rows = [[0.0f32; 4]; 4];
        for (i, v) in rows.iter_mut().flatten().enumerate() {
            *v = f32::from_le_bytes([bytes[i * 4], bytes[i * 4 + 1], bytes[i * 4 + 2], bytes[i * 4 + 3]]);
        }
        Matrix(rows)
    }

    /// The world position the fourth row gives.
    pub fn world(&self) -> [f32; 3] {
        unpack(self.0[3])
    }

    /// Degrees from +y, turning towards -x, 0 to 360. The second row is the forward axis.
    pub fn heading(&self) -> f32 {
        (-self.0[1][0]).atan2(self.0[1][1]).to_degrees().rem_euclid(360.0)
    }

    /// This matrix at another place, upright and turned to `heading` if one is given. The first three rows'
    /// fourth words are the title's and stay.
    pub fn moved(&self, to: [f32; 3], heading: Option<f32>) -> Self {
        let mut out = *self;
        if let Some(degrees) = heading {
            let (s, c) = degrees.to_radians().sin_cos();
            for (row, axis) in [[c, s, 0.0], [-s, c, 0.0], [0.0, 0.0, 1.0]].into_iter().enumerate() {
                out.0[row][..3].copy_from_slice(&axis);
            }
        }
        out.0[3] = pack(to);
        out
    }
}

/// The fourth row for a world position.
pub fn pack(at: [f32; 3]) -> [f32; 4] {
    let square = |v: f32| (v / SQUARE).trunc().clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
    let (sx, sy) = (square(at[0]), square(at[1]));
    let word = u32::from(sx as u16) | (u32::from(sy as u16) << 16);
    [at[0] - f32::from(sx) * SQUARE, at[1] - f32::from(sy) * SQUARE, at[2], f32::from_bits(word)]
}

/// The world position of a fourth row.
pub fn unpack(row: [f32; 4]) -> [f32; 3] {
    let word = row[3].to_bits();
    let (sx, sy) = (word as u16 as i16, (word >> 16) as u16 as i16);
    [f32::from(sx) * SQUARE + row[0], f32::from(sy) * SQUARE + row[1], row[2]]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.01)
    }

    #[test]
    fn a_far_place_packs_into_a_square_and_back() {
        let at = [-2139.20, -5542.18, 5.08];
        let row = pack(at);
        assert!(row[0].abs() < SQUARE && row[1].abs() < SQUARE);
        assert_eq!(row[3].to_bits(), u32::from(-66i16 as u16) | (u32::from(-173i16 as u16) << 16));
        assert!(near(unpack(row), at));
    }

    #[test]
    fn a_move_keeps_the_titles_words_and_turns() {
        let mut m = Matrix([[1.0, 0.0, 0.0, 7.0], [0.0, 1.0, 0.0, 8.0], [0.0, 0.0, 1.0, 9.0], [1.0, 2.0, 3.0, 0.0]]);
        m.0[3] = pack([100.0, -100.0, 3.0]);
        let moved = m.moved([10.0, 20.0, 30.0], Some(90.0));
        assert!(near(moved.world(), [10.0, 20.0, 30.0]));
        assert!((moved.heading() - 90.0).abs() < 0.01);
        assert_eq!([moved.0[0][3], moved.0[1][3], moved.0[2][3]], [7.0, 8.0, 9.0]);
        assert_eq!(m.moved([0.0; 3], None).0[1], m.0[1]);
    }
}
