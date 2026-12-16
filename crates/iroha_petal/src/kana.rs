//! The kana layer: data in the katakana tiles of the bands above and below the square.
//!
//! The card ([`crate::layout::CARD_HEIGHT`]) is the square code with a band of katakana tiles
//! above and below it, in the part of an upright phone's camera frame that the square leaves
//! unused. Each band holds 306 tiles ([`kana_tiles`]); eight are pilots with fixed symbols
//! ([`KANA_PILOT_SYMBOLS`]) and the other 298 carry two lanes:
//!
//! | lane | cells | codeword | data | parity |
//! |------|-------|----------|------|--------|
//! | `P0`, `P1` polarity | 296 data tiles × 1 bit (light or dark) | 37 B | 20 B | 17 B |
//! | `K0`, `K1` glyph | 298 data tiles × 4 bits (one of sixteen katakana) | 149 B | 116 B | 33 B |
//!
//! Light tiles carry ink glyphs. Dark tiles carry glyphs graded by row from pink near
//! the square to ice at the edge. Data tile `i` of a band (its tiles that are not pilots, in
//! reading order) shows bit `i` of the band's polarity codeword (most significant bit first; the
//! last two data tiles, beyond the codeword, are light) and nibble `i` of its glyph codeword (the
//! high nibble of byte `i / 2` for even `i`).
//!
//! Every kana lane is one Reed–Solomon codeword, XOR-whitened: fountain atoms from their own
//! repair range ([`KANA_ID_BASE`], see [`kana_first_id`]) and a CRC-32C check that binds them to
//! the stream tag, the frame and the lane ([`kana_check`]). The lanes have no header: a reader
//! takes the frame from the square's lanes and also tries the neighbouring frames, because a
//! rolling shutter or a stale frame can show a band from the frame before or after the square.
//!
//! [`read_kana`] reads the bands of a decoded capture. The square's pose, extended beyond the
//! square, places every tile. For narrow glyphs a direct 6 × 6 read can verify both lanes
//! using the square pose alone. A failed glyph word with reliable evidence can reuse
//! those taps to compensate for local brightness and adjacent strokes. A final
//! estimate of spatially varying blur can rescore uncertain glyphs. A bounded
//! binary solve can then resolve ambiguous glyphs using the same parity. If the pair
//! still fails, the reader searches for each band's pilots and fits an affine
//! correction to their offsets to move every tile of the band. The pilots also
//! pick the blur of the glyph templates and the levels that tell light tiles from dark ones. Each
//! data tile initially takes the polarity its mean level shows and the glyph whose template
//! correlates best with its samples. A failed polarity word gets a threshold fitted directly
//! to the visible data tiles. If a glyph word fails, a verified polarity word lets the
//! reader reconsider all sixteen glyph scores for the correct polarity of each tile.
//! The last sampling pass uses the tile interior for sharper images. At the strongest
//! blur it downweights edge light on a 6×6 grid. Weak bands can reuse the same samples
//! to subtract the spill predicted by the verified polarity of each neighbour.

use std::sync::OnceLock;

use crate::crc::crc32c;
use crate::decode::{DecodedFrame, LaneResult};
use crate::fountain::Atom;
use crate::glyphs::GLYPH_COUNT;
use crate::image::Luma;
use crate::lanes::ATOM_LEN;
use crate::layout::{
    CANVAS, KANA_BANDS, KANA_COLUMNS, KANA_PILOT_SYMBOLS, KANA_PILOTS, KANA_ROWS, KANA_TILE,
    kana_data_tiles, kana_inked, kana_inside, kana_pilot_tiles, kana_tiles,
};
use crate::prng::Xorshift32;
use crate::rs::{ReedSolomon, RsError};
use crate::stream::{AtomPacket, LaneHeader};
use crate::turns::TURN_ID_BASE;

mod narrow;
mod weights;

/// Data tiles of each band.
pub const KANA_DATA_TILES: usize = 298;
/// Codeword length of a glyph lane in bytes (two data tiles per byte).
pub const KANA_GLYPH_WORD: usize = KANA_DATA_TILES / 2;
/// Parity bytes of a glyph lane.
pub const KANA_GLYPH_PARITY: usize = 33;
/// Atoms carried by each glyph lane.
pub const KANA_GLYPH_ATOMS: usize = 7;
/// Codeword length of a polarity lane in bytes (eight data tiles per byte).
pub const KANA_POLARITY_WORD: usize = KANA_DATA_TILES / 8;
/// Parity bytes of a polarity lane.
pub const KANA_POLARITY_PARITY: usize = 17;
/// Atoms carried by each polarity lane.
pub const KANA_POLARITY_ATOMS: usize = 1;
/// Bytes of the check that closes a kana lane's data.
pub const KANA_CHECK_LEN: usize = 4;
/// Fountain id of the first kana atom of frame 0, just above the turn lanes' range
/// (`2³¹ + 16 · 65536`).
pub const KANA_ID_BASE: u32 = TURN_ID_BASE + (1 << 20);
/// Kana atom ids reserved per frame (eight per band).
const KANA_IDS_PER_FRAME: u32 = 16;
/// Tiles of both bands.
pub const KANA_TILE_COUNT: usize = 612;

const _: () = {
    assert!(KANA_GLYPH_WORD - KANA_GLYPH_PARITY == KANA_GLYPH_ATOMS * ATOM_LEN + KANA_CHECK_LEN);
    assert!(
        KANA_POLARITY_WORD - KANA_POLARITY_PARITY
            == KANA_POLARITY_ATOMS * ATOM_LEN + KANA_CHECK_LEN
    );
    assert!(KANA_GLYPH_ATOMS + KANA_POLARITY_ATOMS <= KANA_IDS_PER_FRAME as usize / KANA_BANDS);
    assert!(KANA_TILE_COUNT == KANA_BANDS * (KANA_DATA_TILES + KANA_PILOTS));
};

/// What a kana lane carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KanaKind {
    /// Light or dark tiles.
    Polarity,
    /// The tiles' katakana.
    Glyph,
}

/// One of the four kana lanes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KanaLane {
    /// Band: 0 above the square, 1 below it.
    pub band: u8,
    /// What the lane carries.
    pub kind: KanaKind,
}

impl KanaLane {
    /// The four lanes: `P0`, `K0`, `P1`, `K1`.
    pub const ALL: [Self; 4] = [
        Self {
            band: 0,
            kind: KanaKind::Polarity,
        },
        Self {
            band: 0,
            kind: KanaKind::Glyph,
        },
        Self {
            band: 1,
            kind: KanaKind::Polarity,
        },
        Self {
            band: 1,
            kind: KanaKind::Glyph,
        },
    ];

    /// Codeword length in bytes.
    #[must_use]
    pub const fn word_len(self) -> usize {
        match self.kind {
            KanaKind::Polarity => KANA_POLARITY_WORD,
            KanaKind::Glyph => KANA_GLYPH_WORD,
        }
    }

    /// Parity bytes.
    #[must_use]
    pub const fn parity_len(self) -> usize {
        match self.kind {
            KanaKind::Polarity => KANA_POLARITY_PARITY,
            KanaKind::Glyph => KANA_GLYPH_PARITY,
        }
    }

    /// Data bytes: the atoms, then their check.
    #[must_use]
    pub const fn data_len(self) -> usize {
        self.word_len() - self.parity_len()
    }

    /// Atoms carried.
    #[must_use]
    pub const fn atoms(self) -> usize {
        match self.kind {
            KanaKind::Polarity => KANA_POLARITY_ATOMS,
            KanaKind::Glyph => KANA_GLYPH_ATOMS,
        }
    }

    /// The byte that names the lane in its check: `0x10 | band << 1 | kind` (polarity 0, glyph 1).
    #[must_use]
    pub const fn code(self) -> u8 {
        0x10 | self.band << 1
            | match self.kind {
                KanaKind::Polarity => 0,
                KanaKind::Glyph => 1,
            }
    }

    /// The lane's name in reports: `P0`, `K0`, `P1` or `K1`.
    #[must_use]
    pub fn name(self) -> String {
        let kind = match self.kind {
            KanaKind::Polarity => 'P',
            KanaKind::Glyph => 'K',
        };
        format!("{kind}{}", self.band)
    }

    /// Seed of the whitening sequence: "POL0", "POL1" for polarity, "KAN0", "KAN1" for glyphs.
    const fn whitening_seed(self) -> u32 {
        match self.kind {
            KanaKind::Polarity => 0x504F_4C30 + self.band as u32,
            KanaKind::Glyph => 0x4B41_4E30 + self.band as u32,
        }
    }

    /// The whitening sequence: one byte per codeword byte from a [`Xorshift32`].
    #[must_use]
    pub fn whitening(self) -> Vec<u8> {
        let mut rng = Xorshift32::new(self.whitening_seed());
        (0..self.word_len()).map(|_| rng.next_byte()).collect()
    }
}

/// Fountain id of the first atom `lane` carries in `frame`: `KANA_ID_BASE + 16 · frame +
/// 8 · band`, plus 7 for the polarity lane (the glyph lane's seven atoms come first).
#[must_use]
pub fn kana_first_id(frame: u16, lane: KanaLane) -> u32 {
    let slot = match lane.kind {
        KanaKind::Glyph => 0,
        KanaKind::Polarity => KANA_GLYPH_ATOMS as u32,
    };
    KANA_ID_BASE + u32::from(frame) * KANA_IDS_PER_FRAME + u32::from(lane.band) * 8 + slot
}

/// The check of a kana lane: CRC-32C over the stream tag, the frame (big-endian), the lane's
/// [`KanaLane::code`] and the atoms.
#[must_use]
pub fn kana_check(header: LaneHeader, lane: KanaLane, atoms: &[u8]) -> u32 {
    let mut bytes = Vec::with_capacity(4 + atoms.len());
    bytes.push(header.tag);
    bytes.extend_from_slice(&header.frame.to_be_bytes());
    bytes.push(lane.code());
    bytes.extend_from_slice(atoms);
    crc32c(&bytes)
}

/// The data of a kana lane: the atoms followed by their [`kana_check`] (big-endian).
///
/// # Panics
/// Panics when `atoms` is not the lane's atom count long.
#[must_use]
pub fn kana_data(header: LaneHeader, lane: KanaLane, atoms: &[u8]) -> Vec<u8> {
    assert_eq!(atoms.len(), lane.atoms() * ATOM_LEN, "kana atoms length");
    let mut data = atoms.to_vec();
    data.extend_from_slice(&kana_check(header, lane, atoms).to_be_bytes());
    data
}

/// The atoms of kana lane data whose check matches `header` and `lane`.
#[must_use]
pub fn kana_packet(header: LaneHeader, lane: KanaLane, data: &[u8]) -> Option<AtomPacket> {
    if data.len() != lane.data_len() {
        return None;
    }
    let (atoms, check) = data.split_at(lane.atoms() * ATOM_LEN);
    if kana_check(header, lane, atoms).to_be_bytes() != check {
        return None;
    }
    Some(AtomPacket {
        beacon: None,
        header,
        first_id: kana_first_id(header.frame, lane),
        atoms: atoms
            .as_chunks::<ATOM_LEN>()
            .0
            .iter()
            .map(|chunk| {
                let mut atom: Atom = [0; ATOM_LEN];
                atom.copy_from_slice(chunk);
                atom
            })
            .collect(),
    })
}

/// Encodes kana lane data into the transmitted (whitened) codeword.
///
/// # Panics
/// Panics when `data` is not exactly [`KanaLane::data_len`] bytes.
#[must_use]
pub fn encode_kana_lane(lane: KanaLane, data: &[u8]) -> Vec<u8> {
    assert_eq!(data.len(), lane.data_len(), "kana data length mismatch");
    let mut word = ReedSolomon::new(lane.parity_len()).encode(data);
    for (byte, mask) in word.iter_mut().zip(lane.whitening()) {
        *byte ^= mask;
    }
    word
}

/// Decodes a transmitted kana codeword, returning its data and how many byte positions the
/// Reed–Solomon decoder rewrote. The check is not verified here (see [`kana_packet`]).
///
/// # Errors
/// Returns [`RsError`] when the word is uncorrectable.
pub fn decode_kana_lane_counted(
    lane: KanaLane,
    transmitted: &[u8],
    erasures: &[usize],
) -> Result<(Vec<u8>, usize), RsError> {
    if transmitted.len() != lane.word_len() {
        return Err(RsError::InvalidShape);
    }
    let mut word: Vec<u8> = transmitted
        .iter()
        .zip(lane.whitening())
        .map(|(byte, mask)| byte ^ mask)
        .collect();
    let corrected = ReedSolomon::new(lane.parity_len()).decode(&mut word, erasures)?;
    word.truncate(lane.data_len());
    Ok((word, corrected))
}

/// What one tile shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct KanaSymbol {
    /// Glyph `0..16` ([`crate::glyphs::GLYPH_CHARS`]).
    pub glyph: u8,
    /// Light (filled) or dark.
    pub light: bool,
}

/// The symbols of every tile (pilots fixed, data tiles light with glyph 0).
#[must_use]
pub fn pilot_symbols() -> [KanaSymbol; KANA_TILE_COUNT] {
    let mut symbols = [KanaSymbol {
        glyph: 0,
        light: true,
    }; KANA_TILE_COUNT];
    for (index, tile) in kana_tiles().iter().enumerate() {
        if let Some(pilot) = tile.pilot {
            let (glyph, light) = KANA_PILOT_SYMBOLS[usize::from(pilot)];
            symbols[index] = KanaSymbol { glyph, light };
        }
    }
    symbols
}

/// Shows the transmitted codewords of `band` on its data tiles: `polarity` (37 bytes) and
/// `glyphs` (149 bytes).
///
/// # Panics
/// Panics when a codeword has the wrong length or `band` is not below [`KANA_BANDS`].
pub fn set_kana_symbols(
    symbols: &mut [KanaSymbol; KANA_TILE_COUNT],
    band: u8,
    polarity: &[u8],
    glyphs: &[u8],
) {
    assert_eq!(polarity.len(), KANA_POLARITY_WORD);
    assert_eq!(glyphs.len(), KANA_GLYPH_WORD);
    for (i, &tile) in kana_data_tiles(band).iter().enumerate() {
        let light = if i < KANA_POLARITY_WORD * 8 {
            polarity[i / 8] >> (7 - i % 8) & 1 == 1
        } else {
            true
        };
        let byte = glyphs[i / 2];
        let glyph = if i % 2 == 0 { byte >> 4 } else { byte & 0x0F };
        symbols[tile] = KanaSymbol { glyph, light };
    }
}

/// Packs the polarity codeword `band`'s data tiles show.
#[must_use]
pub fn polarity_word(
    symbols: &[KanaSymbol; KANA_TILE_COUNT],
    band: u8,
) -> [u8; KANA_POLARITY_WORD] {
    let mut word = [0u8; KANA_POLARITY_WORD];
    for (i, &tile) in kana_data_tiles(band)
        .iter()
        .enumerate()
        .take(KANA_POLARITY_WORD * 8)
    {
        if symbols[tile].light {
            word[i / 8] |= 1 << (7 - i % 8);
        }
    }
    word
}

/// Packs the glyph codeword `band`'s data tiles show.
#[must_use]
pub fn glyph_word(symbols: &[KanaSymbol; KANA_TILE_COUNT], band: u8) -> [u8; KANA_GLYPH_WORD] {
    let mut word = [0u8; KANA_GLYPH_WORD];
    for (i, &tile) in kana_data_tiles(band).iter().enumerate() {
        let nibble = symbols[tile].glyph & 0x0F;
        word[i / 2] |= if i % 2 == 0 { nibble << 4 } else { nibble };
    }
    word
}

// ---- reading ------------------------------------------------------------------------------------

/// Gaussian blurs (σ in canvas units) of the glyph templates; the pilots pick one per band.
pub const KANA_BLURS: [f64; 5] = [1.0, 1.6, 2.4, 3.4, 4.8];
/// The blur of the template the pilots are first searched with (3.4 units): coarse enough to
/// find a pilot on a 2-unit grid under any blur.
const COARSE_BLUR: usize = 3;
/// Step of the coarse pilot search in canvas units.
const COARSE_STEP: f64 = 2.0;
/// Samples per tile side: points `(i + ½) · 25 / 12` units from the tile's top-left corner.
pub const KANA_GRID: usize = 12;
/// Samples per tile side in the coarse pilot search: points `(i + ½) · 25 / 6`.
pub const KANA_COARSE_GRID: usize = 6;
/// Template raster step in canvas units.
const RASTER_STEP: f64 = 0.5;
/// The raster starts this far outside the tile square, so blur reaches in from the gutter.
const RASTER_MARGIN: f64 = 4.0;
/// Raster side in steps.
const RASTER_SIDE: usize = 67;
/// A pilot whose coarse correlation is below this is not followed further.
const PILOT_COARSE_MIN: f64 = 0.35;
/// A pilot whose final correlation is below this is not used.
const PILOT_MIN: f64 = 0.5;

const POINTS: usize = KANA_GRID * KANA_GRID;
const COARSE_POINTS: usize = KANA_COARSE_GRID * KANA_COARSE_GRID;
const INSET: usize = 2;
const INNER_SIDE: usize = KANA_GRID - 2 * INSET;
const INNER_POINTS: usize = INNER_SIDE * INNER_SIDE;

/// The templates of one blur at the [`KANA_GRID`] points, each mean-centred: the tile's inside,
/// every glyph's ink (a dark tile's template), and every glyph's light-tile template (inside
/// less ink), with the lengths of the dark and light templates and both as unit vectors.
struct Templates {
    inside: [f64; POINTS],
    // Point-major order lets the compiler vectorize the 16 independent
    // glyph sums without regrouping any floating-point additions.
    ink: Vec<[f64; GLYPH_COUNT]>,
    light_norm: [f64; GLYPH_COUNT],
    dark_norm: [f64; GLYPH_COUNT],
    light: Vec<[f64; POINTS]>,
    dark: Vec<[f64; POINTS]>,
}

/// The coarse templates of every glyph under [`COARSE_BLUR`] at the [`KANA_COARSE_GRID`]
/// points, mean-centred and scaled to unit length: light tiles (inside less ink) and dark tiles
/// (ink).
struct CoarseTemplates {
    light: Vec<[f64; COARSE_POINTS]>,
    dark: Vec<[f64; COARSE_POINTS]>,
}

/// Coverage on the template raster: raster point `a` is at `−4 + a / 2` units; each value is the
/// share of its 4 × 4 sub-points `(m − 1.5) / 8` units around it that `covered` holds.
fn raster(covered: impl Fn(f64, f64) -> bool) -> Vec<f64> {
    let mut table = vec![0.0; RASTER_SIDE * RASTER_SIDE];
    for b in 0..RASTER_SIDE {
        for a in 0..RASTER_SIDE {
            let (u0, v0) = (
                -RASTER_MARGIN + a as f64 * RASTER_STEP,
                -RASTER_MARGIN + b as f64 * RASTER_STEP,
            );
            let mut hits = 0u32;
            for n in 0..4 {
                for m in 0..4 {
                    let (u, v) = (
                        u0 + (f64::from(m) - 1.5) / 8.0,
                        v0 + (f64::from(n) - 1.5) / 8.0,
                    );
                    hits += u32::from(covered(u, v));
                }
            }
            table[b * RASTER_SIDE + a] = f64::from(hits) / 16.0;
        }
    }
    table
}

/// Separable Gaussian blur of a raster: taps every [`RASTER_STEP`] out to `⌈3σ / step⌉`, weights
/// `exp(−d² / (2σ²))` normalised by their sum, points outside counting as zero; rows first.
fn blur_raster(table: &[f64], sigma: f64, coarse: bool) -> Vec<f64> {
    let reach = (3.0 * sigma / RASTER_STEP).ceil() as i32;
    let weights: Vec<f64> = (-reach..=reach)
        .map(|k| {
            let d = f64::from(k) * RASTER_STEP;
            (-(d * d) / (2.0 * sigma * sigma)).exp()
        })
        .collect();
    let sum: f64 = weights.iter().sum();
    let weights: Vec<f64> = weights.iter().map(|w| w / sum).collect();
    // Each bilinear sample touches only two columns and two rows. Compute
    // those columns on every source row, then just the requested output rows.
    // Keep each pixel's tap order fixed even when processing a row at once.
    let mut needed = [false; RASTER_SIDE];
    for side in std::iter::once(KANA_GRID).chain(coarse.then_some(KANA_COARSE_GRID)) {
        for i in 0..side {
            let low = ((grid_point(i, side) + RASTER_MARGIN) / RASTER_STEP) as usize;
            needed[low] = true;
            needed[low + 1] = true;
        }
    }
    let radius = reach as usize;
    let taps: Vec<_> = (0..RASTER_SIDE)
        .filter(|&i| needed[i])
        .map(|i| {
            let start = i.saturating_sub(radius);
            let end = (i + radius + 1).min(RASTER_SIDE);
            (i, start, &weights[start + radius - i..end + radius - i])
        })
        .collect();
    let mut rows = vec![0.0; RASTER_SIDE * RASTER_SIDE];
    for (source, dst) in table
        .chunks_exact(RASTER_SIDE)
        .zip(rows.chunks_exact_mut(RASTER_SIDE))
    {
        for &(i, start, kernel) in &taps {
            dst[i] = kernel
                .iter()
                .zip(&source[start..])
                .fold(0.0, |sum, (w, value)| sum + w * value);
        }
    }
    let mut out = vec![0.0; RASTER_SIDE * RASTER_SIDE];
    for &(i, start, kernel) in &taps {
        let dst = &mut out[i * RASTER_SIDE..(i + 1) * RASTER_SIDE];
        for (&w, source) in kernel
            .iter()
            .zip(rows[start * RASTER_SIDE..].chunks_exact(RASTER_SIDE))
        {
            for (pixel, &value) in dst.iter_mut().zip(source) {
                *pixel += w * value;
            }
        }
    }
    out
}

/// Tile-local coordinate of grid index `i` on either axis of a grid of `side` points.
fn grid_point(i: usize, side: usize) -> f64 {
    (i as f64 + 0.5) * f64::from(KANA_TILE) / side as f64
}

/// A blurred raster at the `side × side` grid points (bilinear), mean-centred.
fn sample_raster<const N: usize>(table: &[f64], side: usize) -> [f64; N] {
    let mut out = [0.0; N];
    for j in 0..side {
        for i in 0..side {
            let fa = (grid_point(i, side) + RASTER_MARGIN) / RASTER_STEP;
            let fb = (grid_point(j, side) + RASTER_MARGIN) / RASTER_STEP;
            let (a0, b0) = (fa.floor() as usize, fb.floor() as usize);
            let (ta, tb) = (fa - a0 as f64, fb - b0 as f64);
            let at = |a: usize, b: usize| table[b * RASTER_SIDE + a];
            let top = at(a0, b0) * (1.0 - ta) + at(a0 + 1, b0) * ta;
            let bottom = at(a0, b0 + 1) * (1.0 - ta) + at(a0 + 1, b0 + 1) * ta;
            out[j * side + i] = top * (1.0 - tb) + bottom * tb;
        }
    }
    let mean = out.iter().sum::<f64>() / N as f64;
    for value in &mut out {
        *value -= mean;
    }
    out
}

/// The length of a vector, at least `1e-12`.
fn norm(values: &[f64]) -> f64 {
    values.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-12)
}

/// A vector scaled by `1 / length`.
fn scaled<const N: usize>(values: &[f64; N], length: f64) -> [f64; N] {
    values.map(|v| v / length)
}

/// The light-tile template of a glyph: the inside less the ink, point by point.
fn less<const N: usize>(inside: &[f64; N], ink: &[f64; N]) -> [f64; N] {
    core::array::from_fn(|p| inside[p] - ink[p])
}

/// Every blur's templates and the coarse templates, built once.
fn templates() -> &'static (Vec<Templates>, CoarseTemplates) {
    static TEMPLATES: OnceLock<(Vec<Templates>, CoarseTemplates)> = OnceLock::new();
    TEMPLATES.get_or_init(|| {
        let inside = raster(kana_inside);
        let inks: Vec<Vec<f64>> = (0..GLYPH_COUNT as u8)
            .map(|g| raster(|u, v| kana_inked(g, u, v)))
            .collect();
        let mut coarse = CoarseTemplates {
            light: Vec::new(),
            dark: Vec::new(),
        };
        let blurs = KANA_BLURS
            .iter()
            .enumerate()
            .map(|(index, &sigma)| {
                let inside_blurred = blur_raster(&inside, sigma, index == COARSE_BLUR);
                let inside_points: [f64; POINTS] = sample_raster(&inside_blurred, KANA_GRID);
                let coarse_inside = (index == COARSE_BLUR)
                    .then(|| sample_raster::<COARSE_POINTS>(&inside_blurred, KANA_COARSE_GRID));
                let mut t = Templates {
                    inside: inside_points,
                    ink: vec![[0.0; GLYPH_COUNT]; POINTS],
                    light_norm: [0.0; GLYPH_COUNT],
                    dark_norm: [0.0; GLYPH_COUNT],
                    light: Vec::new(),
                    dark: Vec::new(),
                };
                for (g, ink) in inks.iter().enumerate() {
                    let ink_blurred = blur_raster(ink, sigma, index == COARSE_BLUR);
                    let ink_points: [f64; POINTS] = sample_raster(&ink_blurred, KANA_GRID);
                    let light = less(&inside_points, &ink_points);
                    t.light_norm[g] = norm(&light);
                    t.dark_norm[g] = norm(&ink_points);
                    t.light.push(scaled(&light, t.light_norm[g]));
                    t.dark.push(scaled(&ink_points, t.dark_norm[g]));
                    for (row, ink) in t.ink.iter_mut().zip(ink_points) {
                        row[g] = ink;
                    }
                    if let Some(inside) = &coarse_inside {
                        let coarse_ink: [f64; COARSE_POINTS] =
                            sample_raster(&ink_blurred, KANA_COARSE_GRID);
                        let light = less(inside, &coarse_ink);
                        coarse.light.push(scaled(&light, norm(&light)));
                        coarse.dark.push(scaled(&coarse_ink, norm(&coarse_ink)));
                    }
                }
                t
            })
            .collect();
        (blurs, coarse)
    })
}

/// The template value of `glyph` (light or dark tile) under blur `blur` (an index into
/// [`KANA_BLURS`]) at grid point `(i, j)`, mean-centred and scaled to unit length: conformance
/// probes for ports.
#[must_use]
pub fn template_probe(blur: usize, glyph: u8, light: bool, i: usize, j: usize) -> f64 {
    let t = &templates().0[blur];
    let table = if light { &t.light } else { &t.dark };
    table[usize::from(glyph)][j * KANA_GRID + i]
}

/// The coarse template value of `glyph` (light or dark tile) at coarse grid point `(i, j)`:
/// conformance probes for ports.
#[must_use]
pub fn coarse_template_probe(glyph: u8, light: bool, i: usize, j: usize) -> f64 {
    let t = &templates().1;
    let table = if light { &t.light } else { &t.dark };
    table[usize::from(glyph)][j * KANA_COARSE_GRID + i]
}

/// Samples the tile whose top-left corner is `(x, y)` (square coordinates), moved by `shift`, at
/// the `side × side` grid points into `out`: the pose maps the tile's centre `o` and the points
/// one unit to its right and below it (`o + u`, `o + v`), and grid point `(a, b)` from the centre
/// is sampled at `(o + b·v) + a·u`. Returns the sum. Trimming the outer rows and columns
/// leaves the remaining offsets unchanged, including at fractional pixel scales.
fn sample_raw<const TRIM: usize>(
    image: &Luma,
    frame: &DecodedFrame,
    x: f64,
    y: f64,
    shift: (f64, f64),
    side: usize,
    out: &mut [f64],
) -> f64 {
    let half = f64::from(KANA_TILE) / 2.0;
    let (cx, cy) = (x + half + shift.0, y + half + shift.1);
    let o = frame.pose.apply(cx, cy);
    let right = frame.pose.apply(cx + 1.0, cy);
    let down = frame.pose.apply(cx, cy + 1.0);
    let (ux, uy) = (right.0 - o.0, right.1 - o.1);
    let (vx, vy) = (down.0 - o.0, down.1 - o.1);
    let mut sum = 0.0;
    let width = side - 2 * TRIM;
    for j in 0..width {
        let b = grid_point(j + TRIM, side) - half;
        let (row_x, row_y) = (o.0 + b * vx, o.1 + b * vy);
        for i in 0..width {
            let a = grid_point(i + TRIM, side) - half;
            let value = image.sample(row_x + a * ux, row_y + a * uy);
            out[j * width + i] = value;
            sum += value;
        }
    }
    sum
}

/// Return the original mean and centred energy, leaving centred samples in `out`.
fn sample_tile<const TRIM: usize>(
    image: &Luma,
    frame: &DecodedFrame,
    x: f64,
    y: f64,
    shift: (f64, f64),
    side: usize,
    out: &mut [f64],
) -> (f64, f64) {
    let sum = sample_raw::<TRIM>(image, frame, x, y, shift, side, out);
    let width = side - 2 * TRIM;
    let n = width * width;
    let mean = sum / n as f64;
    let mut energy = 0.0;
    for value in &mut out[..n] {
        *value -= mean;
        energy += *value * *value;
    }
    (mean, energy)
}

/// Correlation of mean-centred samples of energy `energy` with a unit, mean-centred template.
fn correlate(samples: &[f64], energy: f64, template: &[f64]) -> f64 {
    if energy <= 1e-9 {
        return 0.0;
    }
    let dot: f64 = samples.iter().zip(template).map(|(x, t)| x * t).sum();
    dot / energy.sqrt()
}

/// Whether every corner of the tile at `(x, y)` maps inside the image.
fn tile_in_image(image: &Luma, frame: &DecodedFrame, x: f64, y: f64) -> bool {
    let side = f64::from(KANA_TILE);
    [(0.0, 0.0), (side, 0.0), (0.0, side), (side, side)]
        .iter()
        .all(|&(u, v)| {
            let (px, py) = frame.pose.apply(x + u, y + v);
            px >= 0.0 && py >= 0.0 && px < image.width as f64 && py < image.height as f64
        })
}

/// A pilot as found: its tile centre, the shift that fits it best, its level and its polarity.
#[derive(Debug, Clone, Copy)]
struct FoundPilot {
    centre: (f64, f64),
    shift: (f64, f64),
    level: f64,
    light: bool,
}

/// How far (canvas units) the pose can miss a pilot centred `y` units down the square (negative
/// above it): 4 units at the square's edge, growing by 10 over a band's 290-unit height, because a
/// lens's distortion grows away from the square the pose was fitted to.
fn pilot_reach(y: f64) -> f64 {
    let beyond = if y < 0.0 { -y } else { y - f64::from(CANVAS) };
    4.0 + 10.0 * (beyond.max(0.0) / 290.0).min(1.2)
}

/// Coarse search of a pilot: shifts on a [`COARSE_STEP`] grid within its [`pilot_reach`],
/// sampled on the coarse grid under the coarse template; returns the best shift and its
/// correlation.
fn coarse_pilot(image: &Luma, frame: &DecodedFrame, tile: usize) -> ((f64, f64), f64) {
    let t = kana_tiles()[tile];
    let Some(pilot) = t.pilot else {
        return ((0.0, 0.0), f64::MIN);
    };
    let (glyph, light) = KANA_PILOT_SYMBOLS[usize::from(pilot)];
    let coarse = &templates().1;
    let template = if light {
        &coarse.light[usize::from(glyph)]
    } else {
        &coarse.dark[usize::from(glyph)]
    };
    let reach = pilot_reach(t.centre().1);
    let steps = (reach / COARSE_STEP).floor() as i32;
    let mut samples = [0.0; COARSE_POINTS];
    let mut best = ((0.0, 0.0), f64::MIN);
    for dy in -steps..=steps {
        for dx in -steps..=steps {
            let shift = (COARSE_STEP * f64::from(dx), COARSE_STEP * f64::from(dy));
            let (_, energy) = sample_tile::<0>(
                image,
                frame,
                t.x,
                t.y,
                shift,
                KANA_COARSE_GRID,
                &mut samples,
            );
            let score = correlate(&samples, energy, template);
            if score > best.1 {
                best = (shift, score);
            }
        }
    }
    best
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct PilotFit {
    shift: (f64, f64),
    score: f64,
    level: f64,
}

/// Score each position once against every requested blur. The first search
/// shares the same nine sample grids across all five templates. Preserve
/// centre-first tie breaking and the exact order of the correlation sums.
fn refine_pilot<const N: usize>(
    image: &Luma,
    frame: &DecodedFrame,
    tile: usize,
    blurs: [usize; N],
    start: (f64, f64),
    step: f64,
) -> [PilotFit; N] {
    let t = kana_tiles()[tile];
    let mut best = [PilotFit {
        shift: start,
        score: f64::MIN,
        level: 0.0,
    }; N];
    let Some(pilot) = t.pilot else {
        return best;
    };
    let (glyph, light) = KANA_PILOT_SYMBOLS[usize::from(pilot)];
    let models = blurs.map(|blur| {
        let filters = &templates().0[blur];
        if light {
            &filters.light[usize::from(glyph)]
        } else {
            &filters.dark[usize::from(glyph)]
        }
    });
    let mut samples = [0.0; POINTS];
    let mut consider = |shift| {
        let (level, energy) =
            sample_tile::<0>(image, frame, t.x, t.y, shift, KANA_GRID, &mut samples);
        for (fit, model) in best.iter_mut().zip(&models) {
            let score = correlate(&samples, energy, *model);
            if score > fit.score {
                *fit = PilotFit {
                    shift,
                    score,
                    level,
                };
            }
        }
    };
    consider(start);
    for dy in -1..=1 {
        for dx in -1..=1 {
            if dx != 0 || dy != 0 {
                consider((
                    start.0 + step * f64::from(dx),
                    start.1 + step * f64::from(dy),
                ));
            }
        }
    }
    best
}

/// Solves the 3 × 3 system `m · x = r` by Gauss–Jordan elimination with partial pivoting;
/// `None` when a pivot is below `1e-9`.
fn solve3(mut m: [[f64; 3]; 3], mut r: [f64; 3]) -> Option<[f64; 3]> {
    for col in 0..3 {
        let pivot = (col..3).max_by(|&a, &b| m[a][col].abs().total_cmp(&m[b][col].abs()))?;
        if m[pivot][col].abs() < 1e-9 {
            return None;
        }
        m.swap(col, pivot);
        r.swap(col, pivot);
        for row in 0..3 {
            if row == col {
                continue;
            }
            let factor = m[row][col] / m[col][col];
            let pivot_row = m[col];
            for (value, pivot_value) in m[row].iter_mut().zip(pivot_row).skip(col) {
                *value -= factor * pivot_value;
            }
            r[row] -= factor * r[col];
        }
    }
    Some([r[0] / m[0][0], r[1] / m[1][1], r[2] / m[2][2]])
}

/// The shift of every point of a band: an affine function of the tile centre fitted to the found
/// pilots' shifts by least squares (`x` scaled by 512 around the square's middle, `y` by 145
/// around the pilots' mean), or their mean shift when fewer than three pilots fit one.
struct ShiftField {
    x: [f64; 3],
    y: [f64; 3],
    y_centre: f64,
}

impl ShiftField {
    fn fit(pilots: &[FoundPilot]) -> Self {
        let n = pilots.len() as f64;
        let y_centre = pilots.iter().map(|p| p.centre.1).sum::<f64>() / n;
        let mean = |f: &dyn Fn(&FoundPilot) -> f64| pilots.iter().map(f).sum::<f64>() / n;
        let flat = Self {
            x: [mean(&|p| p.shift.0), 0.0, 0.0],
            y: [mean(&|p| p.shift.1), 0.0, 0.0],
            y_centre,
        };
        if pilots.len() < 3 {
            return flat;
        }
        let basis = |p: &FoundPilot| {
            [
                1.0,
                (p.centre.0 - f64::from(CANVAS) / 2.0) / 512.0,
                (p.centre.1 - y_centre) / 145.0,
            ]
        };
        let mut m = [[0.0; 3]; 3];
        let (mut rx, mut ry) = ([0.0; 3], [0.0; 3]);
        for p in pilots {
            let b = basis(p);
            for i in 0..3 {
                for j in 0..3 {
                    m[i][j] += b[i] * b[j];
                }
                rx[i] += b[i] * p.shift.0;
                ry[i] += b[i] * p.shift.1;
            }
        }
        match (solve3(m, rx), solve3(m, ry)) {
            (Some(x), Some(y)) => Self { x, y, y_centre },
            _ => flat,
        }
    }

    fn at(&self, centre: (f64, f64)) -> (f64, f64) {
        let b = [
            1.0,
            (centre.0 - f64::from(CANVAS) / 2.0) / 512.0,
            (centre.1 - self.y_centre) / 145.0,
        ];
        (
            self.x[0] * b[0] + self.x[1] * b[1] + self.x[2] * b[2],
            self.y[0] * b[0] + self.y[1] * b[1] + self.y[2] * b[2],
        )
    }
}

/// A level that varies linearly across the band, fitted by least squares to pilot levels against
/// `(x − 512) / 512`; a constant when the pilots do not spread.
fn level_line(points: &[(f64, f64)]) -> Option<(f64, f64)> {
    if points.is_empty() {
        return None;
    }
    let n = points.len() as f64;
    let mx = points.iter().map(|p| p.0).sum::<f64>() / n;
    let my = points.iter().map(|p| p.1).sum::<f64>() / n;
    let sxx: f64 = points.iter().map(|p| (p.0 - mx).powi(2)).sum();
    if sxx < 1e-6 {
        return Some((my, 0.0));
    }
    let sxy: f64 = points.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
    let slope = sxy / sxx;
    Some((my - slope * mx, slope))
}

/// What a band showed one data tile as.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TileReading {
    /// Index into [`kana_tiles`].
    pub tile: usize,
    /// Decided polarity.
    pub light: bool,
    /// How far the tile's mean level lay from the threshold, in half-contrasts.
    pub light_margin: f64,
    /// Decided glyph.
    pub glyph: u8,
    /// How far the glyph's correlation led the runner-up's.
    pub glyph_lead: f64,
}

/// What a reader saw of one band.
#[derive(Debug, Clone, PartialEq)]
pub struct BandReading {
    /// The blur (σ in canvas units) the pilots chose.
    pub blur: f64,
    /// Pilots found.
    pub pilots: usize,
    /// Every data tile of the band in data order, or `None` for tiles outside the image.
    pub tiles: Vec<Option<TileReading>>,
}

/// Reads one band's tiles; `None` when fewer than two pilots are found or the pilots show no
/// contrast between light and dark tiles.
#[must_use]
pub fn observe_band(image: &Luma, frame: &DecodedFrame, band: u8) -> Option<BandReading> {
    observe_band_scored(image, frame, band, None).map(|fit| fit.reading)
}

/// Retain the original pilot fit until both words of this band are settled.
struct BandFit {
    reading: BandReading,
    field: ShiftField,
    blur: usize,
}

/// The raw mean and both sets of correlations from the initial classifier.
#[derive(Clone, Copy, Default)]
struct GlyphScores {
    level: f64,
    light: [f64; GLYPH_COUNT],
    dark: [f64; GLYPH_COUNT],
}

fn observe_band_scored(
    image: &Luma,
    frame: &DecodedFrame,
    band: u8,
    mut evidence: Option<&mut Vec<GlyphScores>>,
) -> Option<BandFit> {
    let tiles = kana_tiles();
    // coarse search of every pilot in view
    let coarse: Vec<(usize, (f64, f64))> = kana_pilot_tiles(band)
        .into_iter()
        .filter(|&tile| tile_in_image(image, frame, tiles[tile].x, tiles[tile].y))
        .filter_map(|tile| {
            let (shift, score) = coarse_pilot(image, frame, tile);
            (score >= PILOT_COARSE_MIN).then_some((tile, shift))
        })
        .collect();
    if coarse.len() < 2 {
        return None;
    }
    // the blur under which the pilots, each at its best shift within a unit, correlate best
    let blurs: [_; KANA_BLURS.len()] = core::array::from_fn(|i| i);
    let fits: Vec<_> = coarse
        .iter()
        .map(|&(tile, shift)| refine_pilot(image, frame, tile, blurs, shift, 1.0))
        .collect();
    let mut blur = 0;
    let mut best = f64::MIN;
    for index in blurs {
        let sum: f64 = fits.iter().map(|f| f[index].score).sum();
        if sum > best {
            best = sum;
            blur = index;
        }
    }
    let mut found = Vec::new();
    for (&(tile, _), candidates) in coarse.iter().zip(fits) {
        let mut fit = candidates[blur];
        for step in [0.5, 0.25] {
            [fit] = refine_pilot(image, frame, tile, [blur], fit.shift, step);
        }
        if fit.score < PILOT_MIN {
            continue;
        }
        let PilotFit { shift, level, .. } = fit;
        let t = tiles[tile];
        let (_, light) = KANA_PILOT_SYMBOLS[usize::from(t.pilot?)];
        found.push((
            tile,
            FoundPilot {
                centre: t.centre(),
                shift,
                level,
                light,
            },
        ));
    }
    if found.len() < 2 {
        return None;
    }
    let pilots: Vec<FoundPilot> = found.iter().map(|(_, p)| *p).collect();
    let field = ShiftField::fit(&pilots);
    let scaled = |p: &FoundPilot| (p.centre.0 - f64::from(CANVAS) / 2.0) / 512.0;
    let light_line = level_line(
        &pilots
            .iter()
            .filter(|p| p.light)
            .map(|p| (scaled(p), p.level))
            .collect::<Vec<_>>(),
    );
    let dark_line = level_line(
        &pilots
            .iter()
            .filter(|p| !p.light)
            .map(|p| (scaled(p), p.level))
            .collect::<Vec<_>>(),
    );
    let (Some(light_line), Some(dark_line)) = (light_line, dark_line) else {
        return None;
    };
    let templates = &templates().0[blur];
    let mut samples = [0.0; POINTS];
    // Reuse this scratch space across bands. Missing tiles are skipped by the
    // soft reader, so they never consult stale correlations.
    if let Some(saved) = evidence.as_mut() {
        saved.resize(KANA_DATA_TILES, GlyphScores::default());
    }
    let readings = kana_data_tiles(band)
        .iter()
        .enumerate()
        .map(|(i, &tile)| {
            let t = tiles[tile];
            if !tile_in_image(image, frame, t.x, t.y) {
                return None;
            }
            let centre = t.centre();
            let shift = field.at(centre);
            let (mean, energy) =
                sample_tile::<0>(image, frame, t.x, t.y, shift, KANA_GRID, &mut samples);
            let x = (centre.0 - f64::from(CANVAS) / 2.0) / 512.0;
            let high = light_line.0 + light_line.1 * x;
            let low = dark_line.0 + dark_line.1 * x;
            let half = (high - low) / 2.0;
            if half <= 1.0 {
                return None;
            }
            let threshold = high.midpoint(low);
            // a light template is the inside less the ink, so one dot product with the inside
            // and one with each glyph's ink give both polarities' correlations
            let mut scores = [0.0f64; GLYPH_COUNT];
            let mut both = GlyphScores {
                level: mean,
                ..GlyphScores::default()
            };
            if energy > 1e-9 {
                let root = energy.sqrt();
                let inside: f64 = samples
                    .iter()
                    .zip(&templates.inside)
                    .map(|(x, t)| x * t)
                    .sum();
                let mut inks = [0.0; GLYPH_COUNT];
                for (&sample, row) in samples.iter().zip(&templates.ink) {
                    for (sum, &value) in inks.iter_mut().zip(row) {
                        *sum += sample * value;
                    }
                }
                for (g, score) in scores.iter_mut().enumerate() {
                    let ink = inks[g];
                    let light = (inside - ink) / templates.light_norm[g] / root;
                    let dark = ink / templates.dark_norm[g] / root;
                    both.light[g] = light;
                    both.dark[g] = dark;
                    *score = light.max(dark);
                }
            }
            if let Some(saved) = evidence.as_mut() {
                saved[i] = both;
            }
            let mut first = 0;
            for g in 1..GLYPH_COUNT {
                if scores[g] > scores[first] {
                    first = g;
                }
            }
            let second = (0..GLYPH_COUNT)
                .filter(|&g| g != first)
                .map(|g| scores[g])
                .fold(f64::MIN, f64::max);
            Some(TileReading {
                tile,
                light: mean > threshold,
                light_margin: (mean - threshold).abs() / half,
                glyph: first as u8,
                glyph_lead: scores[first] - second,
            })
        })
        .collect();
    let reading = BandReading {
        blur: KANA_BLURS[blur],
        pilots: pilots.len(),
        tiles: readings,
    };
    Some(BandFit {
        reading,
        field,
        blur,
    })
}

/// A kana lane read from a capture, with the header (stream tag and frame) its check matched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KanaResult {
    /// The lane data (atoms and check).
    pub result: LaneResult,
    /// The header the check matched: the square's frame or a neighbouring one.
    pub header: LaneHeader,
}

/// Require both zero syndromes and the valid check of a permitted frame.
fn checked_kana(
    lane: KanaLane,
    tag: u8,
    frames: &[u16],
    trial: &[u8],
    positions: &[usize],
) -> Option<KanaResult> {
    let (data, corrected) = decode_kana_lane_counted(lane, trial, positions).ok()?;
    let header = frames
        .iter()
        .map(|&frame| LaneHeader { tag, frame })
        .find(|&h| kana_packet(h, lane, &data).is_some())?;
    Some(KanaResult {
        result: LaneResult {
            data,
            corrected,
            erasures: positions.len(),
        },
        header,
    })
}

/// A rolling shutter may see either adjacent frame in a band.
fn band_frames(header: LaneHeader) -> [u16; 3] {
    [
        header.frame,
        header.frame.wrapping_add(1),
        header.frame.wrapping_sub(1),
    ]
}

/// Initial read including the neighbouring frames. Polarity has a final
/// trial at 13 erasures, leaving four parity symbols plus its CRC.
fn decode_kana_word(
    lane: KanaLane,
    header: LaneHeader,
    word: &[u8],
    confidence: &[f64],
) -> Option<KanaResult> {
    let frames = band_frames(header);
    let attempt = |trial: &[u8], positions: &[usize]| {
        checked_kana(lane, header.tag, &frames, trial, positions)
    };
    match lane.kind {
        KanaKind::Polarity => {
            crate::rs::retry_counts(word, confidence, &[0, 2, 4, 5, 8, 13], attempt)
        }
        KanaKind::Glyph => crate::rs::retry_erasures(word, confidence, lane.parity_len(), attempt),
    }
}

/// A few blurred pilots can bias the fitted threshold for an entire band.
/// Fit the two clusters to the visible polarity tiles themselves. Exclude
/// the fixed light pair and never use the previous band's saved levels for
/// missing tiles. Keep the original RS and frame-bound CRC requirements.
fn recover_polarity(
    lane: KanaLane,
    header: LaneHeader,
    reading: &BandReading,
    evidence: &[GlyphScores],
) -> Option<KanaResult> {
    clustered_polarity(
        lane,
        header,
        reading
            .tiles
            .iter()
            .zip(evidence)
            .map(|(tile, scores)| tile.map(|_| scores.level)),
    )
}

/// A missing tile cannot vote for the threshold or contribute confidence.
fn clustered_polarity(
    lane: KanaLane,
    header: LaneHeader,
    levels: impl Iterator<Item = Option<f64>> + Clone,
) -> Option<KanaResult> {
    let tiles = levels.take(KANA_POLARITY_WORD * 8);
    let levels: Vec<_> = tiles.clone().flatten().collect();
    if levels.is_empty() {
        return None;
    }
    let threshold = crate::decode::two_means(&levels);
    let mut word = [0; KANA_POLARITY_WORD];
    let mut confidence = [f64::MAX; KANA_POLARITY_WORD];
    for (i, level) in tiles.enumerate() {
        let delta = level.map_or(0., |value| value - threshold);
        if delta > 0.0 {
            word[i / 8] |= 1 << (7 - i % 8);
        }
        confidence[i / 8] = confidence[i / 8].min(delta.abs());
    }
    let frames = band_frames(header);
    crate::rs::retry_counts(&word, &confidence, &[0, 7, 13], |trial, positions| {
        checked_kana(lane, header.tag, &frames, trial, positions)
    })
}

/// Estimate the best glyph's reliability from all sixteen correlations.
/// The residual 1 − best widens the distribution on poorly matched tiles.
/// The 0.01 floor and factor 8 are calibrated on simulated cameras.
fn soft_glyph(scores: &[f64; GLYPH_COUNT]) -> (u8, f64) {
    let mut first = 0;
    for i in 1..GLYPH_COUNT {
        if scores[i] > scores[first] {
            first = i;
        }
    }
    let best = scores[first];
    let mass: f64 = scores
        .iter()
        .map(|&score| ((score - best) * 8.0 / (1.01 - best)).exp())
        .sum();
    (first as u8, mass.recip())
}

/// Point-major as in the primary classifier. A cropped template needs its
/// own mean and norm, computed once per blur, polarity and glyph.
fn inner_templates(blur: usize, light: bool) -> &'static [[f64; GLYPH_COUNT]] {
    type Rows = Vec<[f64; GLYPH_COUNT]>;
    static CACHE: [[OnceLock<Rows>; 2]; KANA_BLURS.len()] =
        [const { [const { OnceLock::new() }; 2] }; KANA_BLURS.len()];
    CACHE[blur][usize::from(light)].get_or_init(|| {
        let table = &templates().0[blur];
        let full = if light { &table.light } else { &table.dark };
        let mut rows = vec![[0.0; GLYPH_COUNT]; INNER_POINTS];
        for (g, template) in full.iter().enumerate() {
            let mut inner: [f64; INNER_POINTS] = core::array::from_fn(|p| {
                template[(p / INNER_SIDE + INSET) * KANA_GRID + p % INNER_SIDE + INSET]
            });
            let mean = inner.iter().sum::<f64>() / INNER_POINTS as f64;
            for v in &mut inner {
                *v -= mean;
            }
            let length = norm(&inner);
            for (row, v) in rows.iter_mut().zip(inner) {
                row[g] = v / length;
            }
        }
        rows
    })
}

struct BroadTemplates {
    rows: Vec<[f64; GLYPH_COUNT]>,
    bias: [[f64; GLYPH_COUNT]; 16],
}

/// Project the four possible light sources into score space once. The bits
/// select left, right, above and below in that order.
fn neighbour_bias(rows: &[[f64; GLYPH_COUNT]], light: bool) -> [[f64; GLYPH_COUNT]; 16] {
    const EDGE: [f64; KANA_COARSE_GRID] = [1., 1. / 3., 1. / 9., 1. / 27., 1. / 81., 1. / 243.];
    let amplitude = if light { 12.0 } else { 18.0 };
    let mut bias = [[0.0; GLYPH_COUNT]; 16];
    for (p, row) in rows.iter().enumerate() {
        let x = p % KANA_COARSE_GRID;
        let y = p / KANA_COARSE_GRID;
        let last = KANA_COARSE_GRID - 1;
        let edges = [EDGE[x], EDGE[last - x], EDGE[y], EDGE[last - y]];
        for (mask, values) in bias.iter_mut().enumerate().skip(1) {
            let mut spill = 0.0;
            for (bit, edge) in edges.iter().enumerate() {
                if mask & (1 << bit) != 0 {
                    spill += edge;
                }
            }
            for (value, w) in values.iter_mut().zip(row) {
                *value += spill * amplitude * w;
            }
        }
    }
    bias
}

/// Pool 2×2 blocks of the strongest blur and downweight the four edge profiles.
/// The two axes are scaled, centred sums and differences of opposing exponential
/// profiles. With predicted spill removed, retain more of the stroke contrast.
fn broad_templates(light: bool, corrected: bool) -> &'static BroadTemplates {
    static CACHE: [OnceLock<BroadTemplates>; 4] = [const { OnceLock::new() }; 4];
    CACHE[usize::from(light) + 2 * usize::from(corrected)].get_or_init(|| {
        let (axes, reduction) = if corrected {
            (
                [
                    [23., -7., -16., -16., -7., 23.],
                    [121., 39., 9., -9., -39., -121.],
                ],
                0.75,
            )
        } else {
            (
                [
                    [38., -13., -25., -25., -13., 38.],
                    [341., 84., 16., -16., -84., -341.],
                ],
                0.9375,
            )
        };
        let table = &templates().0[KANA_BLURS.len() - 1];
        let full = if light { &table.light } else { &table.dark };
        let mut rows = vec![[0.0; GLYPH_COUNT]; COARSE_POINTS];
        for (g, template) in full.iter().enumerate() {
            let mut t: [f64; COARSE_POINTS] = core::array::from_fn(|p| {
                let i = 2 * (p / KANA_COARSE_GRID * KANA_GRID + p % KANA_COARSE_GRID);
                (template[i]
                    + template[i + 1]
                    + template[i + KANA_GRID]
                    + template[i + KANA_GRID + 1])
                    * 0.25
            });
            if corrected {
                // Separable [1, 3, 1] / 5 with nearest-edge extension.
                for step in [1, KANA_COARSE_GRID] {
                    let src = t;
                    for (p, value) in t.iter_mut().enumerate() {
                        let k = p / step % KANA_COARSE_GRID;
                        let left = if k == 0 { p } else { p - step };
                        let right = if k + 1 == KANA_COARSE_GRID {
                            p
                        } else {
                            p + step
                        };
                        *value = (src[left] + 3.0 * src[p] + src[right]) / 5.0;
                    }
                }
            }
            let mean = t.iter().sum::<f64>() / COARSE_POINTS as f64;
            for x in &mut t {
                *x -= mean;
            }
            let mut v = t;
            for axis in axes {
                let mut dx = 0.0;
                let mut dy = 0.0;
                for (p, x) in t.iter().enumerate() {
                    dx += x * axis[p % KANA_COARSE_GRID];
                    dy += x * axis[p / KANA_COARSE_GRID];
                }
                let scale =
                    reduction / (KANA_COARSE_GRID as f64 * axis.iter().map(|x| x * x).sum::<f64>());
                for (p, x) in v.iter_mut().enumerate() {
                    *x -=
                        (dx * axis[p % KANA_COARSE_GRID] + dy * axis[p / KANA_COARSE_GRID]) * scale;
                }
            }
            // Normalize in the weighted metric, using the original t.
            let length = v.iter().zip(t).map(|(x, y)| x * y).sum::<f64>().sqrt();
            for (row, x) in rows.iter_mut().zip(v) {
                row[g] = x / length;
            }
        }
        let bias = if corrected {
            neighbour_bias(&rows, light)
        } else {
            [[0.0; GLYPH_COUNT]; 16]
        };
        BroadTemplates { rows, bias }
    })
}

/// Half confidence at a normalized lead of 1/64, or 1/128 with predicted spill removed.
fn broad_glyph(scores: &[f64; GLYPH_COUNT], energy: f64, corrected: bool) -> (u8, f64) {
    if energy <= 1e-9 {
        return (0, 0.0);
    }
    let mut first = 0;
    let mut second = f64::NEG_INFINITY;
    for g in 1..GLYPH_COUNT {
        if scores[g] > scores[first] {
            second = scores[first];
            first = g;
        } else {
            second = second.max(scores[g]);
        }
    }
    let gap = scores[first] - second;
    let power = gap * gap;
    let divisor = if corrected { 16384.0 } else { 4096.0 };
    (first as u8, power / (power + energy / divisor))
}

/// Skip another sampling pass when clipping exceeds the parity budget or
/// the first classifier barely distinguished the two leading glyphs.
fn retry_lead(reading: &BandReading) -> Option<f64> {
    let missing = reading
        .tiles
        .chunks_exact(2)
        .filter(|pair| pair.iter().any(Option::is_none))
        .count();
    if missing > KANA_GLYPH_PARITY {
        return None;
    }
    let mut present = 0;
    let mut lead = 0.0;
    for tile in reading.tiles.iter().flatten() {
        present += 1;
        lead += tile.glyph_lead;
    }
    let minimum = if reading.blur >= KANA_BLURS[KANA_BLURS.len() - 1] {
        11.0 / 256.0
    } else {
        0.06
    };
    let mean = lead / f64::from(present);
    (mean >= minimum).then_some(mean)
}

fn verified_light(signs: &[u8], i: usize) -> bool {
    i >= KANA_POLARITY_WORD * 8 || signs[i / 8] >> (7 - i % 8) & 1 != 0
}

const STRIDE: usize = KANA_COLUMNS + 2;
const GRID_LEN: usize = STRIDE * (KANA_ROWS + 2);

fn cell(i: usize) -> usize {
    let t = kana_tiles()[i];
    (usize::from(t.row) + 1) * STRIDE + usize::from(t.column) + 1
}

fn neighbours(j: usize) -> [usize; 4] {
    [j - 1, j + 1, j - STRIDE, j + STRIDE]
}

/// The sparse lattice has holes and the two bands have different outlines.
/// Include clipped neighbours and pilots. Padding keeps the outer edges dark.
fn neighbour_masks(band: u8, signs: &[u8]) -> [u8; KANA_DATA_TILES] {
    let mut grid = [0_u8; GRID_LEN];
    let tiles = kana_tiles();
    for tile in kana_pilot_tiles(band) {
        let pilot = tiles[tile].pilot.expect("pilot tile");
        grid[cell(tile)] = u8::from(KANA_PILOT_SYMBOLS[usize::from(pilot)].1);
    }
    let data = kana_data_tiles(band);
    for (i, &tile) in data.iter().enumerate() {
        grid[cell(tile)] = u8::from(verified_light(signs, i));
    }
    core::array::from_fn(|i| {
        let [l, r, u, d] = neighbours(cell(data[i]));
        grid[l] | grid[r] << 1 | grid[u] << 2 | grid[d] << 3
    })
}

fn glyph_scores(samples: &[f64], rows: &[[f64; GLYPH_COUNT]]) -> [f64; GLYPH_COUNT] {
    let mut scores = [0.0; GLYPH_COUNT];
    for (sample, row) in samples.iter().zip(rows) {
        for (score, v) in scores.iter_mut().zip(row) {
            *score += sample * v;
        }
    }
    scores
}

/// Sample halfway between the square projection and the fitted pilot position.
/// At the highest blur, both scoring rules can share one grid per visible tile.
fn resample_word(
    image: &Luma,
    frame: &DecodedFrame,
    fit: &BandFit,
    lane: KanaLane,
    header: LaneHeader,
    signs: &[u8],
) -> Option<KanaResult> {
    let reading = &fit.reading;
    let lead = retry_lead(reading)?;
    let sample = |tile: usize| {
        let t = kana_tiles()[tile];
        let (sx, sy) = fit.field.at(t.centre());
        (t, (sx * 0.5, sy * 0.5))
    };
    if fit.blur != KANA_BLURS.len() - 1 {
        return soft_word(lane, header, signs, reading, |_, tile, light| {
            let (t, shift) = sample(tile);
            let mut samples = [0.0; INNER_POINTS];
            let (_, energy) =
                sample_tile::<INSET>(image, frame, t.x, t.y, shift, KANA_GRID, &mut samples);
            if energy <= 1e-9 {
                return (0, 1.0 / GLYPH_COUNT as f64);
            }
            let mut scores = glyph_scores(&samples, inner_templates(fit.blur, light));
            let root = energy.sqrt();
            for score in &mut scores {
                *score /= root;
            }
            soft_glyph(&scores)
        });
    }
    let coarse = |tile| {
        let (t, shift) = sample(tile);
        let mut samples = [0.0; COARSE_POINTS];
        let (_, energy) = sample_tile::<0>(
            image,
            frame,
            t.x,
            t.y,
            shift,
            KANA_COARSE_GRID,
            &mut samples,
        );
        (samples, energy)
    };
    let weak = lead < 1.0 / 16.0;
    let mut saved = Vec::new();
    if lead >= 3.0 / 64.0 {
        if weak {
            saved.reserve_exact(KANA_DATA_TILES);
        }
        let result = soft_word(lane, header, signs, reading, |_, tile, light| {
            let (samples, energy) = coarse(tile);
            if weak {
                saved.push((samples, energy));
            }
            let scores = glyph_scores(&samples, &broad_templates(light, false).rows);
            broad_glyph(&scores, energy, false)
        });
        if result.is_some() || !weak {
            return result;
        }
    }
    // Both calls traverse visible tiles in order. The first may have stopped
    // at the uncertainty limit, leaving only a prefix of the samples cached.
    let mut cached = saved.into_iter();
    let masks = neighbour_masks(lane.band, signs);
    soft_word(lane, header, signs, reading, |i, tile, light| {
        let (samples, energy) = cached.next().unwrap_or_else(|| coarse(tile));
        let table = broad_templates(light, true);
        let mut scores = glyph_scores(&samples, &table.rows);
        for (score, bias) in scores.iter_mut().zip(&table.bias[usize::from(masks[i])]) {
            *score -= bias;
        }
        broad_glyph(&scores, energy, true)
    })
}

/// All soft trials use the same verified polarity and exact frame.
/// The two tiles beyond the re-encoded polarity word are always light.
fn soft_word(
    lane: KanaLane,
    header: LaneHeader,
    signs: &[u8],
    reading: &BandReading,
    mut classify: impl FnMut(usize, usize, bool) -> (u8, f64),
) -> Option<KanaResult> {
    weighted_word(|i| reading.tiles[i].map(|t| classify(i, t.tile, verified_light(signs, i))))?
        .decode(lane, header)
}

// A prediction can help estimate neighbouring strokes even when it is too
// uncertain to decode directly. Keep the byte-decoding guard shared by all paths.
const MAX_WORD_UNCERTAINTY: f64 = 48.0;

struct WeightedWord {
    uncertainty: f64,
    word: [u8; KANA_GLYPH_WORD],
    confidence: [f64; KANA_GLYPH_WORD],
}

impl WeightedWord {
    /// All soft attempts use the same erasure schedule and exact-frame check.
    fn decode(&self, lane: KanaLane, header: LaneHeader) -> Option<KanaResult> {
        if self.uncertainty > MAX_WORD_UNCERTAINTY {
            return None;
        }
        crate::rs::retry_counts(
            &self.word,
            &self.confidence,
            &[7, 15, 23, 29],
            |trial, positions| checked_kana(lane, header.tag, &[header.frame], trial, positions),
        )
    }
}

fn weighted_word(classify: impl FnMut(usize) -> Option<(u8, f64)>) -> Option<WeightedWord> {
    predict_word(MAX_WORD_UNCERTAINTY, classify)
}

fn predict_word(
    limit: f64,
    mut classify: impl FnMut(usize) -> Option<(u8, f64)>,
) -> Option<WeightedWord> {
    let mut word = [0u8; KANA_GLYPH_WORD];
    let mut confidence = [1.0; KANA_GLYPH_WORD];
    let mut uncertainty = 0.0;
    for i in 0..KANA_DATA_TILES {
        let byte = i / 2;
        if let Some((glyph, probability)) = classify(i) {
            word[byte] |= if i % 2 == 0 { glyph << 4 } else { glyph };
            confidence[byte] *= probability;
        } else {
            confidence[byte] = 0.0;
        }
        if i % 2 == 1 {
            uncertainty += 1.0 - confidence[byte];
            // Skip nearly random observations before sorting or running RS.
            if uncertainty > limit {
                return None;
            }
        }
    }
    Some(WeightedWord {
        word,
        confidence,
        uncertainty,
    })
}

/// Reads the kana lanes of the bands not in `skip`, for a capture whose square `frame` decoded
/// under `header` (the stream tag and frame its lanes name). Returns `[[P0, K0], [P1, K1]]`.
#[must_use]
pub fn read_kana(
    image: &Luma,
    frame: &DecodedFrame,
    header: LaneHeader,
    skip: [bool; KANA_BANDS],
) -> [[Option<KanaResult>; 2]; KANA_BANDS] {
    let mut results: [[Option<KanaResult>; 2]; KANA_BANDS] = Default::default();
    let mut evidence = Vec::new();
    let narrow = narrow::in_range(frame);
    for band in 0..KANA_BANDS as u8 {
        if skip[usize::from(band)] {
            continue;
        }
        if narrow && let Some(pair) = narrow::read(image, frame, band, header) {
            results[usize::from(band)] = pair.map(Some);
            continue;
        }
        let Some(fit) = observe_band_scored(image, frame, band, Some(&mut evidence)) else {
            continue;
        };
        let reading = &fit.reading;
        let mut polarity = vec![0u8; KANA_POLARITY_WORD];
        let mut polarity_confidence = vec![f64::MAX; KANA_POLARITY_WORD];
        let mut glyphs = vec![0u8; KANA_GLYPH_WORD];
        let mut glyph_confidence = vec![f64::MAX; KANA_GLYPH_WORD];
        for (i, tile) in reading.tiles.iter().enumerate() {
            let (light, light_margin, glyph, lead) = tile.map_or((false, 0.0, 0, 0.0), |t| {
                (t.light, t.light_margin, t.glyph, t.glyph_lead)
            });
            if i < KANA_POLARITY_WORD * 8 {
                if light {
                    polarity[i / 8] |= 1 << (7 - i % 8);
                }
                let c = &mut polarity_confidence[i / 8];
                *c = c.min(light_margin);
            }
            glyphs[i / 2] |= if i % 2 == 0 { glyph << 4 } else { glyph };
            let c = &mut glyph_confidence[i / 2];
            *c = c.min(lead);
        }
        let lanes = [
            KanaLane {
                band,
                kind: KanaKind::Polarity,
            },
            KanaLane {
                band,
                kind: KanaKind::Glyph,
            },
        ];
        let p = decode_kana_word(lanes[0], header, &polarity, &polarity_confidence)
            .or_else(|| recover_polarity(lanes[0], header, reading, &evidence));
        let k = decode_kana_word(lanes[1], header, &glyphs, &glyph_confidence).or_else(|| {
            let verified = p.as_ref()?;
            let signs = encode_kana_lane(lanes[0], &verified.result.data);
            soft_word(lanes[1], verified.header, &signs, reading, |i, _, light| {
                let scores = &evidence[i];
                soft_glyph(if light { &scores.light } else { &scores.dark })
            })
            .or_else(|| resample_word(image, frame, &fit, lanes[1], verified.header, &signs))
        });
        results[usize::from(band)] = [p, k];
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inner_templates_are_the_normalized_centres_of_the_full_templates() {
        for (index, table) in templates().0.iter().enumerate() {
            for (light, full) in [(true, &table.light), (false, &table.dark)] {
                let inner = inner_templates(index, light);
                for (g, template) in full.iter().enumerate() {
                    let crop: Vec<_> = template
                        .chunks_exact(12)
                        .skip(2)
                        .take(8)
                        .flat_map(|row| &row[2..10])
                        .copied()
                        .collect();
                    let mean = crop.iter().sum::<f64>() / 64.0;
                    let centred: Vec<_> = crop.iter().map(|v| v - mean).collect();
                    let length = norm(&centred);
                    assert_eq!(inner.len(), centred.len());
                    for (row, expected) in inner.iter().zip(centred) {
                        assert!((row[g] - expected / length).abs() < 1e-12);
                    }
                }
            }
        }
    }

    #[test]
    fn broad_blur_projections_classify_all_pooled_templates() {
        let template = &templates().0[KANA_BLURS.len() - 1];
        for (light, full, probe) in [
            (false, &template.dark, -0.085_067_173_499_997_25),
            (true, &template.light, 0.193_213_502_277_035_9),
        ] {
            let rows = &broad_templates(light, false).rows;
            assert_eq!(rows.len(), 36);
            assert!((rows[13][12] - probe).abs() < 1e-12);
            for (glyph, original) in full.iter().enumerate() {
                let mut pooled = [0.; 36];
                for (p, x) in original.iter().enumerate() {
                    pooled[p / 24 * 6 + (p % 12) / 2] += x / 4.;
                }
                let scores = core::array::from_fn(|g| {
                    pooled.iter().zip(rows).map(|(v, row)| v * row[g]).sum()
                });
                let energy = pooled.iter().map(|x| x * x).sum();
                let (choice, confidence) = broad_glyph(&scores, energy, false);
                assert_eq!(usize::from(choice), glyph);
                assert!(confidence > 0.0 && confidence <= 1.0);
                assert!(rows.iter().map(|r| r[glyph]).sum::<f64>().abs() < 1e-12);
            }
        }
    }

    #[test]
    fn neighbour_masks_follow_pilots_holes_and_final_light_tiles() {
        for band in 0..2 {
            let lit = neighbour_masks(band, &[0xff; KANA_POLARITY_WORD]);
            assert_eq!(lit[0], 11);
            assert_eq!(lit[23], if band == 0 { 11 } else { 15 });
            let dark = neighbour_masks(band, &[0; KANA_POLARITY_WORD]);
            assert_eq!(dark[0], 1); // A fixed light pilot to the left.
            assert_eq!(dark[1], 0);
            assert_eq!(dark[295], 2); // Final two tiles have no polarity bit.
            assert_eq!(dark[297], 3);
        }
    }

    #[test]
    fn corrected_template_bias_matches_lit_edges_in_sample_space() {
        for (light, weight, expected) in [
            (false, -0.023_755_836_280_412, -13.173_213_059_812_518),
            (true, 0.227_312_848_909_399, 1.524_004_569_980_471),
        ] {
            let table = broad_templates(light, true);
            assert!((table.rows[13][12] - weight).abs() < 1e-12);
            assert!((table.bias[5][12] - expected).abs() < 1e-12);
            for (mask, bias) in table.bias.iter().enumerate() {
                let mut samples = [0.; COARSE_POINTS];
                for (p, value) in samples.iter_mut().enumerate() {
                    let (x, y) = (p % 6, p / 6);
                    for (bit, distance) in [x, 5 - x, y, 5 - y].into_iter().enumerate() {
                        if mask & (1 << bit) != 0 {
                            *value +=
                                (if light { 12.0 } else { 18.0 }) / 3_f64.powi(distance as i32);
                        }
                    }
                }
                let mean = samples.iter().sum::<f64>() / 36.0;
                let scores = glyph_scores(&samples.map(|x| x - mean), &table.rows);
                for (score, b) in scores.iter().zip(bias) {
                    assert!((score - b).abs() < 1e-12);
                }
            }
        }
    }

    #[test]
    fn broad_glyph_confidence_is_scale_invariant_and_rejects_ties() {
        let mut scores = [0.0; GLYPH_COUNT];
        assert_eq!(broad_glyph(&scores, 0.0, false), (0, 0.0));
        scores[7] = 1.0;
        scores[11] = 1.0;
        assert_eq!(broad_glyph(&scores, 1.0, false), (7, 0.0));
        scores[11] += 1.0 / 64.0;
        assert_eq!(broad_glyph(&scores, 1.0, false), (11, 0.5));
        assert_eq!(broad_glyph(&scores, 4.0, true), (11, 0.5));
        assert_eq!(broad_glyph(&scores, 0.0, true), (0, 0.0));
        assert_eq!(broad_glyph(&scores.map(|x| x * 2.0), 4.0, false), (11, 0.5));
    }

    #[test]
    fn inner_read_counts_missing_pairs_and_ignores_absent_tiles_in_the_mean() {
        let tile = TileReading {
            tile: 0,
            light: false,
            light_margin: 1.0,
            glyph: 3,
            glyph_lead: 0.065,
        };
        let mut reading = BandReading {
            blur: 4.8,
            pilots: 8,
            tiles: vec![Some(tile); KANA_DATA_TILES],
        };
        reading.tiles[..2 * KANA_GLYPH_PARITY].fill(None);
        assert!(retry_lead(&reading).is_some());
        reading.tiles[2 * KANA_GLYPH_PARITY] = None;
        assert!(retry_lead(&reading).is_none());
        reading.tiles.fill(Some(TileReading {
            glyph_lead: 0.046875,
            ..tile
        }));
        assert!(retry_lead(&reading).is_some());
        reading.blur = 3.4;
        assert!(retry_lead(&reading).is_none());
        reading.blur = 4.8;
        reading.tiles.fill(Some(TileReading {
            glyph_lead: 11.0 / 256.0,
            ..tile
        }));
        assert_eq!(retry_lead(&reading), Some(11.0 / 256.0));
        reading.tiles.fill(Some(TileReading {
            glyph_lead: 0.042,
            ..tile
        }));
        assert!(retry_lead(&reading).is_none());
    }

    #[test]
    fn shared_pilot_samples_match_independent_searches_and_keep_centre_on_ties() {
        use crate::geometry::{Homography, Pose};
        let frame = DecodedFrame {
            pose: Pose::plain(Homography([1., 0., 0., 0., 1., 322., 0., 0., 1.])),
            rotation: 0,
            mirrored: false,
            d: None,
            fields: core::array::from_fn(|_| None),
            inferred_corner: None,
        };
        let mut image = Luma::new(1024, 1668);
        let blurs: [_; KANA_BLURS.len()] = core::array::from_fn(|i| i);
        let tile = kana_pilot_tiles(0)[0];
        let start = (0.25, -0.5);
        let ties = refine_pilot(&image, &frame, tile, blurs, start, 1.);
        assert!(ties.iter().all(|fit| fit.shift == start));
        for (i, pixel) in image.data.iter_mut().enumerate() {
            *pixel = (i ^ (i >> 10)) as u8;
        }
        for tile in kana_pilot_tiles(0) {
            let t = kana_tiles()[tile];
            let mut full = [0.0; POINTS];
            let mut inner = [0.0; INNER_POINTS];
            let (a, _) = sample_tile::<0>(&image, &frame, t.x, t.y, start, KANA_GRID, &mut full);
            let (b, _) =
                sample_tile::<INSET>(&image, &frame, t.x, t.y, start, KANA_GRID, &mut inner);
            for (p, sample) in inner.iter().enumerate() {
                let original = full[(p / 8 + 2) * 12 + p % 8 + 2];
                assert!((original + a - (sample + b)).abs() < 1e-10);
            }
            let joint = refine_pilot(&image, &frame, tile, blurs, start, 1.);
            for i in blurs {
                let [alone] = refine_pilot(&image, &frame, tile, [i], start, 1.);
                assert_eq!(joint[i], alone);
            }
        }
    }

    #[test]
    fn lane_sizes_and_ids_are_consistent() {
        assert_eq!(KANA_GLYPH_WORD, 149);
        assert_eq!(KANA_POLARITY_WORD, 37);
        assert_eq!(kana_tiles().len(), KANA_TILE_COUNT);
        assert_eq!(kana_data_tiles(0).len(), KANA_DATA_TILES);
        let mut ids = std::collections::HashSet::new();
        for frame in [0u16, 1, 65_535] {
            for lane in KanaLane::ALL {
                for k in 0..lane.atoms() as u32 {
                    assert!(ids.insert(kana_first_id(frame, lane) + k));
                }
            }
        }
        // above every turn atom id and below the u32 limit
        assert!(kana_first_id(0, KanaLane::ALL[1]) >= crate::turns::turn_first_id(65_535, 3) + 4);
        assert!(kana_first_id(65_535, KanaLane::ALL[2]) < u32::MAX - 16);
    }

    #[test]
    fn whitening_is_balanced_and_distinct_per_lane() {
        let all: Vec<Vec<u8>> = KanaLane::ALL.iter().map(|l| l.whitening()).collect();
        for (lane, w) in KanaLane::ALL.iter().zip(&all) {
            let ones: u32 = w.iter().map(|b| b.count_ones()).sum();
            let bits = (w.len() * 8) as u32;
            assert!(ones > bits * 35 / 100 && ones < bits * 65 / 100, "{lane:?}");
        }
        assert_ne!(all[1][..37], all[0][..]);
        assert_ne!(all[1], all[3]);
    }

    #[test]
    fn symbols_roundtrip_through_codewords() {
        let header = LaneHeader {
            tag: 0x5A,
            frame: 77,
        };
        let mut symbols = pilot_symbols();
        let mut words = Vec::new();
        for band in 0..KANA_BANDS as u8 {
            let polarity_lane = KanaLane {
                band,
                kind: KanaKind::Polarity,
            };
            let glyph_lane = KanaLane {
                band,
                kind: KanaKind::Glyph,
            };
            let p_atoms: Vec<u8> = (0..16).map(|i| i as u8 ^ band).collect();
            let g_atoms: Vec<u8> = (0..112).map(|i| (i as u8).wrapping_mul(7) ^ band).collect();
            let p = encode_kana_lane(polarity_lane, &kana_data(header, polarity_lane, &p_atoms));
            let g = encode_kana_lane(glyph_lane, &kana_data(header, glyph_lane, &g_atoms));
            set_kana_symbols(&mut symbols, band, &p, &g);
            words.push((p, g, p_atoms, g_atoms));
        }
        for (band, (p, g, p_atoms, g_atoms)) in words.iter().enumerate() {
            let band = band as u8;
            assert_eq!(polarity_word(&symbols, band).as_slice(), p.as_slice());
            assert_eq!(glyph_word(&symbols, band).as_slice(), g.as_slice());
            let lane = KanaLane {
                band,
                kind: KanaKind::Glyph,
            };
            let (data, _) = decode_kana_lane_counted(lane, g, &[]).unwrap();
            let packet = kana_packet(header, lane, &data).expect("check matches");
            assert_eq!(packet.first_id, kana_first_id(77, lane));
            assert_eq!(packet.atoms.concat(), *g_atoms);
            // the check refuses another frame, band or kind
            let other = LaneHeader {
                tag: 0x5A,
                frame: 78,
            };
            assert!(kana_packet(other, lane, &data).is_none());
            let polarity = KanaLane {
                band,
                kind: KanaKind::Polarity,
            };
            let (data, _) = decode_kana_lane_counted(polarity, p, &[]).unwrap();
            assert_eq!(
                kana_packet(header, polarity, &data).unwrap().atoms.concat(),
                *p_atoms
            );
        }
        // pilots keep their symbols
        for (index, tile) in kana_tiles().iter().enumerate() {
            if let Some(p) = tile.pilot {
                let (glyph, light) = KANA_PILOT_SYMBOLS[usize::from(p)];
                assert_eq!(symbols[index], KanaSymbol { glyph, light });
            }
        }
    }

    #[test]
    fn sparse_blur_matches_dense_passes_at_every_grid_point() {
        // Use an asymmetric field so swapped axes or skipped edge taps show up.
        let side = RASTER_SIDE;
        let input: Vec<_> = (0..side * side)
            .map(|i| ((i * 29 + i / side) % 37) as f64)
            .collect();
        for (index, &sigma) in KANA_BLURS.iter().enumerate() {
            let coarse = index == COARSE_BLUR;
            let sparse = blur_raster(&input, sigma, coarse);
            let reach = (3.0 * sigma / RASTER_STEP).ceil() as i32;
            let weights: Vec<_> = (-reach..=reach)
                .map(|k| {
                    let d = f64::from(k) * RASTER_STEP;
                    (-(d * d) / (2.0 * sigma * sigma)).exp()
                })
                .collect();
            let sum: f64 = weights.iter().sum();
            let mut dense = input.clone();
            for horizontal in [true, false] {
                let source = dense.clone();
                for (i, pixel) in dense.iter_mut().enumerate() {
                    *pixel = 0.0;
                    for (k, w) in (-reach..=reach).zip(&weights) {
                        let x = (i % side) as i32 + if horizontal { k } else { 0 };
                        let y = (i / side) as i32 + if horizontal { 0 } else { k };
                        if (0..side as i32).contains(&x) && (0..side as i32).contains(&y) {
                            *pixel += (w / sum) * source[y as usize * side + x as usize];
                        }
                    }
                }
            }
            assert_eq!(
                sample_raster::<POINTS>(&sparse, KANA_GRID).map(f64::to_bits),
                sample_raster::<POINTS>(&dense, KANA_GRID).map(f64::to_bits)
            );
            if coarse {
                assert_eq!(
                    sample_raster::<COARSE_POINTS>(&sparse, KANA_COARSE_GRID).map(f64::to_bits),
                    sample_raster::<COARSE_POINTS>(&dense, KANA_COARSE_GRID).map(f64::to_bits)
                );
            }
        }
    }

    #[test]
    fn templates_are_unit_and_tell_glyphs_apart() {
        for blur in 0..KANA_BLURS.len() {
            for g in 0..GLYPH_COUNT as u8 {
                for light in [true, false] {
                    let norm: f64 = (0..POINTS)
                        .map(|p| {
                            template_probe(blur, g, light, p % KANA_GRID, p / KANA_GRID).powi(2)
                        })
                        .sum();
                    assert!((norm - 1.0).abs() < 1e-9);
                }
            }
        }
        // at the sharpest blur no two light templates correlate above 0.8
        let t = &templates().0[0];
        for a in 0..GLYPH_COUNT {
            for b in (a + 1)..GLYPH_COUNT {
                let dot: f64 = t.light[a].iter().zip(&t.light[b]).map(|(x, y)| x * y).sum();
                assert!(dot < 0.8, "glyphs {a} and {b}: {dot}");
            }
        }
    }

    #[test]
    fn soft_glyph_uses_the_full_alphabet_and_keeps_first_on_ties() {
        let mut scores = [0.5; GLYPH_COUNT];
        assert_eq!(soft_glyph(&scores), (0, 1.0 / 16.0));
        scores[7] = 0.9;
        scores[11] = 0.9;
        let (glyph, probability) = soft_glyph(&scores);
        assert_eq!(glyph, 7);
        assert!((0.49..0.5).contains(&probability));
        scores[11] = 0.1;
        assert!(soft_glyph(&scores).1 > 0.99);
    }

    #[test]
    fn glyph_lane_survives_a_full_strength_burst_at_every_offset() {
        // A strip of glare can invert adjacent tiles with high apparent
        // confidence. The first pass must work without a polarity lane.
        let lane = KanaLane::ALL[1];
        let header = LaneHeader { tag: 81, frame: 37 };
        let data = kana_data(header, lane, &[0x67; 112]);
        let word = encode_kana_lane(lane, &data);
        let burst = KANA_GLYPH_PARITY / 2;
        for offset in 0..=word.len() - burst {
            let mut damaged = word.clone();
            for byte in &mut damaged[offset..offset + burst] {
                *byte ^= 0xff;
            }
            let recovered = decode_kana_word(lane, header, &damaged, &[1.0; KANA_GLYPH_WORD])
                .unwrap_or_else(|| panic!("glyph burst at byte {offset}"));
            assert_eq!(recovered.header, header);
            assert_eq!(recovered.result.data, data);
            assert_eq!(recovered.result.corrected, burst);
            assert_eq!(recovered.result.erasures, 0);
        }
    }

    #[test]
    fn extended_polarity_requires_a_matching_crc_even_at_wrap() {
        let lane = KanaLane::ALL[0];
        let header = LaneHeader { tag: 33, frame: 0 };
        let data = kana_data(header, lane, &[11; 16]);
        let mut word = encode_kana_lane(lane, &data);
        let mut confidence = [1.0; KANA_POLARITY_WORD];
        for i in 0..13 {
            word[i] ^= 0x53;
            confidence[i] = 0.0;
        }
        let previous = LaneHeader {
            frame: u16::MAX,
            ..header
        };
        let recovered = decode_kana_word(lane, previous, &word, &confidence).unwrap();
        assert_eq!(recovered.header, header);
        assert_eq!(recovered.result.data, data);
        assert_eq!(recovered.result.erasures, 13);
        let wrong = LaneHeader {
            tag: 34,
            ..previous
        };
        assert!(decode_kana_word(lane, wrong, &word, &confidence).is_none());
    }

    #[test]
    fn polarity_refit_ignores_missing_tiles_and_the_fixed_light_pair() {
        let lane = KanaLane::ALL[0];
        let header = LaneHeader {
            tag: 3,
            frame: u16::MAX,
        };
        let data = kana_data(header, lane, &[42; 16]);
        let word = encode_kana_lane(lane, &data);
        let mut scores = vec![GlyphScores::default(); KANA_DATA_TILES];
        let mut reading = BandReading {
            blur: 1.0,
            pilots: 3,
            tiles: Vec::new(),
        };
        for (i, score) in scores.iter_mut().enumerate() {
            // Stale scratch data and the last two tiles must never move the threshold.
            score.level = if i < 13 * 8 || i >= 8 * word.len() {
                1e6
            } else if word[i / 8] >> (7 - i % 8) & 1 == 1 {
                180.0
            } else {
                90.0
            };
            reading.tiles.push((i >= 13 * 8).then_some(TileReading {
                tile: i,
                light: false,
                light_margin: 0.0,
                glyph: 0,
                glyph_lead: 0.0,
            }));
        }
        let next = LaneHeader { frame: 0, ..header };
        let result = recover_polarity(lane, next, &reading, &scores).unwrap();
        assert_eq!(result.header, header);
        assert_eq!(result.result.data, data);
        assert_eq!(result.result.erasures, 13);
        assert!(recover_polarity(lane, LaneHeader { tag: 4, ..next }, &reading, &scores).is_none());
        reading.tiles.fill(None);
        assert!(recover_polarity(lane, header, &reading, &scores).is_none());
    }

    #[test]
    fn soft_glyphs_recover_thirty_damaged_bytes_only_under_verified_polarity() {
        let [p, k, ..] = KanaLane::ALL;
        let header = LaneHeader { tag: 44, frame: 2 };
        let signs = encode_kana_lane(p, &kana_data(header, p, &[42; 16]));
        let mut polarity = decode_kana_word(p, header, &signs, &[]).unwrap();
        let data = kana_data(header, k, &[7; 112]);
        let mut word = encode_kana_lane(k, &data);
        let mut symbols = pilot_symbols();
        set_kana_symbols(&mut symbols, 0, &signs, &word);
        let mut scores = vec![GlyphScores::default(); KANA_DATA_TILES];
        let mut tiles = Vec::new();
        for (i, &tile) in kana_data_tiles(0).iter().enumerate() {
            let KanaSymbol { glyph, light } = symbols[tile];
            let pair = &mut scores[i];
            let correct = if light {
                &mut pair.light
            } else {
                &mut pair.dark
            };
            correct[usize::from(glyph)] = 0.9;
            if i < 60 && i % 2 == 0 {
                correct[usize::from(glyph ^ 1)] = 0.9001;
                word[i / 2] ^= 0x10;
            }
            tiles.push(Some(TileReading {
                tile,
                light,
                glyph,
                glyph_lead: 0.0,
                light_margin: 1.0,
            }));
        }
        tiles[0] = None;
        let mut reading = BandReading {
            blur: 2.4,
            pilots: 8,
            tiles,
        };
        assert!(decode_kana_word(k, header, &word, &[0.0; KANA_GLYPH_WORD]).is_none());
        let recover = |polarity: &KanaResult, reading: &BandReading| {
            let signs = encode_kana_lane(p, &polarity.result.data);
            soft_word(k, polarity.header, &signs, reading, |i, _, light| {
                soft_glyph(if light {
                    &scores[i].light
                } else {
                    &scores[i].dark
                })
            })
        };
        let result = recover(&polarity, &reading).unwrap();
        assert_eq!(result.result.data, data);
        assert_eq!(result.result.erasures, 29);
        polarity.header.frame += 1;
        assert!(recover(&polarity, &reading).is_none());
        polarity.header = header;
        reading.tiles.fill(None);
        assert!(recover(&polarity, &reading).is_none());
    }
}
