//! Lane codecs: bytes ⇄ transmitted cell states.
//!
//! A frame carries five lanes, and four turn lanes on top of the field lanes (see
//! [`crate::turns`]). Each lane is exactly one Reed–Solomon codeword, XOR-whitened with a fixed
//! pseudo-random sequence so the picture is statistically balanced whatever the payload is:
//!
//! | lane | cells | codeword | data | parity |
//! |------|-------|----------|------|--------|
//! | `D` dots | 240 ring slots × 1 bit | 30 B | 19 B | 11 B |
//! | `F0`–`F3` petals | 840 field cells of one sector × 1 bit | 105 B | 83 B | 22 B |
//! | `T0`–`T3` turns | 360–424 lit petals of one sector × 2 bits | 90–106 B | 68 B | 22–38 B |
//!
//! The katakana tiles of the bands above and below the square carry four more lanes (see
//! [`crate::kana`]). Bit order is most-significant-bit first.

use crate::kana::{KANA_TILE_COUNT, KanaSymbol, pilot_symbols, set_kana_symbols};
use crate::layout::{D_BITS, FIELD_CELLS, KANA_BANDS, RINGS, SECTORS, TOTAL_SLOTS, sector_cells};
use crate::prng::Xorshift32;
use crate::rs::{ReedSolomon, RsError};
use crate::turns::{
    TURN_WORD, carrier_order, carrier_position, carriers, extra_parity, physical_carriers,
    turn_label,
};

/// Length of an atom in bytes.
pub const ATOM_LEN: usize = 16;
/// Bytes of the per-lane header (`tag`, `frame` high, `frame` low).
pub const LANE_HEADER_LEN: usize = 3;
/// Atoms carried by lane `D` when the rings do not carry a beacon.
pub const D_ATOMS: usize = 1;
/// Atom slots per field lane. One sector uses its last slot for a beacon.
pub const FIELD_ATOMS: usize = 5;
/// Most atoms one frame can carry (the four field lanes and lane `D`).
pub const ATOMS_PER_FRAME: usize = SECTORS * FIELD_ATOMS - 1 + D_ATOMS;

/// Codeword length of lane `D` in bytes.
pub const D_WORD: usize = D_BITS / 8;
/// Parity bytes of lane `D`.
pub const D_PARITY: usize = 11;
/// Data bytes of lane `D`.
pub const D_DATA: usize = D_WORD - D_PARITY;
/// Codeword length of a field lane in bytes.
pub const FIELD_WORD: usize = 105;
/// Parity bytes of a field lane.
pub const FIELD_PARITY: usize = 22;
/// Data bytes of a field lane.
pub const FIELD_DATA: usize = FIELD_WORD - FIELD_PARITY;
/// Field cells of a sector that carry no bit (they stay dark).
pub const SPARE_SECTOR_CELLS: usize = FIELD_CELLS / SECTORS - FIELD_WORD * 8;

const _: () = {
    assert!(D_DATA == LANE_HEADER_LEN + D_ATOMS * ATOM_LEN);
    assert!(FIELD_DATA == LANE_HEADER_LEN + FIELD_ATOMS * ATOM_LEN);
    assert!(FIELD_WORD * 8 <= FIELD_CELLS / SECTORS);
};

/// One of the five data lanes of a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lane {
    /// Dots on the three rings.
    D,
    /// The petals of field sector `0..4`.
    Field(u8),
}

impl Lane {
    /// All lanes in decode order.
    pub const ALL: [Self; 5] = [
        Self::D,
        Self::Field(0),
        Self::Field(1),
        Self::Field(2),
        Self::Field(3),
    ];

    /// The four field lanes.
    pub const FIELDS: [Self; SECTORS] = [
        Self::Field(0),
        Self::Field(1),
        Self::Field(2),
        Self::Field(3),
    ];

    /// Codeword length in bytes.
    #[must_use]
    pub const fn word_len(self) -> usize {
        match self {
            Self::D => D_WORD,
            Self::Field(_) => FIELD_WORD,
        }
    }

    /// Parity bytes.
    #[must_use]
    pub const fn parity_len(self) -> usize {
        match self {
            Self::D => D_PARITY,
            Self::Field(_) => FIELD_PARITY,
        }
    }

    /// Data bytes.
    #[must_use]
    pub const fn data_len(self) -> usize {
        self.word_len() - self.parity_len()
    }

    /// Atom slots before reserving space for beacons.
    #[must_use]
    pub const fn atoms(self) -> usize {
        match self {
            Self::D => D_ATOMS,
            Self::Field(_) => FIELD_ATOMS,
        }
    }

    /// The letter that names the lane in reports: `D`, or the sector digit `0`–`3`.
    #[must_use]
    pub const fn letter(self) -> char {
        match self {
            Self::D => 'D',
            Self::Field(sector) => (b'0' + sector) as char,
        }
    }

    fn codec(self) -> LaneCodec {
        LaneCodec {
            word_len: self.word_len(),
            parity: self.parity_len(),
            seed: match self {
                Self::D => 0x444F_5453,                             // "DOTS"
                Self::Field(sector) => 0x5045_5430 + sector as u32, // "PET0" … "PET3"
            },
        }
    }

    /// The fixed whitening sequence of the lane.
    #[must_use]
    pub fn whitening(self) -> Vec<u8> {
        self.codec().masks().collect()
    }
}

/// The common transmitted word format for base, turn and kana lanes.
pub(crate) struct LaneCodec {
    pub word_len: usize,
    pub parity: usize,
    pub seed: u32,
}

impl LaneCodec {
    pub(crate) fn masks(&self) -> impl Iterator<Item = u8> {
        let mut rng = Xorshift32::new(self.seed);
        (0..self.word_len).map(move |_| rng.next_byte())
    }

    pub(crate) fn encode(&self, data: &[u8]) -> Vec<u8> {
        let mut word = ReedSolomon::new(self.parity).encode(data);
        for (byte, mask) in word.iter_mut().zip(self.masks()) {
            *byte ^= mask;
        }
        word
    }

    pub(crate) fn decode(
        &self,
        transmitted: &[u8],
        erasures: &[usize],
    ) -> Result<(Vec<u8>, usize), RsError> {
        if transmitted.len() != self.word_len {
            return Err(RsError::InvalidShape);
        }
        let mut word: Vec<_> = transmitted
            .iter()
            .zip(self.masks())
            .map(|(byte, mask)| byte ^ mask)
            .collect();
        let corrected = ReedSolomon::new(self.parity).decode(&mut word, erasures)?;
        word.truncate(self.word_len - self.parity);
        Ok((word, corrected))
    }
}

/// Encodes lane data into the transmitted (whitened) codeword.
///
/// # Panics
/// Panics when `data` is not exactly [`Lane::data_len`] bytes.
#[must_use]
pub fn encode_lane(lane: Lane, data: &[u8]) -> Vec<u8> {
    assert_eq!(data.len(), lane.data_len(), "lane data length mismatch");
    lane.codec().encode(data)
}

/// Decodes a transmitted codeword, returning the lane data bytes.
///
/// `erasures` lists byte positions the caller distrusts.
///
/// # Errors
/// Returns [`RsError`] when the word is uncorrectable.
pub fn decode_lane(lane: Lane, transmitted: &[u8], erasures: &[usize]) -> Result<Vec<u8>, RsError> {
    decode_lane_counted(lane, transmitted, erasures).map(|(data, _)| data)
}

/// Like [`decode_lane`], also returning how many byte positions the
/// Reed–Solomon decoder rewrote (erased bytes plus unflagged errors).
///
/// # Errors
/// Returns [`RsError`] when the word is uncorrectable.
pub fn decode_lane_counted(
    lane: Lane,
    transmitted: &[u8],
    erasures: &[usize],
) -> Result<(Vec<u8>, usize), RsError> {
    lane.codec().decode(transmitted, erasures)
}

/// Every cell of one frame: what a renderer draws and a decoder samples.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameCells {
    /// Lit state of every ring slot, gate dots included.
    pub dots: [bool; TOTAL_SLOTS],
    /// Lit state of every field cell (spare cells are dark).
    pub petals: [bool; FIELD_CELLS],
    /// Turn position (0–3, see [`crate::turns::turn_angle`]) of every field cell: zero for dark
    /// petals and for lit petals that carry no turn bits.
    pub turns: [u8; FIELD_CELLS],
    /// What every katakana tile shows ([`crate::layout::kana_tiles`] order).
    pub kana: [KanaSymbol; KANA_TILE_COUNT],
}

// Both kinds of lane store their most significant bit first. Slots after the
// end of the word are spares and never contribute to the packed bytes.
fn place_word(cells: &mut [bool], slots: &[usize], word: &[u8]) {
    for (bit, &slot) in slots[..word.len() * 8].iter().enumerate() {
        cells[slot] = word[bit / 8] & (1 << (7 - bit % 8)) != 0;
    }
}

fn pack_word<const N: usize>(cells: &[bool], slots: &[usize]) -> [u8; N] {
    let mut word = [0; N];
    for (bit, &slot) in slots[..N * 8].iter().enumerate() {
        if cells[slot] {
            word[bit / 8] |= 1 << (7 - bit % 8);
        }
    }
    word
}

impl FrameCells {
    /// Builds the cells from the transmitted codewords of lane `D` and the four field lanes, with
    /// every petal unturned (see [`Self::set_turns`]) and only the pilots set among the katakana
    /// tiles (see [`Self::set_kana`]).
    ///
    /// # Panics
    /// Panics when a codeword has the wrong length.
    #[must_use]
    pub fn from_words(d: &[u8], fields: [&[u8]; SECTORS]) -> Self {
        assert_eq!(d.len(), D_WORD);
        let mut dots = [false; TOTAL_SLOTS];
        for &slot in RINGS.gates.iter().flatten() {
            dots[slot] = true;
        }
        place_word(&mut dots, &RINGS.data, d);
        let mut petals = [false; FIELD_CELLS];
        for (sector, word) in fields.into_iter().enumerate() {
            assert_eq!(word.len(), FIELD_WORD);
            place_word(&mut petals, sector_cells(sector), word);
        }
        Self {
            dots,
            petals,
            turns: [0; FIELD_CELLS],
            kana: pilot_symbols(),
        }
    }

    /// Shows the transmitted kana codewords on the bands' data tiles: `words[band]` is
    /// `[polarity, glyphs]` (see [`crate::kana`]).
    ///
    /// # Panics
    /// Panics when a codeword has the wrong length.
    pub fn set_kana(&mut self, words: [[&[u8]; 2]; KANA_BANDS]) {
        for (band, [polarity, glyphs]) in words.into_iter().enumerate() {
            set_kana_symbols(&mut self.kana, band as u8, polarity, glyphs);
        }
    }

    /// Turns the carriers of every sector to show its transmitted turn codeword (see
    /// [`crate::turns`]); a sector with too few lit petals stays unturned.
    ///
    /// # Panics
    /// Panics when a codeword has the wrong length.
    pub fn set_turns(&mut self, words: [&[u8]; SECTORS]) {
        for (sector, word) in words.into_iter().enumerate() {
            assert_eq!(word.len(), TURN_WORD);
            for &cell in carrier_order(sector) {
                self.turns[cell] = 0;
            }
            let Some(chosen) = physical_carriers(&self.petals, sector) else {
                continue;
            };
            let (core, extra) = chosen.split_at(crate::turns::TURN_CARRIERS);
            for (index, &cell) in core.iter().enumerate() {
                self.turns[cell] = carrier_position(word, index);
            }
            if !extra.is_empty() {
                let parity = extra_parity(sector as u8, word);
                for (index, &cell) in extra.iter().enumerate() {
                    self.turns[cell] = carrier_position(&parity, index);
                }
            }
        }
    }

    /// Packs the turns of the carriers of sector `sector` into its core turn codeword, or `None` when
    /// the sector has too few lit petals to carry one.
    #[must_use]
    pub fn turn_word(&self, sector: usize) -> Option<[u8; TURN_WORD]> {
        let chosen = carriers(&self.petals, sector)?;
        let mut word = [0u8; TURN_WORD];
        for (index, cell) in chosen.into_iter().enumerate() {
            word[index / 4] |= turn_label(self.turns[cell]) << (6 - 2 * (index % 4));
        }
        Some(word)
    }

    /// Packs the data dots into a lane `D` codeword.
    #[must_use]
    pub fn d_word(&self) -> [u8; D_WORD] {
        pack_word(&self.dots, &RINGS.data)
    }

    /// Packs the petals of sector `sector` into its field codeword.
    #[must_use]
    pub fn field_word(&self, sector: usize) -> [u8; FIELD_WORD] {
        pack_word(&self.petals, sector_cells(sector))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{SlotRole, slot_roles};

    fn field_data(seed: u8) -> Vec<u8> {
        (0..FIELD_DATA as u8)
            .map(|b| b.wrapping_mul(37) ^ seed)
            .collect()
    }

    #[test]
    fn lane_sizes_are_consistent() {
        assert_eq!(D_WORD, 30);
        assert_eq!((D_DATA, FIELD_DATA), (19, 83));
        assert_eq!(SPARE_SECTOR_CELLS, 4);
        assert_eq!(ATOMS_PER_FRAME, 20);
    }

    #[test]
    fn whitening_is_deterministic_and_balanced() {
        for lane in Lane::ALL {
            let a = lane.whitening();
            assert_eq!(a, lane.whitening());
            let ones: u32 = a.iter().map(|b| b.count_ones()).sum();
            let bits = (a.len() * 8) as u32;
            assert!(
                ones > bits * 38 / 100 && ones < bits * 62 / 100,
                "{lane:?} ones {ones}/{bits}"
            );
        }
        assert_ne!(Lane::Field(0).whitening(), Lane::Field(1).whitening());
    }

    #[test]
    fn lanes_roundtrip_through_cells() {
        let d_data: Vec<u8> = (0..D_DATA as u8).map(|b| b ^ 0xA5).collect();
        let d = encode_lane(Lane::D, &d_data);
        let fields: Vec<Vec<u8>> = (0..SECTORS as u8)
            .map(|s| encode_lane(Lane::Field(s), &field_data(s)))
            .collect();
        let cells = FrameCells::from_words(&d, [&fields[0], &fields[1], &fields[2], &fields[3]]);
        assert_eq!(cells.d_word().as_slice(), d.as_slice());
        assert_eq!(decode_lane(Lane::D, &cells.d_word(), &[]).unwrap(), d_data);
        for (s, field) in fields.iter().enumerate() {
            assert_eq!(cells.field_word(s).as_slice(), field.as_slice());
            assert_eq!(
                decode_lane(Lane::Field(s as u8), &cells.field_word(s), &[]).unwrap(),
                field_data(s as u8)
            );
        }
        // the spare cells at the end of every sector stay dark
        for s in 0..SECTORS {
            for &cell in &sector_cells(s)[FIELD_WORD * 8..] {
                assert!(!cells.petals[cell]);
            }
        }
    }

    #[test]
    fn all_zero_data_still_lights_about_half_the_petals() {
        let zero = vec![0u8; FIELD_DATA];
        let fields: Vec<Vec<u8>> = (0..SECTORS as u8)
            .map(|s| encode_lane(Lane::Field(s), &zero))
            .collect();
        let cells = FrameCells::from_words(
            &encode_lane(Lane::D, &[0; D_DATA]),
            [&fields[0], &fields[1], &fields[2], &fields[3]],
        );
        let lit = cells.petals.iter().filter(|l| **l).count();
        assert!((1300..=2050).contains(&lit), "{lit} lit petals");
    }

    #[test]
    fn gate_dots_are_always_lit_and_guards_dark() {
        let field = [0xFFu8; FIELD_WORD];
        let cells = FrameCells::from_words(&[0xFF; D_WORD], [&field, &field, &field, &field]);
        for (slot, role) in slot_roles().into_iter().enumerate() {
            match role {
                SlotRole::Gate | SlotRole::Data(_) => assert!(cells.dots[slot]),
                SlotRole::Guard | SlotRole::Spare => assert!(!cells.dots[slot]),
            }
        }
    }

    #[test]
    fn counted_decoding_reports_the_rewritten_positions() {
        let data = field_data(9);
        let clean = encode_lane(Lane::Field(2), &data);
        assert_eq!(
            decode_lane_counted(Lane::Field(2), &clean, &[]).unwrap(),
            (data.clone(), 0)
        );
        let mut damaged = clean;
        for position in [0, 7, 19, 31, 60, 104] {
            damaged[position] ^= 0xC3;
        }
        assert_eq!(
            decode_lane_counted(Lane::Field(2), &damaged, &[]).unwrap(),
            (data, 6)
        );
    }

    #[test]
    fn a_word_decoded_under_another_sector_is_refused() {
        let word = encode_lane(Lane::Field(0), &field_data(1));
        for lane in [Lane::Field(1), Lane::Field(2), Lane::Field(3)] {
            assert!(decode_lane(lane, &word, &[]).is_err());
        }
    }
}
