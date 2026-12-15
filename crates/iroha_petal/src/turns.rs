//! The turn layer: data in the way the lit petals point.
//!
//! A field lane tells the decoder exactly which petals of its sector are lit. The first
//! [`TURN_CARRIERS`] lit petals of the sector, in the fixed pseudo-random [`carrier_order`], carry
//! two more bits each: the petal is turned about its own centre by 0°, 45°, 90° or 135° from its
//! outward direction ([`turn_angle`]). A turned petal stays inside its own cell, so it moves no
//! light toward its neighbours and the field lanes read as before; a camera that resolves the
//! petals' shapes also reads the sector's turn lane.
//!
//! The core of each turn lane is an XOR-whitened RS(90, 68) word. It carries four
//! fountain atoms from the repair range (ids from [`TURN_ID_BASE`], see [`turn_first_id`]) and a
//! CRC-32C check that binds them to the stream tag, frame and sector of the field lane they ride
//! on ([`turn_check`]). Carrier `j` shows bits `2j` and `2j + 1` of the transmitted codeword (most
//! significant bit first) as a Gray-coded position ([`turn_position`]). A sector with fewer than
//! [`TURN_CARRIERS`] lit petals turns none (about one sector in 60,000). Spare lit
//! petals carry a punctured RS(106, 68) extension. Its first 90 symbols, after a
//! fixed change of scale, coincide exactly with the core word.
//!
//! [`read_turns`] reads the turn lanes of a decoded capture: every carrier's neighbourhood is
//! sampled in the petal's own outward frame, following a smooth correction of the pose fitted to
//! the carriers' centroids; the blur is the one under which the carriers and their lit neighbours
//! explain the image best; and each carrier takes the turn whose (slightly wider) template matches
//! best once its lit neighbours, at their own decided turns, are subtracted.

use std::{cell::OnceCell, sync::OnceLock};

use crate::crc::crc32c;
use crate::decode::{DecodedFrame, LaneResult};
use crate::fountain::Atom;
use crate::geometry::Pose;
use crate::image::Luma;
use crate::lanes::{ATOM_LEN, FIELD_WORD, Lane, encode_lane};
use crate::layout::{
    BAND_COUNT, BAND_OFFSETS, BAND_SLOTS, FIELD_CELLS, SECTORS, cell_angle, cell_band_slot,
    cell_center, petal_lit, sector_cells,
};
use crate::prng::Xorshift32;
use crate::rs::{ReedSolomon, RsError, gf_exp, gf_inv, gf_mul};
use crate::stream::{AtomPacket, LaneHeader};

/// Turn positions a carrier petal can take.
pub const TURN_POSITIONS: usize = 4;
/// Bits one carrier shows.
pub const TURN_BITS: usize = 2;
/// Carrier petals of a sector needed for the core codeword.
pub const TURN_CARRIERS: usize = 360;
/// Core codeword length of a turn lane in bytes.
pub const TURN_WORD: usize = TURN_CARRIERS * TURN_BITS / 8;
/// Parity bytes of the core turn word.
pub const TURN_PARITY: usize = 22;
/// Data bytes of a turn lane: the atoms, then their check.
pub const TURN_DATA: usize = TURN_WORD - TURN_PARITY;
/// Maximum additional parity bytes carried by spare lit petals.
pub const TURN_EXTRA: usize = 16;
const FULL_WORD: usize = TURN_WORD + TURN_EXTRA;
const FULL_PARITY: usize = TURN_PARITY + TURN_EXTRA;
/// Atoms carried by each turn lane.
pub const TURN_ATOMS: usize = 4;
/// Bytes of the check that closes a turn lane's data.
pub const TURN_CHECK_LEN: usize = 4;
/// Fountain id of the first turn atom of frame 0. The field lanes and lane `D` number their atoms
/// from 0 and never come near it.
pub const TURN_ID_BASE: u32 = 1 << 31;

const _: () = {
    assert!(TURN_DATA == TURN_ATOMS * ATOM_LEN + TURN_CHECK_LEN);
    assert!(FULL_WORD * 4 <= FIELD_WORD * 8);
    assert!(1 << TURN_BITS == TURN_POSITIONS);
    assert!((TURN_CARRIERS * TURN_BITS).is_multiple_of(8));
};

/// The angle (radians, clockwise on screen) by which a petal at turn position `position` is
/// turned from its outward direction: `π · position / 4`.
#[must_use]
pub fn turn_angle(position: u8) -> f64 {
    core::f64::consts::PI * f64::from(position) / TURN_POSITIONS as f64
}

/// The two bits a turn position shows: its Gray code `position ^ (position >> 1)`. Neighbouring
/// positions (135° and 0° neighbour too, a petal turned by 180° differing only by its notch) differ
/// in one bit.
#[must_use]
pub const fn turn_label(position: u8) -> u8 {
    position ^ (position >> 1)
}

/// The turn position that shows the two bits `label` (the inverse of [`turn_label`]).
#[must_use]
pub const fn turn_position(label: u8) -> u8 {
    label ^ (label >> 1)
}

/// The order in which the lit petals of sector `sector` become carriers: its codeword cells (the
/// first `8 ×` [`FIELD_WORD`] of [`sector_cells`]) shuffled by Fisher–Yates with a [`Xorshift32`]
/// seeded `0x4F52_4430 + sector` ("ORD0" … "ORD3"): for `i` from 839 down to 1, position `i`
/// swaps with position `next_u32() mod (i + 1)`.
///
/// # Panics
/// Panics when `sector` is not below [`SECTORS`].
#[must_use]
pub fn carrier_order(sector: usize) -> &'static [usize] {
    static ORDERS: OnceLock<Vec<Vec<usize>>> = OnceLock::new();
    &ORDERS.get_or_init(|| {
        (0..SECTORS)
            .map(|s| {
                let mut order = sector_cells(s)[..FIELD_WORD * 8].to_vec();
                let mut rng = Xorshift32::new(0x4F52_4430 + s as u32);
                for i in (1..order.len()).rev() {
                    let j = rng.next_u32() as usize % (i + 1);
                    order.swap(i, j);
                }
                order
            })
            .collect()
    })[sector]
}

/// The carriers of sector `sector` under the lit map `petals` (one flag per field cell): the
/// first [`TURN_CARRIERS`] lit cells in [`carrier_order`], or `None` when fewer are lit.
///
/// # Panics
/// Panics when `sector` is not below [`SECTORS`] or `petals` holds fewer than [`FIELD_CELLS`]
/// flags.
#[must_use]
pub fn carriers(petals: &[bool], sector: usize) -> Option<Vec<usize>> {
    let mut cells = physical_carriers(petals, sector)?;
    cells.truncate(TURN_CARRIERS);
    Some(cells)
}

/// Carriers actually drawn, including only complete extra bytes in shuffle order.
///
/// # Panics
/// Panics for a sector or petal map outside the bounds of [`carriers`].
#[must_use]
pub fn physical_carriers(petals: &[bool], sector: usize) -> Option<Vec<usize>> {
    let mut cells: Vec<_> = carrier_order(sector)
        .iter()
        .copied()
        .filter(|&cell| petals[cell])
        .take(FULL_WORD * 4)
        .collect();
    cells.truncate(cells.len() / 4 * 4);
    (cells.len() >= TURN_CARRIERS).then_some(cells)
}

// The 38 zero syndromes of a full word include the 22 equations obtained
// by multiplying x^k by D(x) = product(x + alpha^j, j=0..15). D vanishes
// on the suffix. The surviving prefix multiplied by D therefore has the
// core's 22 zero syndromes (its exponents are all shifted by 16).
struct Extension {
    scale: [u8; TURN_WORD],
    inverse: [u8; TURN_WORD],
}

fn extension() -> &'static Extension {
    static EXT: OnceLock<Extension> = OnceLock::new();
    EXT.get_or_init(|| {
        let scale = core::array::from_fn(|i| {
            let x = gf_exp(FULL_WORD - 1 - i);
            (0..TURN_EXTRA).fold(1, |v, j| gf_mul(v, x ^ gf_exp(j)))
        });
        Extension {
            scale,
            inverse: scale.map(gf_inv),
        }
    })
}

fn full_whitening(sector: u8) -> [u8; FULL_WORD] {
    let mut rng = Xorshift32::new(0x5452_4E30 + u32::from(sector));
    core::array::from_fn(|_| rng.next_byte())
}

/// Extend a whitened core without changing any of its bits. Only the
/// available prefix of the returned suffix is transmitted.
pub(crate) fn extra_parity(sector: u8, core: &[u8]) -> [u8; TURN_EXTRA] {
    let masks = full_whitening(sector);
    let ext = extension();
    let data: [u8; TURN_DATA] =
        core::array::from_fn(|i| gf_mul(core[i] ^ masks[i], ext.inverse[i]));
    let full = ReedSolomon::new(FULL_PARITY).encode(&data);
    core::array::from_fn(|i| full[TURN_WORD + i] ^ masks[TURN_WORD + i])
}

/// Fountain id of the first of the [`TURN_ATOMS`] atoms the turn lane of `sector` carries in
/// `frame`: `2³¹ + 16 · frame + 4 · sector`.
#[must_use]
pub fn turn_first_id(frame: u16, sector: u8) -> u32 {
    TURN_ID_BASE
        + u32::from(frame) * (SECTORS * TURN_ATOMS) as u32
        + u32::from(sector) * TURN_ATOMS as u32
}

/// The check of a turn lane: CRC-32C over the stream tag, the frame (big-endian), the sector and
/// the atoms, so a turn lane read under the wrong field lane, frame or stream is refused.
#[must_use]
pub fn turn_check(header: LaneHeader, sector: u8, atoms: &[u8]) -> u32 {
    let mut bytes = Vec::with_capacity(4 + atoms.len());
    bytes.push(header.tag);
    bytes.extend_from_slice(&header.frame.to_be_bytes());
    bytes.push(sector);
    bytes.extend_from_slice(atoms);
    crc32c(&bytes)
}

/// The data of a turn lane: the atoms followed by their [`turn_check`] (big-endian).
///
/// # Panics
/// Panics when `atoms` is not [`TURN_ATOMS`] atoms long.
#[must_use]
pub fn turn_data(header: LaneHeader, sector: u8, atoms: &[u8]) -> Vec<u8> {
    assert_eq!(atoms.len(), TURN_ATOMS * ATOM_LEN, "turn atoms length");
    let mut data = atoms.to_vec();
    data.extend_from_slice(&turn_check(header, sector, atoms).to_be_bytes());
    data
}

/// The atoms of turn lane data whose check matches `header` and `sector`.
#[must_use]
pub fn turn_packet(header: LaneHeader, sector: u8, data: &[u8]) -> Option<AtomPacket> {
    if data.len() != TURN_DATA || usize::from(sector) >= SECTORS {
        return None;
    }
    let (atoms, check) = data.split_at(TURN_ATOMS * ATOM_LEN);
    if turn_check(header, sector, atoms).to_be_bytes() != check {
        return None;
    }
    Some(AtomPacket {
        beacon: None,
        header,
        first_id: turn_first_id(header.frame, sector),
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

/// The whitening sequence of the turn lane of `sector`: one byte per codeword byte from a
/// [`Xorshift32`] seeded `0x5452_4E30 + sector` ("TRN0" … "TRN3").
#[must_use]
pub fn turn_whitening(sector: u8) -> Vec<u8> {
    full_whitening(sector)[..TURN_WORD].to_vec()
}

/// Encodes turn lane data into the transmitted (whitened) codeword.
///
/// # Panics
/// Panics when `data` is not exactly [`TURN_DATA`] bytes.
#[must_use]
pub fn encode_turn_lane(sector: u8, data: &[u8]) -> Vec<u8> {
    assert_eq!(data.len(), TURN_DATA, "turn data length mismatch");
    let mut word = ReedSolomon::new(TURN_PARITY).encode(data);
    for (byte, mask) in word.iter_mut().zip(full_whitening(sector)) {
        *byte ^= mask;
    }
    word
}

/// Decodes a transmitted turn codeword, returning its data and how many byte positions the
/// Reed–Solomon decoder rewrote. The check is not verified here (see [`turn_packet`]).
///
/// # Errors
/// Returns [`RsError`] when the word is uncorrectable.
pub fn decode_turn_lane_counted(
    sector: u8,
    transmitted: &[u8],
    erasures: &[usize],
) -> Result<(Vec<u8>, usize), RsError> {
    if transmitted.len() != TURN_WORD {
        return Err(RsError::InvalidShape);
    }
    let mut word: Vec<u8> = transmitted
        .iter()
        .zip(full_whitening(sector))
        .map(|(byte, mask)| byte ^ mask)
        .collect();
    let corrected = ReedSolomon::new(TURN_PARITY).decode(&mut word, erasures)?;
    word.truncate(TURN_DATA);
    Ok((word, corrected))
}

/// The turn position carrier `index` of a transmitted turn codeword shows.
#[must_use]
pub fn carrier_position(word: &[u8], index: usize) -> u8 {
    let byte = word[index / 4];
    turn_position(byte >> (6 - 2 * (index % 4)) & 3)
}

// ---- reading ------------------------------------------------------------------------------------

/// Half the side, in canvas units, of the square a petal template is tabulated over.
const TEMPLATE_HALF: f64 = 9.0;
/// Template table step in canvas units.
const TEMPLATE_STEP: f64 = 0.25;
/// Template table side in steps.
const TEMPLATE_SIDE: usize = 73;
/// Gaussian blurs (σ in canvas units) the turn reader fits.
pub const TURN_BLURS: [f64; 6] = [1.0, 1.4, 1.9, 2.5, 3.2, 4.0];
/// From this fitted blur on (3.2 units), the camera cannot resolve the turns and the reader stops.
const BLUR_LIMIT: usize = 4;
/// The window of a carrier is sampled every canvas unit over ±`GRID_HALF` units in its own frame.
const GRID_HALF: i32 = 6;
/// Window side in samples.
const GRID_SIDE: usize = 13;
/// Samples of one carrier window, in row order.
type Window = [f64; GRID_SIDE * GRID_SIDE];
/// σ in canvas units of the Gaussian that weights the window.
const WINDOW_SIGMA: f64 = 3.6;
/// σ in canvas units of the Gaussian that follows a carrier's centroid.
const CENTROID_SIGMA: f64 = 2.6;
/// Lit petals within this distance of a carrier are modelled as its neighbours.
const NEIGHBOUR_DISTANCE: f64 = 19.0;
/// A neighbour's template is subtracted within this distance of its centre. Radially adjacent cell
/// centres are 11 units apart and the window grid is integral, so a whole number here would put grid
/// points exactly on the boundary, where the last bit of a platform's `sin` and `cos` decides.
const NEIGHBOUR_REACH: f64 = 9.5;
/// The warp and the blur are fitted on every this-many-th carrier.
const SAMPLE_STEP: usize = 17;

/// A petal blurred by a Gaussian, tabulated in its own frame: `along` its outward direction and
/// `across` it, every [`TEMPLATE_STEP`] units over ±[`TEMPLATE_HALF`].
struct Template {
    table: Vec<f64>,
}

impl Template {
    /// The coverage of every table cell by the unturned petal (4 × 4 samples per cell), blurred
    /// by a Gaussian of `sigma` canvas units truncated at `3σ` (rows, then columns; taps outside
    /// the table count as zero, and the kernel is normalised by its full sum).
    fn new(sigma: f64) -> Self {
        let side = TEMPLATE_SIDE;
        let mut cover = vec![0.0f64; side * side];
        for j in 0..side {
            for i in 0..side {
                let along = -TEMPLATE_HALF + i as f64 * TEMPLATE_STEP;
                let across = -TEMPLATE_HALF + j as f64 * TEMPLATE_STEP;
                let mut hits = 0u32;
                for sj in 0..4 {
                    for si in 0..4 {
                        let da = (f64::from(si) - 1.5) * TEMPLATE_STEP / 4.0;
                        let dc = (f64::from(sj) - 1.5) * TEMPLATE_STEP / 4.0;
                        if petal_lit(along + da, across + dc, 0.0) {
                            hits += 1;
                        }
                    }
                }
                cover[j * side + i] = f64::from(hits) / 16.0;
            }
        }
        let radius = (3.0 * sigma / TEMPLATE_STEP).ceil() as i64;
        let kernel: Vec<f64> = (-radius..=radius)
            .map(|k| (-(k as f64 * TEMPLATE_STEP).powi(2) / (2.0 * sigma * sigma)).exp())
            .collect();
        let norm: f64 = kernel.iter().sum();
        let blur = |source: &[f64], rows: bool| -> Vec<f64> {
            let mut out = vec![0.0f64; side * side];
            for j in 0..side {
                for i in 0..side {
                    let mut sum = 0.0;
                    for (t, w) in kernel.iter().enumerate() {
                        let k = t as i64 - radius;
                        let (ii, jj) = if rows {
                            (i as i64 + k, j as i64)
                        } else {
                            (i as i64, j as i64 + k)
                        };
                        if ii >= 0 && jj >= 0 && (ii as usize) < side && (jj as usize) < side {
                            sum += w * source[jj as usize * side + ii as usize];
                        }
                    }
                    out[j * side + i] = sum / norm;
                }
            }
            out
        };
        Self {
            table: blur(&blur(&cover, true), false),
        }
    }

    /// The template at a point of the petal's own frame (bilinear; zero outside the table).
    fn at(&self, along: f64, across: f64) -> f64 {
        let x = (along + TEMPLATE_HALF) / TEMPLATE_STEP;
        let y = (across + TEMPLATE_HALF) / TEMPLATE_STEP;
        let last = (TEMPLATE_SIDE - 1) as f64;
        if !(x >= 0.0 && y >= 0.0 && x < last && y < last) {
            return 0.0;
        }
        let (i, j) = (x as usize, y as usize);
        let (fx, fy) = (x - i as f64, y - j as f64);
        let t = &self.table;
        let row = j * TEMPLATE_SIDE + i;
        let top = t[row] * (1.0 - fx) + t[row + 1] * fx;
        let bottom = t[row + TEMPLATE_SIDE] * (1.0 - fx) + t[row + TEMPLATE_SIDE + 1] * fx;
        top * (1.0 - fy) + bottom * fy
    }
}

/// The turn reader's blurred petal template for blur `blur` (an index into [`TURN_BLURS`]) at a
/// point of the unturned petal's own frame (`along` its axis, `across` it): what conformance tests
/// compare an SDK's tables with.
///
/// # Panics
/// Panics when `blur` is not an index into [`TURN_BLURS`].
#[must_use]
pub fn turn_template(blur: usize, along: f64, across: f64) -> f64 {
    tables().blurs[blur].template.at(along, across)
}

/// One window sample point: along, across, weight.
type GridPoint = (f64, f64, f64);

/// On-grid models can be copied into a neighbour fit. Interleaving their weighted kernels
/// lets the four correlations share a window traversal while each retains its summation order.
struct TurnFilters {
    template: Template,
    models: [Window; TURN_POSITIONS],
    kernels: [[f64; TURN_POSITIONS]; GRID_SIDE * GRID_SIDE],
}

/// The window grid, along the outward direction fastest, and the filters for each blur.
struct Tables {
    grid: Vec<GridPoint>,
    blurs: Vec<TurnFilters>,
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut grid = Vec::new();
        for b in -GRID_HALF..=GRID_HALF {
            for a in -GRID_HALF..=GRID_HALF {
                let (a, b) = (f64::from(a), f64::from(b));
                let weight = (-(a * a + b * b) / (2.0 * WINDOW_SIGMA * WINDOW_SIGMA)).exp();
                grid.push((a, b, weight));
            }
        }
        let blurs = TURN_BLURS
            .iter()
            .map(|&sigma| {
                let template = Template::new(sigma);
                let models: [Window; TURN_POSITIONS] = core::array::from_fn(|k| {
                    let (sin, cos) = turn_angle(k as u8).sin_cos();
                    core::array::from_fn(|i| {
                        let (a, b, _) = grid[i];
                        template.at(a * cos + b * sin, -a * sin + b * cos)
                    })
                });
                let kernels =
                    core::array::from_fn(|i| core::array::from_fn(|k| grid[i].2 * models[k][i]));
                TurnFilters {
                    template,
                    models,
                    kernels,
                }
            })
            .collect();
        Tables { grid, blurs }
    })
}

/// A field cell near another one: its index, and its centre and outward direction in the other
/// cell's outward frame.
#[derive(Clone, Copy)]
struct Near {
    cell: u16,
    along: f64,
    across: f64,
    angle: f64,
}

/// The cells within [`NEIGHBOUR_DISTANCE`] of every field cell (itself excluded), in index order.
/// Bands are 11 units apart, so only the two bands on either side can hold them.
fn neighbours() -> &'static Vec<Vec<Near>> {
    static TABLE: OnceLock<Vec<Vec<Near>>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let centres: Vec<(f64, f64)> = (0..FIELD_CELLS).map(cell_center).collect();
        (0..FIELD_CELLS)
            .map(|cell| {
                let (x, y) = centres[cell];
                let angle = cell_angle(cell);
                let (sin, cos) = angle.sin_cos();
                let (band, _) = cell_band_slot(cell);
                let first = BAND_OFFSETS[band.saturating_sub(2)];
                let last = BAND_OFFSETS[(band + 3).min(BAND_COUNT)];
                (first..last)
                    .filter(|&other| other != cell)
                    .filter_map(|other| {
                        let (dx, dy) = (centres[other].0 - x, centres[other].1 - y);
                        (dx * dx + dy * dy <= NEIGHBOUR_DISTANCE * NEIGHBOUR_DISTANCE).then(|| {
                            Near {
                                cell: other as u16,
                                along: dx * cos + dy * sin,
                                across: -dx * sin + dy * cos,
                                angle: cell_angle(other) - angle,
                            }
                        })
                    })
                    .collect()
            })
            .collect()
    })
}

/// Samples the image on the window grid of the petal at `cell`, centred `shift` canvas units off
/// the cell centre, in the petal's outward frame (grid rows across, columns along). Within a window
/// the pose is taken as affine: with `o` the image point of the centre and `u`, `v` the image steps
/// of one unit along and across, grid point `(a, b)` is sampled at `(o + b·v) + a·u`.
fn sample_window(image: &Luma, pose: &Pose, cell: usize, shift: (f64, f64), out: &mut [f64]) {
    let (x, y) = cell_center(cell);
    let (x, y) = (x + shift.0, y + shift.1);
    let (sin, cos) = cell_angle(cell).sin_cos();
    let origin = pose.apply(x, y);
    let along = pose.apply(x + cos, y + sin);
    let across = pose.apply(x - sin, y + cos);
    let u = (along.0 - origin.0, along.1 - origin.1);
    let v = (across.0 - origin.0, across.1 - origin.1);
    let mut index = 0;
    for b in -GRID_HALF..=GRID_HALF {
        let b = f64::from(b);
        let (row_x, row_y) = (origin.0 + b * v.0, origin.1 + b * v.1);
        for a in -GRID_HALF..=GRID_HALF {
            let a = f64::from(a);
            out[index] = image.sample(row_x + a * u.0, row_y + a * u.1);
            index += 1;
        }
    }
}

/// Rescales a window so that its 10th percentile (of 169 samples, the 17th smallest) becomes 0 and
/// its 98th (the 166th smallest) 1 (a span below one grey level counts as one), clamped to
/// −0.2 … 1.2.
fn normalise(window: &mut Window) {
    let mut sorted = *window;
    let n = sorted.len();
    let (low, high) = (n / 10, n * 98 / 100);
    let (_, top, _) = sorted.select_nth_unstable_by(high, f64::total_cmp);
    let top = *top;
    let (_, bottom, _) = sorted[..high].select_nth_unstable_by(low, f64::total_cmp);
    let bottom = *bottom;
    let span = (top - bottom).max(1.0);
    for value in window.iter_mut() {
        *value = ((*value - bottom) / span).clamp(-0.2, 1.2);
    }
}

/// The centroid (along, across) of the light of a [`normalise`]d window: every sample weighs its
/// level (clamped to 0 … 1) times a Gaussian of σ [`CENTROID_SIGMA`] that starts at the window
/// centre and follows the centroid three times; the Gaussian is its along factor times its across
/// factor.
fn centroid(window: &[f64]) -> (f64, f64) {
    let (mut ea, mut eb) = (0.0, 0.0);
    let mut along = [0.0f64; GRID_SIDE];
    let mut across = [0.0f64; GRID_SIDE];
    let k = 2.0 * CENTROID_SIGMA * CENTROID_SIGMA;
    for _ in 0..3 {
        for (i, (ga, gb)) in along.iter_mut().zip(across.iter_mut()).enumerate() {
            let t = f64::from(i as i32 - GRID_HALF);
            *ga = (-(t - ea) * (t - ea) / k).exp();
            *gb = (-(t - eb) * (t - eb) / k).exp();
        }
        let (mut sum, mut sa, mut sb) = (0.0, 0.0, 0.0);
        for (j, row) in window.as_chunks::<GRID_SIDE>().0.iter().enumerate() {
            let b = f64::from(j as i32 - GRID_HALF);
            for (i, &level) in row.iter().enumerate() {
                let a = f64::from(i as i32 - GRID_HALF);
                let w = level.clamp(0.0, 1.0) * along[i] * across[j];
                sum += w;
                sa += w * a;
                sb += w * b;
            }
        }
        if sum <= 0.0 {
            break;
        }
        ea = sa / sum;
        eb = sb / sum;
    }
    (ea, eb)
}

/// The ten cubic monomials of a canvas point, centred on the canvas and scaled by 384.
fn monomials(x: f64, y: f64) -> [f64; 10] {
    let (x, y) = ((x - 512.0) / 384.0, (y - 512.0) / 384.0);
    [
        1.0,
        x,
        y,
        x * x,
        x * y,
        y * y,
        x * x * x,
        x * x * y,
        x * y * y,
        y * y * y,
    ]
}

/// The least-squares cubic through `values` at `points`: normal equations (summed point by point)
/// with 10⁻⁶ added to the diagonal, solved by Gauss–Jordan elimination with partial pivoting.
fn fit_cubic(points: &[(f64, f64)], values: &[f64]) -> [f64; 10] {
    let mut a = [[0.0f64; 11]; 10];
    for (&(x, y), &value) in points.iter().zip(values) {
        let f = monomials(x, y);
        for r in 0..10 {
            for c in 0..10 {
                a[r][c] += f[r] * f[c];
            }
            a[r][10] += f[r] * value;
        }
    }
    for (r, row) in a.iter_mut().enumerate() {
        row[r] += 1e-6;
    }
    for col in 0..10 {
        let mut pivot = col;
        for r in col + 1..10 {
            if a[r][col].abs() > a[pivot][col].abs() {
                pivot = r;
            }
        }
        a.swap(col, pivot);
        let p = a[col][col];
        if p.abs() < 1e-12 {
            continue;
        }
        for value in &mut a[col][col..] {
            *value /= p;
        }
        let pivot_row = a[col];
        for (r, row) in a.iter_mut().enumerate() {
            if r != col {
                let f = row[col];
                for (value, &pivot_value) in row[col..].iter_mut().zip(&pivot_row[col..]) {
                    *value -= f * pivot_value;
                }
            }
        }
    }
    core::array::from_fn(|r| a[r][10])
}

fn eval_cubic(coefficients: &[f64; 10], x: f64, y: f64) -> f64 {
    monomials(x, y)
        .iter()
        .zip(coefficients)
        .map(|(m, c)| m * c)
        .sum()
}

/// Adds `sign ×` the template of the neighbour `near`, turned by `turn`, to a window, at the grid
/// points within [`NEIGHBOUR_REACH`] of the neighbour's centre.
fn add_neighbour(window: &mut [f64], template: &Template, near: &Near, turn: f64, sign: f64) {
    let (sin, cos) = (near.angle + turn).sin_cos();
    let reach2 = NEIGHBOUR_REACH * NEIGHBOUR_REACH;
    // only the grid rows and columns within reach of the neighbour's centre
    let span = |centre: f64| {
        let low = (centre - NEIGHBOUR_REACH).ceil().max(-f64::from(GRID_HALF));
        let high = (centre + NEIGHBOUR_REACH).floor().min(f64::from(GRID_HALF));
        (low as i32, high as i32)
    };
    let (a0, a1) = span(near.along);
    let (b0, b1) = span(near.across);
    for b in b0..=b1 {
        let ub = f64::from(b) - near.across;
        let row = (b + GRID_HALF) as usize * GRID_SIDE;
        for a in a0..=a1 {
            let ua = f64::from(a) - near.along;
            if ua * ua + ub * ub > reach2 {
                continue;
            }
            window[row + (a + GRID_HALF) as usize] +=
                sign * template.at(ua * cos + ub * sin, -ua * sin + ub * cos);
        }
    }
}

/// The best turn position for a window and how far its score leads the runner-up's (ties: the
/// lower position).
fn decide(window: &Window, filters: &TurnFilters) -> (u8, f64) {
    pick_turn(turn_scores(window, filters))
}

fn turn_scores(window: &Window, filters: &TurnFilters) -> [f64; TURN_POSITIONS] {
    let mut scores = [-0.0; TURN_POSITIONS];
    for (&x, kernel) in window.iter().zip(&filters.kernels) {
        for (score, &weight) in scores.iter_mut().zip(kernel) {
            *score += x * weight;
        }
    }
    scores
}

fn pick_turn(scores: [f64; TURN_POSITIONS]) -> (u8, f64) {
    let mut best = 0;
    for k in 1..TURN_POSITIONS {
        if scores[k] > scores[best] {
            best = k;
        }
    }
    let runner_up = (0..TURN_POSITIONS)
        .filter(|&k| k != best)
        .map(|k| scores[k])
        .fold(f64::NEG_INFINITY, f64::max);
    (best as u8, scores[best] - runner_up)
}

/// What the turn reader decided for one capture.
struct Reading {
    headers: [Option<LaneHeader>; SECTORS],
    ranges: [Option<core::ops::Range<usize>>; SECTORS],
    carriers: Vec<usize>,
    decided: Vec<(u8, f64)>,
    initial: Vec<[f64; TURN_POSITIONS]>,
    scores: Vec<[f64; TURN_POSITIONS]>,
    fitted: usize,
}

/// Decides the turn of every carrier of the sectors `frame` decoded, when a sector that `need`
/// names has carriers; with `limit`, not when the fitted blur reaches [`BLUR_LIMIT`].
///
/// 1. The lit petals of the decoded sectors come from their field lanes, and the carriers of each
///    from [`carriers`].
/// 2. The pose's smooth error: for every carrier in steps of [`SAMPLE_STEP`], the window is
///    sampled at its cell centre and [`normalise`]d, and its [`centroid`] turned into a canvas
///    offset; a cubic fitted to the offsets over the canvas moves every carrier's window, which is
///    then sampled and normalised.
/// 3. The blur: for every carrier in steps of [`SAMPLE_STEP`], the model of the petal at its best
///    turn plus its lit neighbours (within [`NEIGHBOUR_DISTANCE`]) at theirs (each decided on its
///    own window, unturned when it carries nothing) is correlated with the window, weighted by the
///    window Gaussian; the blur with the largest sum fits best.
/// 4. The turns: with the next wider blur's kernels, every carrier takes the best turn of its own
///    window, then, carrier by carrier in order, the best turn of its window with its lit
///    neighbours' templates at their latest turns subtracted.
fn decide_turns(
    image: &Luma,
    frame: &DecodedFrame,
    need: [bool; SECTORS],
    limit: bool,
) -> Option<Reading> {
    // the lit petals of every sector that decoded
    let mut lit = vec![false; FIELD_CELLS];
    let mut headers: [Option<LaneHeader>; SECTORS] = [None; SECTORS];
    for (sector, field) in frame.fields.iter().enumerate() {
        let Some(field) = field else {
            continue;
        };
        let [tag, high, low, ..] = field.data[..] else {
            continue;
        };
        headers[sector] = Some(LaneHeader {
            tag,
            frame: u16::from_be_bytes([high, low]),
        });
        let word = encode_lane(Lane::Field(sector as u8), &field.data);
        for (bit, &cell) in sector_cells(sector)[..FIELD_WORD * 8].iter().enumerate() {
            lit[cell] = word[bit / 8] >> (7 - bit % 8) & 1 == 1;
        }
    }
    // the carriers of every decoded sector, sector by sector in carrier order
    let mut carrier_cells: Vec<usize> = Vec::new();
    let mut ranges: [Option<core::ops::Range<usize>>; SECTORS] = Default::default();
    for sector in 0..SECTORS {
        if headers[sector].is_none() {
            continue;
        }
        if let Some(cells) = physical_carriers(&lit, sector) {
            let start = carrier_cells.len();
            carrier_cells.extend(cells);
            ranges[sector] = Some(start..carrier_cells.len());
        }
    }
    if (0..SECTORS).all(|s| !need[s] || ranges[s].is_none()) {
        return None;
    }
    let tables = tables();
    // the pose's smooth error, from the centroids of a sample of the carriers
    let centres: Vec<(f64, f64)> = carrier_cells.iter().map(|&c| cell_center(c)).collect();
    let mut sampled = Vec::new();
    let mut offsets_x = Vec::new();
    let mut offsets_y = Vec::new();
    let mut scratch = [0.0; GRID_SIDE * GRID_SIDE];
    for index in (0..carrier_cells.len()).step_by(SAMPLE_STEP) {
        let cell = carrier_cells[index];
        sample_window(image, &frame.pose, cell, (0.0, 0.0), &mut scratch);
        normalise(&mut scratch);
        let (a, b) = centroid(&scratch);
        let (sin, cos) = cell_angle(cell).sin_cos();
        sampled.push(centres[index]);
        offsets_x.push(a * cos - b * sin);
        offsets_y.push(a * sin + b * cos);
    }
    let fit_x = fit_cubic(&sampled, &offsets_x);
    let fit_y = fit_cubic(&sampled, &offsets_y);
    // The blur fit needs only its sampled carriers and their lit neighbours. Defer the other
    // windows until the fitted blur shows that the camera can resolve turns.
    let windows = vec![OnceCell::<Window>::new(); carrier_cells.len()];
    let window_of = |index: usize| {
        windows[index].get_or_init(|| {
            let (x, y) = centres[index];
            let shift = (eval_cubic(&fit_x, x, y), eval_cubic(&fit_y, x, y));
            let mut window = [0.0; GRID_SIDE * GRID_SIDE];
            sample_window(image, &frame.pose, carrier_cells[index], shift, &mut window);
            normalise(&mut window);
            window
        })
    };
    let mut carrier_of = vec![u32::MAX; FIELD_CELLS];
    for (index, &cell) in carrier_cells.iter().enumerate() {
        carrier_of[cell] = index as u32;
    }
    // the blur under which a sample of the carriers, each at its best turn with its lit neighbours
    // at theirs, explains the windows best
    let mut fitted = 0;
    let mut best_score = f64::NEG_INFINITY;
    let mut turns = vec![None; carrier_cells.len()];
    for (index, filters) in tables.blurs.iter().enumerate() {
        turns.fill(None);
        let mut turn_of = |carrier: usize| {
            *turns[carrier].get_or_insert_with(|| decide(window_of(carrier), filters).0)
        };
        let mut score = 0.0;
        for i in (0..carrier_cells.len()).step_by(SAMPLE_STEP) {
            let mut model = filters.models[usize::from(turn_of(i))];
            for near in &neighbours()[carrier_cells[i]] {
                let other = usize::from(near.cell);
                if !lit[other] {
                    continue;
                }
                let turn = match carrier_of[other] {
                    u32::MAX => 0.0,
                    j => turn_angle(turn_of(j as usize)),
                };
                add_neighbour(&mut model, &filters.template, near, turn, 1.0);
            }
            let (mut cross, mut mm, mut xx) = (0.0, 0.0, 0.0);
            for ((&x, &m), &(_, _, w)) in window_of(i).iter().zip(&model).zip(&tables.grid) {
                cross += w * x * m;
                mm += w * m * m;
                xx += w * x * x;
            }
            score += cross / (mm * xx).sqrt().max(1e-9);
        }
        if score > best_score {
            best_score = score;
            fitted = index;
        }
    }
    if limit && fitted >= BLUR_LIMIT {
        return None;
    }
    // the turns, decided with the next wider blur
    let blur = (fitted + 1).min(TURN_BLURS.len() - 1);
    let filters = &tables.blurs[blur];
    // Keep the uncorrected scores for a stronger spill estimate. Both
    // correlations use the same kernel. Neither needs a second image pass.
    let initial: Vec<_> = (0..carrier_cells.len())
        .map(|i| turn_scores(window_of(i), filters))
        .collect();
    let mut decided: Vec<_> = initial.iter().copied().map(pick_turn).collect();
    let mut scores = Vec::with_capacity(carrier_cells.len());
    for (index, &cell) in carrier_cells.iter().enumerate() {
        scratch.copy_from_slice(window_of(index));
        for near in &neighbours()[cell] {
            let other = usize::from(near.cell);
            if !lit[other] {
                continue;
            }
            let turn = match carrier_of[other] {
                u32::MAX => 0.0,
                j => turn_angle(decided[j as usize].0),
            };
            add_neighbour(&mut scratch, &filters.template, near, turn, -1.0);
        }
        let values = turn_scores(&scratch, filters);
        decided[index] = pick_turn(values);
        scores.push(values);
    }
    Some(Reading {
        headers,
        ranges,
        carriers: carrier_cells,
        decided,
        initial,
        scores,
        fitted,
    })
}

/// Reads the turn lanes of the sectors `frame` decoded from `image`, except those in `skip`.
///
/// The carriers of every decoded sector are decided (so that each carrier's neighbours are
/// modelled at their own turns), but only the lanes of the sectors not in `skip` are decoded, and
/// none when the image is too blurred to show turns. A lane passes when its Reed–Solomon codeword
/// decodes with confidence-ranked erasures (a byte's confidence is the
/// smallest lead of its four carriers' turns), into data whose [`turn_check`] matches its sector's
/// field lane header. Failed sectors can reuse the same correlations to
/// compensate for directional bias and stronger neighbour spill. Returns
/// the lane data (atoms and check) per sector.
#[must_use]
pub fn read_turns(
    image: &Luma,
    frame: &DecodedFrame,
    skip: [bool; SECTORS],
) -> [Option<LaneResult>; SECTORS] {
    let mut results: [Option<LaneResult>; SECTORS] = Default::default();
    let Some(mut reading) = decide_turns(image, frame, skip.map(|s| !s), true) else {
        return results;
    };
    for sector in 0..SECTORS {
        let (Some(range), Some(header)) = (&reading.ranges[sector], reading.headers[sector]) else {
            continue;
        };
        if skip[sector] {
            continue;
        }
        let mut word = vec![0u8; range.len() / 4];
        let mut confidence = vec![f64::MAX; word.len()];
        for (j, &(position, margin)) in reading.decided[range.clone()].iter().enumerate() {
            word[j / 4] |= turn_label(position) << (6 - 2 * (j % 4));
            let c = &mut confidence[j / 4];
            *c = c.min(margin);
        }
        let sector_id = sector as u8;
        let cells = &reading.carriers[range.clone()];
        let scores = &reading.scores[range.clone()];
        results[sector] = decode_turn_word(sector_id, header, &word, &confidence)
            .or_else(|| recover_centered(sector_id, header, cells, scores, false))
            .or_else(|| {
                let initial = &mut reading.initial[range.clone()];
                recover_spill(sector_id, header, cells, scores, initial)
            });
    }
    results
}

/// The turns a reader decided for a capture, for diagnostics.
#[derive(Debug, Clone, PartialEq)]
pub struct ObservedTurns {
    /// The blur (Gaussian σ in canvas units) that fits the carriers best.
    pub blur: f64,
    /// Every carrier of the decoded sectors: its cell, the turn position decided for it, and how
    /// far that position's score led the runner-up's.
    pub carriers: Vec<(usize, u8, f64)>,
}

/// What [`read_turns`] decides for every carrier of the sectors `frame` decoded, before any
/// Reed–Solomon correction and whatever the blur; `None` when no decoded sector has carriers.
#[must_use]
pub fn observed_turns(image: &Luma, frame: &DecodedFrame) -> Option<ObservedTurns> {
    let reading = decide_turns(image, frame, [true; SECTORS], false)?;
    Some(ObservedTurns {
        blur: TURN_BLURS[reading.fitted],
        carriers: reading
            .carriers
            .iter()
            .zip(&reading.decided)
            .map(|(&cell, &(position, margin))| (cell, position, margin))
            .collect(),
    })
}

/// Tries Reed–Solomon with 0, 2, 5, 7 and 11 of the least confident bytes erased (ties keep byte
/// order) on the core. If needed, include supplementary parity and retry
/// using the effective parity count. Both paths require the same CRC.
fn decode_turn_word(
    sector: u8,
    header: LaneHeader,
    word: &[u8],
    confidence: &[f64],
) -> Option<LaneResult> {
    let core = crate::rs::retry_erasures(
        &word[..TURN_WORD],
        &confidence[..TURN_WORD],
        TURN_PARITY,
        |trial, positions| {
            let (data, corrected) = decode_turn_lane_counted(sector, trial, positions).ok()?;
            turn_packet(header, sector, &data)?;
            Some(LaneResult {
                data,
                corrected,
                erasures: positions.len(),
            })
        },
    );
    if core.is_some() || word.len() == TURN_WORD {
        return core;
    }
    let p = word.len() - TURN_DATA;
    decode_extension(
        sector,
        header,
        word,
        confidence,
        &[0, p / 8, p / 4, p / 3, p / 2],
    )
}

/// On soft captures the nominal neighbour template can underestimate
/// light spill. Correlation is linear, so the difference of the two scores
/// already measures the subtracted light. Extrapolate by another 7/8 of
/// that amount, calibrated on simulated blur and motion. Reuse the initial
/// scores as scratch only after all other reads of this sector failed.
fn recover_spill(
    sector: u8,
    header: LaneHeader,
    cells: &[usize],
    scores: &[[f64; TURN_POSITIONS]],
    initial: &mut [[f64; TURN_POSITIONS]],
) -> Option<LaneResult> {
    for (before, after) in initial.iter_mut().zip(scores) {
        for (old, &new) in before.iter_mut().zip(after) {
            *old = 1.875 * new - 0.875 * *old;
        }
    }
    recover_centered(sector, header, cells, initial, true)
}

/// Suppress orientation bias from directional blur. Over short arcs a
/// camera tends to favour the same turns, whereas whitening spreads the
/// data across all four positions. Retain the original decisions for
/// diagnostics and never resample pixels or alter the neighbour fit.
fn recover_centered(
    sector: u8,
    header: LaneHeader,
    cells: &[usize],
    scores: &[[f64; TURN_POSITIONS]],
    stronger_spill: bool,
) -> Option<LaneResult> {
    let mut sums = [[0.0; TURN_POSITIONS]; 4];
    let mut counts = [0_u16; 4];
    let mut bins = [0_u8; FULL_WORD * 4];
    for (i, (&cell, row)) in cells.iter().zip(scores).enumerate() {
        let (band, slot) = cell_band_slot(cell);
        // Four equal arcs per sector. Integer arithmetic keeps the half-slot
        // phase on odd bands and puts boundary cells in the following arc.
        let bin = ((2 * slot + band % 2) * 8 / usize::from(BAND_SLOTS[band])) % 4;
        bins[i] = bin as u8;
        counts[bin] += 1;
        for (sum, &score) in sums[bin].iter_mut().zip(row) {
            *sum += score;
        }
    }
    for (row, count) in sums.iter_mut().zip(counts) {
        for x in row {
            *x /= f64::from(count.max(1));
        }
    }
    let mut word = [0_u8; FULL_WORD];
    let mut confidence = [f64::MAX; FULL_WORD];
    let (mut sum, mut squared) = (0.0, 0.0);
    for (i, row) in scores.iter().enumerate() {
        let mean = &sums[usize::from(bins[i])];
        let (position, margin) = pick_turn(core::array::from_fn(|k| row[k] - mean[k]));
        sum += margin;
        squared += margin * margin;
        word[i / 4] |= turn_label(position) << (6 - 2 * (i % 4));
        confidence[i / 4] = confidence[i / 4].min(margin);
    }
    let n = cells.len() / 4;
    let p = n - TURN_DATA;
    let schedule = [0, p / 4, p / 2];
    let counts = if stronger_spill {
        // Require a broad response, not just a few very strong carriers.
        // The squared mean lead must reach 3/4 of the mean squared lead.
        if !(sum > 0.0 && 4.0 * sum * sum >= 3.0 * cells.len() as f64 * squared) {
            return None;
        }
        &schedule[1..2]
    } else {
        &schedule[..]
    };
    decode_extension(sector, header, &word[..n], &confidence[..n], counts)
}

fn decode_extension(
    sector: u8,
    header: LaneHeader,
    word: &[u8],
    confidence: &[f64],
    counts: &[usize],
) -> Option<LaneResult> {
    // Only failed core reads pay for the larger code. Missing parity is
    // always erased, never treated as an observed zero or ranked by confidence.
    let ext = extension();
    let mut observed = full_whitening(sector);
    for (i, &byte) in word.iter().enumerate() {
        observed[i] ^= byte;
        if i < TURN_WORD {
            observed[i] = gf_mul(observed[i], ext.inverse[i]);
        }
    }
    let n = word.len();
    let missing = FULL_WORD - n;
    let mut erasures: Vec<_> = (n..FULL_WORD).collect();
    crate::rs::retry_counts(&observed[..n], confidence, counts, |trial, positions| {
        let mut full = [0; FULL_WORD];
        full[..n].copy_from_slice(trial);
        erasures.truncate(missing);
        erasures.extend_from_slice(positions);
        let corrected = ReedSolomon::new(FULL_PARITY)
            .decode(&mut full, &erasures)
            .ok()?;
        let data = full[..TURN_DATA]
            .iter()
            .zip(&ext.scale)
            .map(|(&b, &d)| gf_mul(b, d))
            .collect::<Vec<_>>();
        turn_packet(header, sector, &data)?;
        Some(LaneResult {
            data,
            corrected: corrected.saturating_sub(missing),
            erasures: positions.len(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lanes::{FIELD_DATA, FrameCells};
    use crate::layout::{PETAL_HALF_LENGTH, PETAL_RADIUS};

    fn atoms(seed: u8) -> Vec<u8> {
        (0..(TURN_ATOMS * ATOM_LEN) as u8)
            .map(|b| b.wrapping_mul(29) ^ seed)
            .collect()
    }

    #[test]
    fn lane_sizes_are_consistent() {
        assert_eq!((TURN_WORD, TURN_DATA), (90, 68));
        assert_eq!(turn_first_id(0, 0), 1 << 31);
        assert_eq!(turn_first_id(1, 3), (1 << 31) + 16 + 12);
        assert_eq!(turn_first_id(u16::MAX, 3) + 3, (1 << 31) + 16 * 65_535 + 15);
        // the base schedule stays far below the turn ids however long a stream runs
        assert!(
            crate::stream::first_atom_id(u16::MAX) + (crate::lanes::ATOMS_PER_FRAME as u32)
                < TURN_ID_BASE
        );
    }

    #[test]
    fn gray_labels_differ_in_one_bit_between_neighbouring_turns() {
        for position in 0..TURN_POSITIONS as u8 {
            assert_eq!(turn_position(turn_label(position)), position);
            let next = (position + 1) % TURN_POSITIONS as u8;
            assert_eq!((turn_label(position) ^ turn_label(next)).count_ones(), 1);
        }
        assert!((turn_angle(2) - core::f64::consts::FRAC_PI_2).abs() < 1e-12);
    }

    #[test]
    fn carrier_orders_shuffle_each_sectors_codeword_cells() {
        for sector in 0..SECTORS {
            let mut order = carrier_order(sector).to_vec();
            assert_ne!(order, sector_cells(sector)[..FIELD_WORD * 8]);
            order.sort_unstable();
            let mut cells = sector_cells(sector)[..FIELD_WORD * 8].to_vec();
            cells.sort_unstable();
            assert_eq!(order, cells);
        }
        // the four shuffles differ
        assert_ne!(
            carrier_order(0)
                .iter()
                .map(|&c| sector_cells(0).iter().position(|&x| x == c))
                .collect::<Vec<_>>(),
            carrier_order(1)
                .iter()
                .map(|&c| sector_cells(1).iter().position(|&x| x == c))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_sector_with_too_few_lit_petals_carries_nothing() {
        let mut petals = vec![false; FIELD_CELLS];
        for &cell in &carrier_order(2)[..TURN_CARRIERS - 1] {
            petals[cell] = true;
        }
        assert!(carriers(&petals, 2).is_none());
        petals[carrier_order(2)[TURN_CARRIERS + 7]] = true;
        let chosen = carriers(&petals, 2).expect("enough lit petals");
        assert_eq!(chosen.len(), TURN_CARRIERS);
        assert_eq!(
            chosen[TURN_CARRIERS - 1],
            carrier_order(2)[TURN_CARRIERS + 7]
        );
    }

    #[test]
    fn spare_petals_carry_only_whole_parity_bytes() {
        let mut petals = [false; FIELD_CELLS];
        for (i, &cell) in carrier_order(1).iter().enumerate() {
            petals[cell] = true;
            let physical = physical_carriers(&petals, 1);
            if i + 1 < TURN_CARRIERS {
                assert!(physical.is_none());
            } else {
                let n = ((i + 1) / 4).min(FULL_WORD) * 4;
                assert_eq!(physical.unwrap(), &carrier_order(1)[..n]);
            }
        }
        // Independently computed from the GF(256) generator polynomials.
        let core = encode_turn_lane(0, &(0..TURN_DATA as u8).collect::<Vec<_>>());
        assert_eq!(
            extra_parity(0, &core),
            [
                0x61, 0xd4, 0x02, 0x01, 0x69, 0x91, 0x27, 0x4b, 0xc7, 0x6b, 0xd5, 0x5e, 0x77, 0xe0,
                0xb1, 0x17,
            ]
        );
    }

    #[test]
    fn centered_turns_cancel_bias_without_relaxing_the_header_check() {
        let header = LaneHeader { tag: 7, frame: 77 };
        let data = turn_data(header, 2, &atoms(11));
        let mut word = encode_turn_lane(2, &data);
        word.extend(extra_parity(2, &word));
        for n in [TURN_WORD, TURN_WORD + 7, FULL_WORD] {
            let cells = &carrier_order(2)[..4 * n];
            let scores: Vec<_> = cells
                .iter()
                .enumerate()
                .map(|(i, &cell)| {
                    let (band, slot) = cell_band_slot(cell);
                    let bin = ((2 * slot + band % 2) * 8 / usize::from(BAND_SLOTS[band])) % 4;
                    let mut row = [0.0; TURN_POSITIONS];
                    row[bin] = 1.5;
                    row[usize::from(carrier_position(&word, i))] += 1.0;
                    assert_eq!(usize::from(pick_turn(row).0), bin);
                    row
                })
                .collect();
            let got = recover_centered(2, header, cells, &scores, false).unwrap();
            assert_eq!(got.data, data);
            assert_eq!((got.corrected, got.erasures), (0, 0));
            assert!(
                recover_centered(
                    2,
                    LaneHeader {
                        frame: 78,
                        ..header
                    },
                    cells,
                    &scores,
                    false
                )
                .is_none()
            );
        }
    }

    #[test]
    fn stronger_spill_uses_one_ranked_attempt_and_checks_frame() {
        let header = LaneHeader { tag: 9, frame: 500 };
        let data = turn_data(header, 1, &atoms(17));
        let mut word = encode_turn_lane(1, &data);
        word.extend(extra_parity(1, &word));
        for n in [TURN_WORD, TURN_WORD + 7, FULL_WORD] {
            let cells = &carrier_order(1)[..4 * n];
            // A neighbour favours the wrong orientation even after the
            // first subtraction. Another 7/8 subtraction removes it.
            let scores = |spill| {
                (0..cells.len())
                    .map(|i| {
                        let correct = usize::from(carrier_position(&word, i));
                        let mut row = [0.0; TURN_POSITIONS];
                        row[correct] = 1.0;
                        row[correct ^ 1] = spill;
                        row
                    })
                    .collect::<Vec<_>>()
            };
            let after = scores(1.75);
            assert!(recover_centered(1, header, cells, &after, false).is_none());
            let got = recover_spill(1, header, cells, &after, &mut scores(3.75)).unwrap();
            assert_eq!(got.data, data);
            assert_eq!(got.erasures, (n - TURN_DATA) / 4);
            let wrong = LaneHeader {
                frame: 501,
                ..header
            };
            assert!(recover_spill(1, wrong, cells, &after, &mut scores(3.75)).is_none());
            let flat = vec![[1.0; TURN_POSITIONS]; cells.len()];
            assert!(recover_centered(1, header, cells, &flat, true).is_none());
            // A few unusually bright petals must not qualify the extra
            // attempt, even when their labels would pass RS and CRC.
            let mut uneven = scores(0.0);
            uneven[0][usize::from(carrier_position(&word, 0))] += 24.0;
            assert!(recover_centered(1, header, cells, &uneven, false).is_some());
            assert!(recover_centered(1, header, cells, &uneven, true).is_none());
        }
    }

    #[test]
    fn every_puncturing_recovers_up_to_its_error_bound_and_checks_identity() {
        let header = LaneHeader {
            tag: 71,
            frame: 65535,
        };
        for sector in 0..SECTORS as u8 {
            let data = turn_data(header, sector, &atoms(sector));
            let mut full = encode_turn_lane(sector, &data);
            full.extend(extra_parity(sector, &full));
            let mask = full_whitening(sector);
            let mut scaled: Vec<_> = full.iter().zip(mask).map(|(&x, y)| x ^ y).collect();
            for (x, &m) in scaled.iter_mut().zip(&extension().inverse) {
                *x = gf_mul(*x, m);
            }
            assert_eq!(
                scaled,
                ReedSolomon::new(FULL_PARITY).encode(&scaled[..TURN_DATA])
            );
            for r in 0..=TURN_EXTRA {
                let mut word = full[..TURN_WORD + r].to_vec();
                let errors = (TURN_PARITY + r) / 2;
                for x in &mut word[40..40 + errors] {
                    *x ^= 0x5a;
                }
                let confidence = vec![1.0; word.len()];
                let got =
                    decode_turn_word(sector, header, &word, &confidence).expect("at the bound");
                assert_eq!(got.data, data);
                assert_eq!((got.corrected, got.erasures), (errors, 0));
                assert!(
                    decode_turn_word(
                        sector,
                        LaneHeader { frame: 0, ..header },
                        &word,
                        &confidence
                    )
                    .is_none()
                );
            }
        }
    }

    #[test]
    fn extension_counts_only_observed_erasures_and_cannot_spoil_a_good_core() {
        let header = LaneHeader { tag: 5, frame: 7 };
        let data = turn_data(header, 0, &atoms(1));
        let mut word = encode_turn_lane(0, &data);
        word.extend(&extra_parity(0, &word)[..10]);
        let mut damaged = word.clone();
        // With ten extra symbols, 14 errors and four located erasures
        // exhaust the 32-symbol budget. Six unsent bytes are punctures.
        for x in &mut damaged[30..48] {
            *x ^= 0x87;
        }
        let mut conf = vec![1.0; word.len()];
        conf[30..34].fill(0.0);
        let got = decode_turn_word(0, header, &damaged, &conf).unwrap();
        assert_eq!(got.data, data);
        assert_eq!((got.corrected, got.erasures), (18, 4));
        word[TURN_WORD..].fill(0);
        assert_eq!(
            decode_turn_word(0, header, &word, &conf).unwrap().corrected,
            0
        );
    }

    #[test]
    fn turn_lanes_roundtrip_and_bind_their_header() {
        let header = LaneHeader { tag: 7, frame: 300 };
        let data = turn_data(header, 1, &atoms(3));
        let word = encode_turn_lane(1, &data);
        assert_eq!(word.len(), TURN_WORD);
        let (decoded, corrected) = decode_turn_lane_counted(1, &word, &[]).unwrap();
        assert_eq!((decoded.clone(), corrected), (data.clone(), 0));
        let packet = turn_packet(header, 1, &decoded).expect("check matches");
        assert_eq!(packet.first_id, turn_first_id(300, 1));
        assert_eq!(packet.atoms.len(), TURN_ATOMS);
        assert_eq!(packet.atoms[2][..], atoms(3)[32..48]);
        // another frame, tag or sector does not match the check
        assert!(turn_packet(LaneHeader { tag: 7, frame: 301 }, 1, &decoded).is_none());
        assert!(turn_packet(LaneHeader { tag: 8, frame: 300 }, 1, &decoded).is_none());
        assert!(turn_packet(header, 2, &decoded).is_none());
        // a codeword whitened for another sector does not decode
        assert!(decode_turn_lane_counted(0, &word, &[]).is_err());
    }

    #[test]
    fn carriers_show_the_codeword_two_bits_at_a_time() {
        let fields: Vec<Vec<u8>> = (0..SECTORS as u8)
            .map(|s| {
                let data: Vec<u8> = (0..FIELD_DATA as u8)
                    .map(|b| b.wrapping_mul(13) ^ s)
                    .collect();
                encode_lane(Lane::Field(s), &data)
            })
            .collect();
        let mut cells = FrameCells::from_words(
            &[0; crate::lanes::D_WORD],
            [&fields[0], &fields[1], &fields[2], &fields[3]],
        );
        assert!(cells.turns.iter().all(|&t| t == 0));
        let words: Vec<Vec<u8>> = (0..SECTORS as u8)
            .map(|s| encode_turn_lane(s, &turn_data(LaneHeader { tag: 1, frame: 2 }, s, &atoms(s))))
            .collect();
        cells.set_turns([&words[0], &words[1], &words[2], &words[3]]);
        for (sector, word) in words.iter().enumerate() {
            assert_eq!(cells.turn_word(sector).map(Vec::from).as_ref(), Some(word));
            let chosen = carriers(&cells.petals, sector).unwrap();
            for (j, &cell) in chosen.iter().enumerate() {
                assert_eq!(cells.turns[cell], carrier_position(word, j));
            }
        }
        // dark petals and lit petals beyond the carriers stay unturned
        let carried: usize = (0..SECTORS)
            .map(|s| {
                physical_carriers(&cells.petals, s)
                    .unwrap()
                    .iter()
                    .filter(|&&c| cells.turns[c] != 0)
                    .count()
            })
            .sum();
        let turned = cells.turns.iter().filter(|&&t| t != 0).count();
        assert_eq!(turned, carried);
        assert!(turned > SECTORS * TURN_CARRIERS * 6 / 10);
    }

    #[test]
    fn a_turned_petal_stays_out_of_its_neighbours_sampling_discs() {
        // the nearest petal centres (radially adjacent cells) are 11 units apart; a petal reaches its
        // half-length from its centre whichever way it is turned
        let mut nearest = f64::MAX;
        for list in neighbours() {
            for near in list {
                nearest = nearest.min(near.along.hypot(near.across));
            }
        }
        assert!((nearest - 11.0).abs() < 1e-9, "{nearest}");
        assert!(
            nearest > f64::from(PETAL_HALF_LENGTH + PETAL_RADIUS),
            "{nearest}"
        );
    }

    fn stream() -> crate::stream::StreamEncoder {
        let mut rng = Xorshift32::new(5);
        let data: Vec<u8> = (0..6_000).map(|_| rng.next_byte()).collect();
        crate::stream::StreamEncoder::new(&data, 2).unwrap()
    }

    fn rendered(cells: &FrameCells) -> crate::image::Rgb {
        crate::render::render(
            cells,
            &crate::render::RenderOptions {
                size: 768,
                supersample: 2,
                ..crate::render::RenderOptions::default()
            },
        )
    }

    #[test]
    fn a_clean_render_reads_every_turn_lane_and_skips_what_it_is_told() {
        let encoder = stream();
        let truth = encoder.lane_data(6);
        let image = rendered(&encoder.cells(6)).to_luma();
        let options = crate::decode::DecodeOptions::default();
        let decoded = crate::decode::decode(&image, &options).expect("decodes");
        assert_eq!(decoded.letters(), "D0123");
        let turns = read_turns(&image, &decoded, [false; SECTORS]);
        for (sector, result) in turns.iter().enumerate() {
            let result = result
                .as_ref()
                .unwrap_or_else(|| panic!("turn lane {sector}"));
            assert_eq!(result.data, truth.turns[sector]);
            assert_eq!(result.corrected, 0);
        }
        let turns = read_turns(&image, &decoded, [true, false, true, true]);
        assert_eq!(
            turns.iter().map(Option::is_some).collect::<Vec<_>>(),
            [false, true, false, false]
        );
        // a sector whose field lane did not decode has no turn lane
        let mut partial = decoded.clone();
        partial.fields[2] = None;
        let turns = read_turns(&image, &partial, [false; SECTORS]);
        assert!(turns[2].is_none() && turns[3].is_some());
    }

    #[test]
    fn a_modern_camera_reads_the_turn_lanes() {
        let encoder = stream();
        let truth = encoder.lane_data(9);
        let source = rendered(&encoder.cells(9));
        let options = crate::decode::DecodeOptions::default();
        for (seed, rotation) in [(1u64, 17.0), (2, 205.0)] {
            let config = crate::sim::fit_to_frame(
                &crate::sim::CaptureConfig {
                    rotation_deg: rotation,
                    tilt_x_deg: 8.0,
                    seed,
                    ..crate::sim::CaptureConfig::modern()
                },
                4.0,
            );
            let image = crate::sim::capture(&source, &config);
            let decoded = crate::decode::decode(&image, &options).expect("decodes");
            let turns = read_turns(&image, &decoded, [false; SECTORS]);
            for (sector, (turn, field)) in turns.iter().zip(&decoded.fields).enumerate() {
                if field.is_some() {
                    assert_eq!(
                        turn.as_ref().map(|r| &r.data),
                        Some(&truth.turns[sector]),
                        "seed {seed} sector {sector}"
                    );
                }
            }
        }
    }

    #[test]
    fn unturned_petals_never_pass_for_a_turn_lane() {
        let encoder = stream();
        let mut cells = encoder.cells(3);
        cells.turns = [0; FIELD_CELLS];
        let image = rendered(&cells).to_luma();
        let decoded = crate::decode::decode(&image, &crate::decode::DecodeOptions::default())
            .expect("the field lanes read without turns");
        assert_eq!(decoded.letters(), "D0123");
        assert!(
            read_turns(&image, &decoded, [false; SECTORS])
                .iter()
                .all(Option::is_none)
        );
    }

    #[test]
    fn templates_hold_a_unit_petal_and_kernels_tell_the_turns_apart() {
        let tables = tables();
        let sharp = &tables.blurs[0].template;
        assert!(sharp.at(0.0, 0.0) > 0.99);
        assert!(sharp.at(0.0, 6.0) < 0.05 && sharp.at(8.5, 0.0) < 0.01);
        assert!(sharp.at(4.5, 0.0) > sharp.at(0.0, 3.4));
        for filters in &tables.blurs {
            for k in 0..TURN_POSITIONS {
                // a window showing exactly the petal at turn k picks turn k
                let kernel = filters.kernels.map(|weights| weights[k]);
                let (position, margin) = decide(&kernel, filters);
                assert_eq!(usize::from(position), k);
                assert!(margin > 0.0);
            }
        }
    }

    #[test]
    fn interleaved_turn_scores_match_four_scalar_correlations() {
        let tables = tables();
        let mut rng = Xorshift32::new(0x7065_7461);
        let noisy = core::array::from_fn(|_| f64::from(rng.next_byte()) / 180.0 - 0.2);
        for filters in &tables.blurs {
            // Compare the decision and the exact confidence used for Reed–Solomon erasures,
            // including the four-way tie of an empty window.
            for window in [&noisy, &[0.0; GRID_SIDE * GRID_SIDE]] {
                let scores: [f64; TURN_POSITIONS] = core::array::from_fn(|k| {
                    let (sin, cos) = turn_angle(k as u8).sin_cos();
                    tables
                        .grid
                        .iter()
                        .zip(window)
                        .map(|(&(a, b, w), &x)| {
                            let t = filters.template.at(a * cos + b * sin, -a * sin + b * cos);
                            x * (w * t)
                        })
                        .sum()
                });
                let mut order = [0, 1, 2, 3];
                order.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]));
                let (position, margin) = decide(window, filters);
                assert_eq!(usize::from(position), order[0]);
                assert_eq!(
                    margin.to_bits(),
                    (scores[order[0]] - scores[order[1]]).to_bits()
                );
            }
        }
    }

    #[test]
    fn window_normalisation_matches_sorted_percentiles() {
        let mut rng = Xorshift32::new(41);
        for mut window in [
            [77.0; GRID_SIDE * GRID_SIDE],
            core::array::from_fn(|_| f64::from(rng.next_byte()) / 2.0),
        ] {
            let mut sorted = window;
            sorted.sort_by(f64::total_cmp);
            let (bottom, top) = (sorted[16], sorted[165]);
            let expected =
                window.map(|v| ((v - bottom) / (top - bottom).max(1.0)).clamp(-0.2, 1.2));
            normalise(&mut window);
            assert_eq!(window.map(f64::to_bits), expected.map(f64::to_bits));
        }
    }
}
