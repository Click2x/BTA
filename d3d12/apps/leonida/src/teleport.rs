//! BTA: an entity's place in the world, and moving it there with the title's own setter.
//!
//! An entity keeps a 4x4 matrix at 40h. Its fourth row holds two offsets within a square of 32 m, the height,
//! and in its fourth word which square that is (x in the low half, y in the high half, both signed). A write of
//! the three numbers alone therefore stays in the square the entity is in. A move anywhere goes through the
//! entity's own function (its table's entry at 170h), which keeps the title's other records of it right.
//!
//! Read in the title's code (1.0.2.1): its reader of a position sign-extends the fourth word's two halves, x's
//! the low one, and adds 32 times each to the offsets; where it makes such a row itself it rounds towards zero
//! (`vroundps` 3), so the offsets carry the sign of the place, and it saturates the squares to 16 bits. What the
//! entry does with its three flags is not read: they are passed as the title's caller passes them.
//!
//! The format and the call are taken from ReVictory-RDNA3 (`victory-hle/src/bench.rs`, VGLALALA and the
//! ReVIctory authors, GPL-3.0-or-later), whose title build is ours.

/// The side of a square, metres.
const SQUARE: f32 = 32.0;
/// How far from the origin a place may be asked for, and how high or low: well inside what sixteen bits of
/// squares hold, and far outside the title's world.
pub const FARTHEST: f32 = 100_000.0;
pub const HIGHEST: f32 = 20_000.0;

/// Whether a place can be asked for.
pub fn askable(at: [f32; 3]) -> bool {
    at.iter().all(|v| v.is_finite()) && at[0].abs() <= FARTHEST && at[1].abs() <= FARTHEST && at[2].abs() <= HIGHEST
}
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

    /// Degrees from +y, turning towards -x, from 0 up to (not at) 360. The second row is the forward axis; 0
    /// when it points straight up or down.
    pub fn heading(&self) -> f32 {
        let (x, y) = (self.0[1][0], self.0[1][1]);
        if !(x.is_finite() && y.is_finite()) || (x == 0.0 && y == 0.0) {
            return 0.0;
        }
        // A hair below 0 rounds up to 360 itself.
        let degrees = (-x).atan2(y).to_degrees().rem_euclid(360.0);
        if degrees < 360.0 { degrees } else { 0.0 }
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
    fn squares_round_towards_zero_as_the_titles_do() {
        // (a place, its row's two offsets, its squares)
        for (at, local, squares) in [
            ([0.0, 0.0, 1.0], [0.0, 0.0], [0i16, 0i16]),
            ([31.5, -31.5, 0.0], [31.5, -31.5], [0, 0]),
            ([32.0, -32.0, 0.0], [0.0, 0.0], [1, -1]),
            ([-33.0, 65.0, 0.0], [-1.0, 1.0], [-1, 2]),
            ([-2139.20, -5542.18, 5.08], [-27.2, -6.18], [-66, -173]),
            ([4000.25, -7999.75, -3.0], [0.25, -31.75], [125, -249]),
        ] {
            let row = pack(at);
            assert!((row[0] - local[0]).abs() < 0.01 && (row[1] - local[1]).abs() < 0.01, "{at:?}: {row:?}");
            assert_eq!(row[3].to_bits().to_le_bytes(), {
                let (x, y) = (squares[0].to_le_bytes(), squares[1].to_le_bytes());
                [x[0], x[1], y[0], y[1]]
            });
            // An offset never has the other sign than its place.
            assert!(row[0] * at[0] >= 0.0 && row[1] * at[1] >= 0.0, "{at:?}: {row:?}");
            assert!(near(unpack(row), at));
        }
    }

    #[test]
    fn the_titles_bytes_read_as_a_place() {
        // A row as the title keeps it: offsets -27.2 and -6.18, height 5.08, squares -66 (BEh FFh) and -173.
        let mut bytes = [0u8; 64];
        for (i, v) in [-27.2f32, -6.18, 5.08].iter().enumerate() {
            bytes[48 + i * 4..52 + i * 4].copy_from_slice(&v.to_le_bytes());
        }
        bytes[60..64].copy_from_slice(&[0xbe, 0xff, 0x53, 0xff]);
        bytes[16..20].copy_from_slice(&(-1.0f32).to_le_bytes());
        let m = Matrix::from_bytes(&bytes);
        assert!(near(m.world(), [-2139.2, -5542.18, 5.08]));
        // Forward along -x is a quarter turn from +y.
        assert!((m.heading() - 90.0).abs() < 0.01);
    }

    #[test]
    fn a_heading_is_below_a_full_turn() {
        let mut m = Matrix([[0.0; 4]; 4]);
        assert_eq!(m.heading(), 0.0);
        m.0[1] = [1.0e-9, 1.0, 0.0, 0.0];
        assert!((0.0..360.0).contains(&m.heading()));
        m.0[1] = [f32::NAN, 1.0, 0.0, 0.0];
        assert_eq!(m.heading(), 0.0);
        for degrees in [0.0f32, 8.8, 90.0, 180.0, 270.0, 359.9] {
            let turned = m.moved([0.0; 3], Some(degrees));
            assert!((turned.heading() - degrees).abs() < 0.01, "{degrees}: {}", turned.heading());
        }
        // 0 faces +y, 90 faces -x.
        assert!(m.moved([0.0; 3], Some(90.0)).0[1][0] < -0.99);
    }

    #[test]
    fn only_places_of_a_world_are_askable() {
        assert!(askable([-2139.2, -5542.18, 5.08]) && askable([0.0; 3]));
        assert!(!askable([2.0e5, 0.0, 0.0]) && !askable([0.0, -2.0e5, 0.0]) && !askable([0.0, 0.0, 3.0e4]));
        assert!(!askable([f32::NAN, 0.0, 0.0]) && !askable([0.0, f32::INFINITY, 0.0]));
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
