//! From a camera luma plane to lane data.
//!
//! The decoder locates the corner finders (four, or three with the fourth
//! inferred), derives a pose for each orientation hypothesis, ranks the
//! orientations by how well the ring gates line up,
//! then reads the dots and the petal field. Every petal is one bit: its level,
//! normalised by the finder levels, is compared with a threshold computed for its
//! codeword and colour class (the petals inside the `天` are lighter than the pink
//! ones). Bytes the decoder is unsure about become Reed–Solomon erasures.
//!
//! When some field lanes do not decode, the pose is searched for radial lens
//! distortion: a cheap camera's barrel distortion moves the petals by a third of
//! their pitch at the edge of a 480p frame, while the finders that fix the
//! homography sit far outside the field.
//!
//! A camera can capture a recovery card several times. [`field_evidence`] keeps
//! what one capture shows of the petal field, and [`merge_fields`] reads the
//! field lanes from the average of several captures of one shown frame, which
//! recovers lanes that noise, display banding or hand shake cost each capture
//! alone.

use std::sync::OnceLock;

use crate::geometry::Pose;
use crate::image::Luma;
use crate::lanes::{D_WORD, FIELD_WORD, FrameCells, Lane, decode_lane_counted};
use crate::layout::{
    BAND_COUNT, BAND_OFFSETS, DOT_RADIUS, FIELD_CELLS, FINDER_CENTERS, PETAL_RADIUS, RING_COUNT,
    RINGS, SECTORS, TOTAL_SLOTS, cell_band_slot, cell_center, cell_light, sector_cells,
    slot_center, split_slot,
};
use crate::locate::{Finder, FinderSet, candidates, follow};
use crate::stream::{AtomPacket, Beacon, DLane, StreamAssembler, parse_atom_lane, parse_d_lane};

/// Distortion steps tried, relative to the starting pose, when a plain pose leaves field lanes
/// unread; the best is then refined by ±[`DISTORTION_REFINE`].
const DISTORTION_STEPS: [f64; 6] = [-0.03, -0.06, -0.09, -0.12, -0.16, 0.03];
/// Final refinement step of the distortion search.
const DISTORTION_REFINE: f64 = 0.015;
/// A colour class with fewer cells in a codeword than this takes the codeword's threshold.
const CLASS_MIN_CELLS: usize = 16;

/// Decoder tuning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeOptions {
    /// Also try horizontally mirrored images (front-camera previews).
    pub try_mirrored: bool,
    /// Largest image (in pixels) the decoder accepts; larger frames should be
    /// downscaled by the caller. Bounds memory and work on hostile input.
    pub max_pixels: usize,
}

impl Default for DecodeOptions {
    fn default() -> Self {
        Self {
            try_mirrored: true,
            max_pixels: 12_000_000,
        }
    }
}

/// A lane that passed its Reed–Solomon check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneResult {
    /// Lane data bytes (header and atoms, or the beacon).
    pub data: Vec<u8>,
    /// Byte positions rewritten by error and erasure correction. For a
    /// binary glyph solve this counts the distinct bytes changed from
    /// the optical predictions, with zero byte erasures.
    pub corrected: usize,
    /// Bytes that were passed to the decoder as erasures.
    pub erasures: usize,
}

/// Everything read from one camera frame.
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedFrame {
    /// Canvas-to-pixel pose that was used.
    pub pose: Pose,
    /// Orientation: how many quarter turns the code is rotated.
    pub rotation: u8,
    /// Whether the image was mirrored.
    pub mirrored: bool,
    /// Lane `D` result.
    pub d: Option<LaneResult>,
    /// Field lane results, sector 0 first.
    pub fields: [Option<LaneResult>; SECTORS],
    /// The corner finder that was hidden (by a finger, a glare or the edge of the
    /// frame) and inferred from the other three, as its canonical index: 0 top-left,
    /// 1 top-right, 2 bottom-right, 3 bottom-left of the upright code.
    pub inferred_corner: Option<u8>,
}

impl DecodedFrame {
    /// Number of lanes that decoded.
    #[must_use]
    pub fn lanes_ok(&self) -> usize {
        usize::from(self.d.is_some()) + self.fields.iter().filter(|f| f.is_some()).count()
    }

    /// The result of `lane`, when it decoded.
    #[must_use]
    pub fn lane(&self, lane: Lane) -> Option<&LaneResult> {
        match lane {
            Lane::D => self.d.as_ref(),
            Lane::Field(sector) => self.fields[usize::from(sector)].as_ref(),
        }
    }

    /// The lanes that decoded, as letters: `D` and the sector digits `0`–`3`.
    #[must_use]
    pub fn letters(&self) -> String {
        Lane::ALL
            .into_iter()
            .filter(|&lane| self.lane(lane).is_some())
            .map(Lane::letter)
            .collect()
    }

    /// What lane `D` carried, when it decoded.
    #[must_use]
    pub fn d_lane(&self) -> Option<DLane> {
        self.d.as_ref().and_then(|lane| parse_d_lane(&lane.data))
    }

    /// First checked beacon, preferring the rings when both copies are readable.
    #[must_use]
    pub fn beacon(&self) -> Option<Beacon> {
        if let Some(DLane::Beacon(beacon)) = self.d_lane() {
            return Some(beacon);
        }
        self.field_packets().find_map(|packet| packet.beacon)
    }

    fn field_packets(&self) -> impl Iterator<Item = AtomPacket> + '_ {
        Lane::FIELDS
            .into_iter()
            .filter_map(|lane| parse_atom_lane(lane, &self.lane(lane)?.data))
    }

    fn packets(&self) -> (Option<Beacon>, Vec<AtomPacket>) {
        let mut packets = Vec::with_capacity(self.lanes_ok());
        packets.extend(self.field_packets());
        let ring = match self.d_lane() {
            Some(DLane::Beacon(beacon)) => Some(beacon),
            Some(DLane::Atoms(packet)) => {
                packets.push(packet);
                None
            }
            None => None,
        };
        (ring, packets)
    }

    /// Atom packets from every lane that decoded.
    #[must_use]
    pub fn atom_packets(&self) -> Vec<AtomPacket> {
        self.packets().1
    }

    /// Offers everything this frame carries to `assembler`.
    /// Returns false if a checked identity was declined. In that case
    /// the capture's turn and kana atoms must also be skipped.
    pub fn feed(&self, assembler: &mut StreamAssembler) -> bool {
        let (ring, packets) = self.packets();
        assembler.push_packets(ring, &packets)
    }
}

/// Why a frame could not be decoded at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    /// The image is empty, smaller than 48 pixels on a side, or larger than
    /// [`DecodeOptions::max_pixels`].
    UnsupportedImage,
    /// No set of corner finders (four, or three forming a corner) was found.
    NoFinders,
    /// Finders were found but no orientation produced a readable lane.
    NoOrientation,
}

impl core::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::UnsupportedImage => f.write_str("petal image has an unsupported size"),
            Self::NoFinders => f.write_str("petal finders not found"),
            Self::NoOrientation => f.write_str("no petal orientation produced a readable lane"),
        }
    }
}

impl std::error::Error for DecodeError {}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Reference {
    lit: [f64; 4],
    dark: [f64; 4],
}

impl Reference {
    /// Bilinear interpolation over the canvas of the four corner estimates.
    fn at(&self, x: f64, y: f64) -> (f64, f64) {
        let (u, v) = ((x / 1024.0).clamp(0.0, 1.0), (y / 1024.0).clamp(0.0, 1.0));
        let mix = |c: &[f64; 4]| {
            let top = c[0] * (1.0 - u) + c[1] * u;
            let bottom = c[3] * (1.0 - u) + c[2] * u;
            top * (1.0 - v) + bottom * v
        };
        (mix(&self.lit), mix(&self.dark))
    }
}

fn dot_samples(image: &Luma, pose: &Pose, x: f64, y: f64, spread: f64) -> f64 {
    let mut sum = 0.0;
    for (dx, dy) in [
        (0.0, 0.0),
        (spread, 0.0),
        (-spread, 0.0),
        (0.0, spread),
        (0.0, -spread),
    ] {
        let (px, py) = pose.apply(x + dx, y + dy);
        sum += image.sample(px, py);
    }
    sum / 5.0
}

/// Light and dark levels at the four corners: the solid blossom core, and the
/// black canvas 100 units inward of it. An `inferred` corner (canonical index)
/// was not seen, so its levels are extrapolated from the other three by the
/// parallelogram rule and kept within their range.
fn reference_levels(image: &Luma, pose: &Pose, inferred: Option<usize>) -> Option<Reference> {
    let mut lit = [0.0; 4];
    let mut dark = [0.0; 4];
    for (i, &(cx, cy)) in FINDER_CENTERS.iter().enumerate() {
        if inferred == Some(i) {
            continue;
        }
        let (cx, cy) = (f64::from(cx), f64::from(cy));
        // the blossom is solid out to radius 24 around its centre
        let (px, py) = pose.apply(cx, cy);
        let mut sum = image.sample(px, py);
        for k in 0..8 {
            let angle = core::f64::consts::TAU * f64::from(k) / 8.0;
            let (px, py) = pose.apply(cx + 20.0 * angle.cos(), cy + 20.0 * angle.sin());
            sum += image.sample(px, py);
        }
        lit[i] = sum / 9.0;
        let (sx, sy) = (
            if cx < 512.0 { 1.0 } else { -1.0 },
            if cy < 512.0 { 1.0 } else { -1.0 },
        );
        let a = dot_samples(image, pose, cx + sx * 100.0, cy, 5.0);
        let b = dot_samples(image, pose, cx, cy + sy * 100.0, 5.0);
        dark[i] = f64::midpoint(a, b);
        // also refuses NaN levels, which only a non-finite pose can produce
        if !(lit[i] - dark[i]).is_finite() || lit[i] - dark[i] < 12.0 {
            return None;
        }
    }
    if let Some(m) = inferred {
        let (n1, opposite, n2) = ((m + 1) % 4, (m + 2) % 4, (m + 3) % 4);
        let extrapolate = |v: &[f64; 4]| {
            let low = v[n1].min(v[opposite]).min(v[n2]);
            let high = v[n1].max(v[opposite]).max(v[n2]);
            (v[n1] + v[n2] - v[opposite]).clamp(low, high)
        };
        lit[m] = extrapolate(&lit);
        dark[m] = extrapolate(&dark);
        // uneven light can push the two estimates past each other; an inferred corner
        // needs the same contrast as a seen one
        if lit[m] - dark[m] < 12.0 {
            return None;
        }
    }
    Some(Reference { lit, dark })
}

fn canonical_points() -> &'static [(f64, f64); 4] {
    static POINTS: OnceLock<[(f64, f64); 4]> = OnceLock::new();
    POINTS.get_or_init(|| FINDER_CENTERS.map(|(x, y)| (f64::from(x), f64::from(y))))
}

/// The pose with lens distortion `distortion` through the four finder centres `dst` (image
/// pixels, in canonical corner order).
fn fit_pose(image: &Luma, dst: &[(f64, f64)], distortion: f64) -> Option<Pose> {
    Pose::fit(
        canonical_points(),
        dst,
        distortion,
        image.width,
        image.height,
    )
}

/// Canonical index of the corner at index `index` of a finder quad under one
/// orientation hypothesis.
fn canonical_corner(index: usize, rotation: u8, mirrored: bool) -> usize {
    let r = usize::from(rotation);
    if mirrored {
        (r + 4 - index) % 4
    } else {
        (index + 4 - r) % 4
    }
}

fn ring_points() -> &'static Vec<(f64, f64)> {
    static SLOTS: OnceLock<Vec<(f64, f64)>> = OnceLock::new();
    SLOTS.get_or_init(|| {
        (0..TOTAL_SLOTS)
            .map(|flat| {
                let (ring, slot) = split_slot(flat);
                let (x, y) = slot_center(ring, slot);
                (f64::from(x), f64::from(y))
            })
            .collect()
    })
}

/// Sample spread of a ring dot, in canvas units.
fn dot_spread() -> f64 {
    0.32 * f64::from(DOT_RADIUS)
}

/// The brightness summed over all ring slots under the pose that maps the canonical
/// corners onto `corners` (in quad order). The slots form the same set of points
/// under every quarter turn and mirror of the canvas (88, 100 and 108 are multiples
/// of four), so the value does not depend on the orientation.
fn ring_brightness(image: &Luma, corners: &[(f64, f64)]) -> Option<f64> {
    let pose = fit_pose(image, corners, 0.0)?;
    Some(
        ring_points()
            .iter()
            .map(|&(x, y)| dot_samples(image, &pose, x, y, dot_spread()))
            .sum(),
    )
}

/// Moves an inferred corner to where the three dotted rings line up best: a 13 × 13
/// search in steps of 2 % of the mean leg around the parallelogram estimate, then a
/// 9 × 9 search in steps of 0.5 % around the best point. The rings fix the geometry
/// only; the orientation is decided afterwards by the gates and the lanes.
fn refine_inferred_corner(image: &Luma, corners: &[Finder; 4], inferred: usize) -> [Finder; 4] {
    let mut points: Vec<(f64, f64)> = corners.iter().map(|f| (f.x, f.y)).collect();
    let start = points[inferred];
    let distance =
        |o: usize| ((points[o].0 - start.0).powi(2) + (points[o].1 - start.1).powi(2)).sqrt();
    let leg = f64::midpoint(distance((inferred + 1) % 4), distance((inferred + 3) % 4));
    let mut best = (f64::MIN, start);
    let mut search = |centre: (f64, f64), step: f64, reach: i32, best: &mut (f64, (f64, f64))| {
        for dy in -reach..=reach {
            for dx in -reach..=reach {
                let candidate = (
                    centre.0 + f64::from(dx) * step,
                    centre.1 + f64::from(dy) * step,
                );
                points[inferred] = candidate;
                if let Some(brightness) = ring_brightness(image, &points)
                    && brightness > best.0
                {
                    *best = (brightness, candidate);
                }
            }
        }
    };
    search(start, 0.02 * leg, 6, &mut best);
    let coarse = best.1;
    search(coarse, 0.005 * leg, 4, &mut best);
    let mut refined = *corners;
    refined[inferred] = Finder {
        x: best.1.0,
        y: best.1.1,
        size: corners[inferred].size,
    };
    refined
}

fn normalised_dot(image: &Luma, pose: &Pose, reference: &Reference, flat: usize) -> f64 {
    let (x, y) = ring_points()[flat];
    let (lit, dark) = reference.at(x, y);
    (dot_samples(image, pose, x, y, dot_spread()) - dark) / (lit - dark)
}

fn dot_mean<'a>(
    image: &Luma,
    pose: &Pose,
    reference: &Reference,
    slots: impl Iterator<Item = &'a usize> + Clone,
) -> f64 {
    let count = slots.clone().count();
    slots
        .map(|&s| normalised_dot(image, pose, reference, s))
        .sum::<f64>()
        / count as f64
}

fn gate_score(image: &Luma, pose: &Pose, reference: &Reference) -> f64 {
    dot_mean(image, pose, reference, RINGS.gates.iter().flatten())
        - dot_mean(image, pose, reference, RINGS.guards.iter().flatten())
}

/// Reads lane `D` with a separate threshold for each ring's lit gates and dark guards.
fn read_dots(image: &Luma, pose: &Pose, reference: &Reference) -> ([u8; D_WORD], [f64; D_WORD]) {
    let thresholds: [_; RING_COUNT] = std::array::from_fn(|ring| {
        let lit = dot_mean(image, pose, reference, RINGS.gates[ring].iter());
        let dark = dot_mean(image, pose, reference, RINGS.guards[ring].iter());
        if lit - dark > 0.2 {
            f64::midpoint(lit, dark)
        } else {
            0.5
        }
    });
    let samples = RINGS.data.iter().map(|&slot| {
        let value = normalised_dot(image, pose, reference, slot);
        (value, thresholds[split_slot(slot).0])
    });
    read_bits(samples, &mut 0.0)
}

/// Pack samples most significant bit first. Each byte keeps its weakest bit's confidence.
/// Add margins in bit order so the pose ranking keeps the same rounding across sectors.
fn read_bits<const N: usize>(
    samples: impl ExactSizeIterator<Item = (f64, f64)>,
    margins: &mut f64,
) -> ([u8; N], [f64; N]) {
    debug_assert_eq!(samples.len(), N * 8);
    let mut word = [0; N];
    let mut confidence = [f64::MAX; N];
    for (bit, (value, threshold)) in samples.enumerate() {
        if value > threshold {
            word[bit / 8] |= 1 << (7 - bit % 8);
        }
        let margin = (value - threshold).abs();
        *margins += margin;
        confidence[bit / 8] = confidence[bit / 8].min(margin);
    }
    (word, confidence)
}

/// Lane `D` under one pose.
fn read_lane_d(image: &Luma, pose: &Pose, reference: &Reference) -> Option<LaneResult> {
    let (word, confidence) = read_dots(image, pose, reference);
    decode_with_erasures(Lane::D, &word, &confidence)
}

/// Tries Reed–Solomon with growing numbers of erasures, least confident first.
///
/// The schedule erases 0, ⅛, ¼, ⅓ and ½ of the parity bytes (integer division: lane `D`
/// 0, 1, 2, 3, 5; a field lane 0, 2, 5, 7, 11). Lane `D` has only 11 parity bytes, and a further
/// step leaves so few spare ones that it accepts wrong codewords (at 7 erasures about 0.4 % of
/// random words).
fn decode_with_erasures(lane: Lane, word: &[u8], confidence: &[f64]) -> Option<LaneResult> {
    crate::rs::retry_erasures(word, confidence, lane.parity_len(), |trial, positions| {
        let (data, corrected) = decode_lane_counted(lane, trial, positions).ok()?;
        Some(LaneResult {
            data,
            corrected,
            erasures: positions.len(),
        })
    })
}

/// The two-means threshold of a set of values: start at their mean, then move to the midpoint
/// of the means of the values above and at or below the threshold, at most eight times,
/// stopping when it moves less than 10⁻⁴ or one side is empty. Sums run in the order given.
pub(crate) fn two_means(values: &[f64]) -> f64 {
    let mut threshold = values.iter().sum::<f64>() / values.len() as f64;
    for _ in 0..8 {
        let (mut low, mut lows, mut high, mut highs) = (0.0, 0usize, 0.0, 0usize);
        for &v in values {
            if v > threshold {
                high += v;
                highs += 1;
            } else {
                low += v;
                lows += 1;
            }
        }
        if lows == 0 || highs == 0 {
            break;
        }
        let next = f64::midpoint(low / lows as f64, high / highs as f64);
        let moved = (next - threshold).abs();
        threshold = next;
        if moved < 1e-4 {
            break;
        }
    }
    threshold
}

/// Sample spread of a petal, in canvas units.
fn petal_spread() -> f64 {
    0.4 * f64::from(PETAL_RADIUS)
}

/// The level of every field cell under one pose, normalised by the finder levels.
fn field_levels(image: &Luma, pose: &Pose, reference: &Reference) -> Vec<f64> {
    (0..FIELD_CELLS)
        .map(|cell| {
            let (x, y) = cell_center(cell);
            let (lit, dark) = reference.at(x, y);
            (dot_samples(image, pose, x, y, petal_spread()) - dark) / (lit - dark)
        })
        .collect()
}

/// Field cells within this distance of a cell are its neighbourhood for the local read.
const NEIGHBOURHOOD: f64 = 32.0;
/// Cells averaged at each end of a sorted neighbourhood for its local dark and lit levels.
const NEIGHBOURHOOD_ENDS: usize = 5;

/// The larger neighbourhood includes the centre for estimating local contrast.
/// Only the immediate neighbours contribute to the estimate of light spill.
struct Neighbourhood {
    around: Vec<u16>,
    near: Vec<(u16, f64)>,
    weight: f64,
}

/// Cache both kernels in cell order. Bands are 11 units apart, so only the
/// three bands on either side can hold neighbours.
fn neighbourhoods() -> &'static [Neighbourhood] {
    static TABLE: OnceLock<Vec<Neighbourhood>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let centres: Vec<_> = (0..FIELD_CELLS).map(cell_center).collect();
        (0..FIELD_CELLS)
            .map(|cell| {
                let (x, y) = centres[cell];
                let (band, _) = cell_band_slot(cell);
                let first = BAND_OFFSETS[band.saturating_sub(3)];
                let last = BAND_OFFSETS[(band + 4).min(BAND_COUNT)];
                let mut around = Vec::with_capacity(28);
                let mut near = Vec::with_capacity(8);
                let mut weight = 0.0;
                for (other, &(ox, oy)) in centres.iter().enumerate().take(last).skip(first) {
                    let d2 = (ox - x).powi(2) + (oy - y).powi(2);
                    if d2 <= NEIGHBOURHOOD * NEIGHBOURHOOD {
                        around.push(other as u16);
                    }
                    if other != cell && d2 < 16.0 * 16.0 {
                        let w = 16.0 - d2.sqrt();
                        near.push((other as u16, w));
                        weight += w;
                    }
                }
                Neighbourhood {
                    around,
                    near,
                    weight: weight.max(1e-8),
                }
            })
            .collect()
    })
}

/// Compare the uniformity of the two clusters independently of contrast.
/// For two distinct constant levels this reaches the number of cells.
fn separation_quality(values: &[f64]) -> f64 {
    let threshold = two_means(values);
    let (mut sum, mut squared) = (0.0, 0.0);
    for &value in values {
        let delta = value - threshold;
        sum += delta.abs();
        squared += delta * delta;
    }
    sum * sum / squared.max(1e-12)
}

/// Only revisit unread sectors. Glare favours local contrast normalisation,
/// whereas blur favours subtracting estimated spill from adjacent petals.
/// Choose in signal space so there is still just one secondary RS search.
fn retry_fields(
    levels: &[f64],
    skip: [bool; SECTORS],
    results: &mut [Option<LaneResult>; SECTORS],
) {
    let mut values = Vec::new();
    let mut local = Vec::new();
    let mut sharp = Vec::new();
    for (sector, result) in results.iter_mut().enumerate() {
        if skip[sector] || result.is_some() {
            continue;
        }
        let cells = &sector_cells(sector)[..FIELD_WORD * 8];
        let table = neighbourhoods();
        local.clear();
        sharp.clear();
        for &cell in cells {
            let neighbours = &table[cell];
            values.clear();
            values.extend(neighbours.around.iter().map(|&o| levels[usize::from(o)]));
            values.sort_unstable_by(f64::total_cmp);
            let ends = NEIGHBOURHOOD_ENDS.min(values.len() / 2).max(1);
            let low = values[..ends].iter().sum::<f64>() / ends as f64;
            let high = values[values.len() - ends..].iter().sum::<f64>() / ends as f64;
            local.push((levels[cell] - low) / (high - low).max(0.05));

            let spill: f64 = neighbours
                .near
                .iter()
                .map(|&(o, w)| w * levels[usize::from(o)])
                .sum();
            sharp.push(levels[cell] - 0.6 * (spill / neighbours.weight));
        }
        let chosen = if separation_quality(&sharp) > separation_quality(&local) {
            &sharp
        } else {
            &local
        };
        let (bytes, confidence) = threshold_word(cells, chosen, &mut 0.0);
        *result = decode_with_erasures(Lane::Field(sector as u8), &bytes, &confidence);
    }
}

/// Read sectors, preserving the original separation used for pose ranking.
fn read_fields(levels: &[f64], skip: [bool; SECTORS]) -> ([Option<LaneResult>; SECTORS], f64) {
    let (mut results, separation) = read_sectors(levels, skip);
    retry_fields(levels, skip, &mut results);
    (results, separation)
}

/// One read of the field lanes from cell levels with per-codeword, per-colour thresholds.
fn read_sectors(levels: &[f64], skip: [bool; SECTORS]) -> ([Option<LaneResult>; SECTORS], f64) {
    let mut separation = 0.0;
    let mut counted = 0usize;
    let mut results: [Option<LaneResult>; SECTORS] = Default::default();
    for (sector, result) in results.iter_mut().enumerate() {
        if skip[sector] {
            continue;
        }
        let (bytes, confidence) = read_word(levels, sector, &mut separation);
        counted += FIELD_WORD * 8;
        *result = decode_with_erasures(Lane::Field(sector as u8), &bytes, &confidence);
    }
    (results, separation / counted.max(1) as f64)
}

/// The transmitted word of one sector read from cell levels, and each byte's confidence (the
/// smallest margin of its bits). Every bit's margin from its threshold is added to `margins`.
fn read_word(
    levels: &[f64],
    sector: usize,
    margins: &mut f64,
) -> ([u8; FIELD_WORD], [f64; FIELD_WORD]) {
    let cells = &sector_cells(sector)[..FIELD_WORD * 8];
    let values: [_; FIELD_WORD * 8] = std::array::from_fn(|i| levels[cells[i]]);
    threshold_word(cells, &values, margins)
}

/// Read a sector in bit order, separating the two colours as on the first pass.
fn threshold_word(
    cells: &[usize],
    values: &[f64],
    margins: &mut f64,
) -> ([u8; FIELD_WORD], [f64; FIELD_WORD]) {
    let all = two_means(values);
    // the light (`天`) and pink petals are thresholded apart: their lit levels differ
    let class = |light: bool| -> f64 {
        let members: Vec<f64> = cells
            .iter()
            .zip(values)
            .filter(|(c, _)| cell_light(**c) == light)
            .map(|(_, v)| *v)
            .collect();
        if members.len() < CLASS_MIN_CELLS {
            all
        } else {
            two_means(&members)
        }
    };
    let (light_threshold, pink_threshold) = (class(true), class(false));
    let samples = cells.iter().zip(values).map(|(&cell, &value)| {
        let threshold = if cell_light(cell) {
            light_threshold
        } else {
            pink_threshold
        };
        (value, threshold)
    });
    read_bits(samples, margins)
}

/// A read of the field under one pose.
struct FieldRead {
    pose: Pose,
    reference: Reference,
    levels: Vec<f64>,
    fields: [Option<LaneResult>; SECTORS],
    decoded: usize,
    separation: f64,
}

impl FieldRead {
    /// More lanes, then a clearer separation.
    fn better_than(&self, other: &Self) -> bool {
        (self.decoded, self.separation) > (other.decoded, other.separation)
    }
}

fn read_field_at(
    image: &Luma,
    dst: &[(f64, f64)],
    distortion: f64,
    inferred: Option<usize>,
) -> Option<FieldRead> {
    let pose = fit_pose(image, dst, distortion)?;
    let reference = reference_levels(image, &pose, inferred)?;
    let levels = field_levels(image, &pose, &reference);
    let (fields, separation) = read_sectors(&levels, [false; SECTORS]);
    Some(FieldRead {
        pose,
        reference,
        levels,
        decoded: fields.iter().filter(|f| f.is_some()).count(),
        fields,
        separation,
    })
}

impl FieldRead {
    /// Apply local correction only after the pose search has finished.
    fn finish(mut self) -> Self {
        if self.decoded < SECTORS {
            retry_fields(&self.levels, [false; SECTORS], &mut self.fields);
            self.decoded = self.fields.iter().filter(|f| f.is_some()).count();
        }
        self
    }
}

/// Reads the field through the finder centres `dst`, starting from lens distortion `start`,
/// and searches the distortion while some field lane stays unread: `start` plus each of
/// [`DISTORTION_STEPS`] in turn, then the best ±[`DISTORTION_REFINE`]. The pose that decodes the
/// most lanes wins (ties: the clearer separation); the search stops once every lane decodes.
/// Lanes the winning pose still leaves unread get one local correction pass.
fn read_field_searching(
    image: &Luma,
    dst: &[(f64, f64)],
    start: f64,
    inferred: Option<usize>,
) -> Option<FieldRead> {
    let mut best = read_field_at(image, dst, start, inferred)?;
    if best.decoded == SECTORS {
        return Some(best);
    }
    for step in DISTORTION_STEPS {
        if let Some(read) = read_field_at(image, dst, start + step, inferred)
            && read.better_than(&best)
        {
            best = read;
            if best.decoded == SECTORS {
                return Some(best);
            }
        }
    }
    let centre = best.pose.distortion;
    for k in [centre - DISTORTION_REFINE, centre + DISTORTION_REFINE] {
        if let Some(read) = read_field_at(image, dst, k, inferred)
            && read.better_than(&best)
        {
            best = read;
        }
    }
    Some(best.finish())
}

/// One orientation hypothesis: quarter turns, mirrored, and the finder centres in canonical
/// corner order.
type Hypothesis = (u8, bool, Vec<(f64, f64)>);

/// The four orientation hypotheses (and four mirrored ones).
fn hypotheses(finders: &[Finder; 4], try_mirrored: bool) -> Vec<Hypothesis> {
    let mut out = Vec::new();
    for mirrored in [false, true] {
        if mirrored && !try_mirrored {
            continue;
        }
        for rotation in 0..4usize {
            let dst: Vec<(f64, f64)> = (0..4)
                .map(|i| {
                    let q = if mirrored {
                        finders[(rotation + 4 - i) % 4]
                    } else {
                        finders[(i + rotation) % 4]
                    };
                    (q.x, q.y)
                })
                .collect();
            out.push((rotation as u8, mirrored, dst));
        }
    }
    out
}

/// Whether `image` is something the decoder may work on: at least 48 pixels on a side, within
/// [`DecodeOptions::max_pixels`], and with a buffer that matches its size.
fn is_decodable(image: &Luma, options: &DecodeOptions) -> bool {
    image.width >= 48
        && image.height >= 48
        && image.width.saturating_mul(image.height) <= options.max_pixels
        && image.data.len() == image.width * image.height
}

/// Decodes one camera frame.
///
/// Tries the finder candidates of [`candidates`] in order and returns the first
/// that reads. For each, the orientation hypotheses (four quarter turns,
/// optionally mirrored) are ranked by the ring gates; lane `D` is tried under the
/// best three whose gate score is at least 0.2, then field lanes in score order.
///
/// # Errors
/// [`DecodeError::NoFinders`] when no code is visible and
/// [`DecodeError::NoOrientation`] when no orientation yields a readable lane.
pub fn decode(image: &Luma, options: &DecodeOptions) -> Result<DecodedFrame, DecodeError> {
    if !is_decodable(image, options) {
        return Err(DecodeError::UnsupportedImage);
    }
    let mut located = false;
    for set in candidates(image) {
        located = true;
        if let Some(frame) = decode_candidate(image, options, &set) {
            return Ok(frame);
        }
    }
    Err(if located {
        DecodeError::NoOrientation
    } else {
        DecodeError::NoFinders
    })
}

/// One hypothesis: gate score, orientation, finder centres, plain pose and levels.
type Scored = (f64, u8, bool, Vec<(f64, f64)>, Pose, Reference);

fn decode_candidate(
    image: &Luma,
    options: &DecodeOptions,
    set: &FinderSet,
) -> Option<DecodedFrame> {
    let corners = set.inferred.map_or(set.corners, |index| {
        refine_inferred_corner(image, &set.corners, index)
    });
    let inferred_at = |rotation: u8, mirrored: bool| {
        set.inferred
            .map(|index| canonical_corner(index, rotation, mirrored))
    };
    let mut scored: Vec<Scored> = hypotheses(&corners, options.try_mirrored)
        .into_iter()
        .filter_map(|(rotation, mirrored, dst)| {
            let pose = fit_pose(image, &dst, 0.0)?;
            let reference = reference_levels(image, &pose, inferred_at(rotation, mirrored))?;
            let gate = gate_score(image, &pose, &reference);
            Some((gate, rotation, mirrored, dst, pose, reference))
        })
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    // 1. the ring beacon is the cheapest and strongest orientation check
    for (gate, rotation, mirrored, dst, pose, reference) in scored.iter().take(3) {
        if *gate < 0.2 {
            continue;
        }
        if let Some(d) = read_lane_d(image, pose, reference) {
            let inferred = inferred_at(*rotation, *mirrored);
            let read = read_field_searching(image, dst, 0.0, inferred);
            return Some(DecodedFrame {
                pose: read.as_ref().map_or(*pose, |r| r.pose),
                rotation: *rotation,
                mirrored: *mirrored,
                d: Some(d),
                fields: read.map_or_else(Default::default, |r| r.fields),
                inferred_corner: inferred.map(|c| c as u8),
            });
        }
    }
    // 2. fall back to the field lanes under the most promising orientations: a wrong
    //    orientation reads permuted petals, which no field codeword accepts. Strong lens
    //    distortion can hide both lane D and the field from a plain pose, so the distortion
    //    is searched under the best orientation whose gates line up even when its plain
    //    pose reads nothing.
    for (index, (gate, rotation, mirrored, dst, _, _)) in scored.iter().enumerate() {
        let inferred = inferred_at(*rotation, *mirrored);
        let Some(plain) = read_field_at(image, dst, 0.0, inferred) else {
            continue;
        };
        let confident = index == 0 && *gate >= 0.2;
        // the local read costs a sort per cell: only the best orientation gets it for free
        let read = if plain.decoded == SECTORS {
            plain
        } else if plain.decoded == 0 && !confident {
            if index == 0 { plain.finish() } else { plain }
        } else {
            read_field_searching(image, dst, 0.0, inferred).unwrap_or_else(|| plain.finish())
        };
        if read.decoded == 0 {
            continue;
        }
        return Some(DecodedFrame {
            pose: read.pose,
            rotation: *rotation,
            mirrored: *mirrored,
            d: read_lane_d(image, &read.pose, &read.reference),
            fields: read.fields,
            inferred_corner: inferred.map(|c| c as u8),
        });
    }
    None
}

/// Follows a code from the previous frame that decoded, without searching the
/// whole image for finders (the most expensive part of [`decode`]).
///
/// Each corner finder seen in the previous frame is re-found near where the
/// previous pose puts it (see [`crate::locate::follow`]); the mean movement of those
/// predicts the rest. A corner inferred in the previous frame counts as seen again
/// only when its blossom is re-found within a quarter diameter of that prediction
/// (so a thumb beside it does not count). When exactly one corner is missing it
/// is placed at the prediction and refined against the rings like an inferred
/// corner. The orientation and the lens distortion are kept from the previous frame
/// (the distortion is searched again when a field lane does not decode). Returns
/// `None` when two corners are lost or no lane decodes; the caller then runs
/// [`decode`].
#[must_use]
pub fn track(
    image: &Luma,
    previous: &DecodedFrame,
    options: &DecodeOptions,
) -> Option<DecodedFrame> {
    // a frame built by the caller may name a corner that does not exist
    if !is_decodable(image, options) || previous.inferred_corner.is_some_and(|c| c > 3) {
        return None;
    }
    let p0 = &previous.pose;
    let expected: Vec<Finder> = FINDER_CENTERS
        .iter()
        .map(|&(cx, cy)| {
            let (cx, cy) = (f64::from(cx), f64::from(cy));
            let (x, y) = p0.apply(cx, cy);
            let span =
                |a: (f64, f64), b: (f64, f64)| ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
            let size = span(p0.apply(cx - 60.0, cy), p0.apply(cx + 60.0, cy))
                .max(span(p0.apply(cx, cy - 60.0), p0.apply(cx, cy + 60.0)));
            Finder { x, y, size }
        })
        .collect();
    let short = image.width.min(image.height) as f64;
    if expected
        .iter()
        .any(|f| !(f.x.is_finite() && f.y.is_finite() && f.size.is_finite()) || f.size > short)
    {
        return None;
    }
    let previously_inferred = previous.inferred_corner.map(usize::from);
    let mut found: Vec<Option<Finder>> = expected
        .iter()
        .enumerate()
        .map(|(i, &e)| {
            if previously_inferred == Some(i) {
                None
            } else {
                follow(image, e)
            }
        })
        .collect();
    // the mean movement of the corners that were followed predicts the others
    let moved: Vec<(f64, f64)> = (0..4)
        .filter_map(|i| found[i].map(|f| (f.x - expected[i].x, f.y - expected[i].y)))
        .collect();
    if moved.len() < 3 {
        return None;
    }
    let shift = (
        moved.iter().map(|m| m.0).sum::<f64>() / moved.len() as f64,
        moved.iter().map(|m| m.1).sum::<f64>() / moved.len() as f64,
    );
    let predicted = |i: usize| Finder {
        x: expected[i].x + shift.0,
        y: expected[i].y + shift.1,
        size: expected[i].size,
    };
    // a corner that was hidden is seen again only when its blossom is found right where
    // the others say it is (a bright thumb beside it must not count)
    if let Some(m) = previously_inferred {
        let at = predicted(m);
        found[m] = follow(image, at)
            .filter(|f| ((f.x - at.x).powi(2) + (f.y - at.y).powi(2)).sqrt() <= 0.25 * at.size);
    }
    let lost: Vec<usize> = (0..4).filter(|&i| found[i].is_none()).collect();
    let inferred = match lost.as_slice() {
        [] => None,
        [m] => {
            found[*m] = Some(predicted(*m));
            Some(*m)
        }
        _ => return None,
    };
    let mut corners = [expected[0]; 4];
    for (corner, f) in corners.iter_mut().zip(&found) {
        *corner = (*f)?;
    }
    if let Some(m) = inferred {
        corners = refine_inferred_corner(image, &corners, m);
    }
    let points: Vec<(f64, f64)> = corners.iter().map(|f| (f.x, f.y)).collect();
    let read = read_field_searching(image, &points, previous.pose.distortion, inferred)?;
    let d = read_lane_d(image, &read.pose, &read.reference);
    if d.is_none() && read.decoded == 0 {
        return None;
    }
    Some(DecodedFrame {
        pose: read.pose,
        rotation: previous.rotation,
        mirrored: previous.mirrored,
        d,
        fields: read.fields,
        inferred_corner: inferred.map(|m| m as u8),
    })
}

/// Reads all lanes with a known canvas-to-pixel pose (no finder search, no distortion search).
///
/// Returns `None` when the image is unusable (see [`DecodeError::UnsupportedImage`])
/// or the finder reference levels are too weak.
///
/// Used by refinement passes and by qualification tooling with a ground-truth
/// pose. The reference levels come from all four corner finders, so a frame whose
/// corner blossom is hidden is refused here (the hidden corner has no contrast);
/// [`decode`] and [`track`] read such frames by inferring that corner.
#[must_use]
pub fn decode_at(image: &Luma, pose: Pose, options: &DecodeOptions) -> Option<DecodedFrame> {
    if !is_decodable(image, options) {
        return None;
    }
    let reference = reference_levels(image, &pose, None)?;
    let (fields, _) = read_fields(&field_levels(image, &pose, &reference), [false; SECTORS]);
    Some(DecodedFrame {
        pose,
        rotation: 0,
        mirrored: false,
        d: read_lane_d(image, &pose, &reference),
        fields,
        inferred_corner: None,
    })
}

/// Builds the cells a decoder believes it saw under `frame`'s pose, for diagnostics: every
/// codeword thresholded as the first read of [`decode`] thresholds it (no local read). The petals
/// are left unturned.
#[must_use]
pub fn observed_cells(
    image: &Luma,
    frame: &DecodedFrame,
    options: &DecodeOptions,
) -> Option<FrameCells> {
    let evidence = field_evidence(image, frame, options)?;
    let inferred = frame.inferred_corner.map(usize::from);
    let reference = reference_levels(image, &frame.pose, inferred)?;
    let (d, _) = read_dots(image, &frame.pose, &reference);
    let words: [_; SECTORS] =
        std::array::from_fn(|sector| read_word(&evidence.levels, sector, &mut 0.0).0);
    Some(FrameCells::from_words(
        &d,
        words.each_ref().map(|word| word.as_slice()),
    ))
}

/// What one capture shows of a frame's petal field: the level of every field cell sampled
/// under the capture's decoded pose and normalised by that capture's finder levels. Captures of
/// one shown frame merge with [`merge_fields`]. One evidence holds about 27 KB.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldEvidence {
    levels: Vec<f64>,
}

/// The field evidence of `image` under the pose `frame` was decoded with.
///
/// Returns `None` when the image is unusable (see [`DecodeError::UnsupportedImage`]), the frame
/// names a corner that does not exist, or the finder levels under that pose are too weak.
#[must_use]
pub fn field_evidence(
    image: &Luma,
    frame: &DecodedFrame,
    options: &DecodeOptions,
) -> Option<FieldEvidence> {
    // a frame built by the caller may name a corner that does not exist
    if !is_decodable(image, options) || frame.inferred_corner.is_some_and(|c| c > 3) {
        return None;
    }
    let inferred = frame.inferred_corner.map(usize::from);
    let reference = reference_levels(image, &frame.pose, inferred)?;
    Some(FieldEvidence {
        levels: field_levels(image, &frame.pose, &reference),
    })
}

/// The field lanes from several captures of one shown frame: the cell-by-cell mean of their
/// levels (summed in capture order, then divided by the number of captures), read as one
/// capture's levels are. Averaging cancels the sensor noise, banding and shake that differ
/// between captures; one evidence reads exactly the field lanes [`decode`] read from that
/// capture's pose. The caller checks that every evidence comes from captures of the same shown
/// frame: a lane read here names its frame in its own header. Sectors in `skip` are not read.
#[must_use]
pub fn merge_fields(
    evidence: &[FieldEvidence],
    skip: [bool; SECTORS],
) -> [Option<LaneResult>; SECTORS] {
    if evidence.is_empty() {
        return Default::default();
    }
    let mut mean = vec![0.0f64; FIELD_CELLS];
    for capture in evidence {
        for (sum, &value) in mean.iter_mut().zip(&capture.levels) {
            *sum += value;
        }
    }
    let count = evidence.len() as f64;
    for value in &mut mean {
        *value /= count;
    }
    read_fields(&mean, skip).0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Homography;
    use crate::lanes::{D_DATA, FIELD_DATA, encode_lane};
    use crate::render::{RenderOptions, render_square as render};
    use crate::stream::{LaneData, StreamEncoder};

    fn setup(frame_no: u16) -> (StreamEncoder, crate::image::Rgb) {
        let payload: Vec<u8> = (0..3000u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 11) as u8)
            .collect();
        let encoder = StreamEncoder::new(&payload, 2).unwrap();
        let rgb = render(
            &encoder.cells(frame_no),
            &RenderOptions {
                size: 768,
                supersample: 2,
                ..RenderOptions::default()
            },
        );
        (encoder, rgb)
    }

    fn assert_all_lanes(decoded: &DecodedFrame, truth: &LaneData, name: &str) {
        assert_eq!(
            decoded.d.as_ref().map(|l| &l.data),
            Some(&truth.d),
            "{name}: lane D"
        );
        for sector in 0..SECTORS {
            assert_eq!(
                decoded.fields[sector].as_ref().map(|l| &l.data),
                Some(&truth.fields[sector]),
                "{name}: field lane {sector}"
            );
        }
    }

    #[test]
    fn bit_order_ties_and_weakest_margins_are_shared_across_lanes() {
        let values = [
            2., 0., 0., 1., 0., 0., 0., 2., 0., 2., 2., 0., 0., 0., 0., 0.75,
        ];
        let mut margins = 0.5;
        let (bytes, confidence) = read_bits(values.into_iter().map(|v| (v, 1.0)), &mut margins);
        assert_eq!(bytes, [0x81, 0x60]);
        assert_eq!(confidence, [0.0, 0.25]);
        assert_eq!(margins, 14.75);
    }

    #[test]
    fn clean_render_decodes_every_lane() {
        let (encoder, rgb) = setup(5);
        let decoded = decode(&rgb.to_luma(), &DecodeOptions::default()).expect("decodes");
        assert_all_lanes(&decoded, &encoder.lane_data(5), "clean");
        assert_eq!((decoded.rotation, decoded.mirrored), (0, false));
        assert_eq!(decoded.letters(), "D0123");
        let packets = decoded.atom_packets();
        let ids: Vec<_> = packets.iter().map(|p| p.first_id).collect();
        let expected = Lane::FIELDS
            .into_iter()
            .chain([Lane::D])
            .map(|lane| crate::stream::lane_first_id(lane, 5))
            .collect::<Vec<_>>();
        assert_eq!(ids, expected);
        assert_eq!(decoded.beacon().unwrap().meta, encoder.meta());
        let mut assembler = StreamAssembler::new(Default::default());
        assert!(decoded.feed(&mut assembler));
        assert_eq!(assembler.progress().atoms_received, 20);
        assert_eq!(decoded.pose.distortion.to_bits(), 0.0f64.to_bits());
    }

    #[test]
    fn rotated_and_mirrored_renders_decode_with_the_right_orientation() {
        let (encoder, rgb) = setup(7);
        let truth = encoder.lane_data(7);
        let n = rgb.width;
        let transform = |f: &dyn Fn(usize, usize) -> (usize, usize)| {
            let mut out = rgb.clone();
            for y in 0..n {
                for x in 0..n {
                    let (sx, sy) = f(x, y);
                    out.data[(y * n + x) * 3..(y * n + x) * 3 + 3]
                        .copy_from_slice(&rgb.data[(sy * n + sx) * 3..(sy * n + sx) * 3 + 3]);
                }
            }
            out.to_luma()
        };
        let cases: [(&str, Luma, u8, bool); 4] = [
            ("rot90", transform(&|x, y| (y, n - 1 - x)), 1, false),
            (
                "rot180",
                transform(&|x, y| (n - 1 - x, n - 1 - y)),
                2,
                false,
            ),
            ("rot270", transform(&|x, y| (n - 1 - y, x)), 3, false),
            // mirrored hypotheses enumerate corners in the opposite direction, so the
            // unrotated mirror reports quarter-turn index 1
            ("mirror", transform(&|x, y| (n - 1 - x, y)), 1, true),
        ];
        for (name, image, rotation, mirrored) in cases {
            let decoded =
                decode(&image, &DecodeOptions::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(decoded.mirrored, mirrored, "{name}");
            assert_eq!(decoded.rotation, rotation, "{name} rotation");
            assert_all_lanes(&decoded, &truth, name);
        }
    }

    #[test]
    fn the_field_alone_tells_the_orientation_when_the_rings_are_gone() {
        // black out the ring band: no gates, no lane D; a wrong quarter turn reads
        // permuted petals that no field codeword accepts
        let (encoder, rgb) = setup(9);
        let n = rgb.width;
        let mut luma = rgb.to_luma();
        let scale = n as f64 / 1024.0;
        for y in 0..n {
            for x in 0..n {
                let (dx, dy) = (
                    (x as f64 + 0.5) / scale - 512.0,
                    (y as f64 + 0.5) / scale - 512.0,
                );
                let r = (dx * dx + dy * dy).sqrt();
                if (392.0..=490.0).contains(&r) {
                    luma.data[y * n + x] = 0;
                }
            }
        }
        let rotated = {
            let mut out = luma.clone();
            for y in 0..n {
                for x in 0..n {
                    out.data[y * n + x] = luma.data[(n - 1 - x) * n + y];
                }
            }
            out
        };
        let decoded = decode(&rotated, &DecodeOptions::default()).expect("decodes");
        assert!(decoded.d.is_none());
        assert_eq!(decoded.rotation, 1);
        assert_eq!(decoded.beacon().unwrap().meta, encoder.meta());
        let mut assembler = StreamAssembler::new(crate::stream::AssemblerLimits {
            max_pending_atoms: 0,
            ..Default::default()
        });
        decoded.feed(&mut assembler);
        assert_eq!(assembler.progress().meta, Some(encoder.meta()));
        assert_eq!(assembler.progress().atoms_received, 19);
        let mut mirrored = rotated.clone();
        for row in mirrored.data.chunks_exact_mut(n) {
            row.reverse();
        }
        let reflected = decode(&mirrored, &DecodeOptions::default()).expect("ringless reflection");
        assert!(reflected.mirrored && reflected.d.is_none());
        assert_eq!(reflected.beacon(), decoded.beacon());
        let truth = encoder.lane_data(9);
        for sector in 0..SECTORS {
            assert_eq!(
                decoded.fields[sector].as_ref().map(|l| &l.data),
                Some(&truth.fields[sector])
            );
        }
    }

    #[test]
    fn corrected_counts_rewritten_bytes_not_just_erasures() {
        let data: Vec<u8> = (0..FIELD_DATA as u8).collect();
        let lane = Lane::Field(1);
        let mut word = encode_lane(lane, &data);
        for position in [2, 11, 30, 77] {
            word[position] ^= 0x5A;
        }
        let confidence = vec![1.0; word.len()];
        let result = decode_with_erasures(lane, &word, &confidence).expect("four errors fit");
        assert_eq!(result.data, data);
        assert_eq!(result.erasures, 0);
        assert_eq!(result.corrected, 4);
        // with the damaged bytes flagged as least confident, they become erasures
        let mut flagged = vec![1.0; word.len()];
        for position in [2, 11, 30, 77] {
            flagged[position] = 0.0;
        }
        let result = decode_with_erasures(lane, &word, &flagged).expect("decodes");
        assert_eq!(result.data, data);
        assert!(result.corrected >= 4);
    }

    #[test]
    fn random_words_are_almost_never_accepted() {
        // Reed–Solomon with erasures can accept a word that is not a transmission. Lane D has only
        // 11 parity bytes, so its schedule stops at five erasures; a field lane has 22 and stops at
        // eleven. The counts are exact so that every SDK port, fed the same xorshift32 words and
        // byte-valued confidences (many ties, so the ranking must be stable), reproduces the
        // decoder bit for bit.
        let mut rng = crate::prng::Xorshift32::new(0x5EED);
        let trials = 40_000;
        for (lane, expected) in [(Lane::D, 3), (Lane::Field(0), 0)] {
            let len = lane.word_len();
            let mut accepted = 0;
            for _ in 0..trials {
                let word: Vec<u8> = (0..len).map(|_| rng.next_byte()).collect();
                let confidence: Vec<f64> = (0..len).map(|_| f64::from(rng.next_byte())).collect();
                accepted += usize::from(decode_with_erasures(lane, &word, &confidence).is_some());
            }
            assert_eq!(accepted, expected, "lane {lane:?} of {trials} random words");
        }
    }

    #[test]
    fn erasures_stop_at_half_the_parity() {
        // damaged bytes: `flagged` of them marked least confident, two more hidden: beyond half
        // the parity the decoder must refuse instead of risking a wrong codeword
        for (lane, flagged) in [(Lane::D, 7), (Lane::Field(2), 16)] {
            let data: Vec<u8> = (0..lane.data_len() as u8).collect();
            let word = encode_lane(lane, &data);
            let mut damaged = word.clone();
            let mut confidence = vec![1.0; word.len()];
            for position in 0..flagged {
                damaged[position] ^= 0xA5;
                confidence[position] = 0.0;
            }
            damaged[20] ^= 0x3C;
            damaged[21] ^= 0x3C;
            assert!(
                decode_with_erasures(lane, &damaged, &confidence).is_none(),
                "lane {lane:?}"
            );
            // half the parity flagged plus one hidden error stays comfortably repairable
            let mut damaged = word;
            let mut confidence = vec![1.0; damaged.len()];
            for position in 0..lane.parity_len() / 2 {
                damaged[position] ^= 0xA5;
                confidence[position] = 0.0;
            }
            damaged[24] ^= 0x3C;
            let result = decode_with_erasures(lane, &damaged, &confidence).expect("repairable");
            assert_eq!(result.data, data, "lane {lane:?}");
            assert!(result.erasures <= lane.parity_len() / 2, "lane {lane:?}");
        }
    }

    #[test]
    fn equal_confidences_are_erased_in_position_order() {
        // Ties must be broken by position or ports disagree about which bytes are erased.
        // Three damaged bytes at the front plus four hidden ones fit lane D only if exactly the
        // first three positions are erased (3 erasures + 4 errors = all 11 parity bytes).
        let data: Vec<u8> = (0..D_DATA as u8).collect();
        let mut word = encode_lane(Lane::D, &data);
        for position in (0..3).chain(20..24) {
            word[position] ^= 0x5A;
        }
        let confidence = vec![1.0; word.len()];
        let result = decode_with_erasures(Lane::D, &word, &confidence).expect("ties in order");
        assert_eq!(
            (result.data, result.erasures, result.corrected),
            (data, 3, 7)
        );
    }

    #[test]
    fn two_means_splits_two_clusters_and_survives_one() {
        let mut values = vec![0.05; 40];
        values.extend(vec![0.9; 60]);
        let t = two_means(&values);
        assert!(t > 0.3 && t < 0.6, "{t}");
        let flat = vec![0.4; 10];
        assert!((two_means(&flat) - 0.4).abs() < 1e-12);
    }

    #[test]
    fn spill_correction_recovers_blurred_sectors_and_respects_skips() {
        assert_eq!(separation_quality(&[2.0, 4.0, 4.0, 2.0]), 4.0);
        assert_eq!(separation_quality(&[2.0; 4]), 0.0);
        let data = setup(5).0.lane_data(5);
        let mut bits = vec![0.0; FIELD_CELLS];
        for (sector, lane) in Lane::FIELDS.into_iter().enumerate() {
            let word = encode_lane(lane, &data.fields[sector]);
            for (i, &cell) in sector_cells(sector)[..8 * FIELD_WORD].iter().enumerate() {
                bits[cell] = f64::from((word[i / 8] >> (7 - i % 8)) & 1);
            }
        }
        let blurred: Vec<_> = neighbourhoods()
            .iter()
            .enumerate()
            .map(|(cell, kernel)| {
                let mut spill = 0.0;
                for &(other, w) in &kernel.near {
                    assert!(cell != usize::from(other) && w > 0.0);
                    spill += w * bits[usize::from(other)];
                }
                bits[cell] + 1.3 * spill / kernel.weight
            })
            .collect();
        let (first, separation) = read_sectors(&blurred, [false; SECTORS]);
        assert!(first.iter().all(Option::is_none));
        let (recovered, initial) = read_fields(&blurred, [false; SECTORS]);
        assert_eq!(initial, separation);
        for (result, expected) in recovered.into_iter().zip(data.fields) {
            assert_eq!(result.unwrap().data, expected);
        }
        let skip = [false, true, false, false];
        assert_eq!(read_fields(&blurred, skip).0.map(|r| r.is_none()), skip);
    }

    #[test]
    fn blank_frames_report_no_finders() {
        assert_eq!(
            decode(&Luma::new(320, 240), &DecodeOptions::default()),
            Err(DecodeError::NoFinders)
        );
    }

    #[test]
    fn unusable_sizes_are_rejected_without_work() {
        let options = DecodeOptions::default();
        assert_eq!(
            decode(&Luma::new(1, 1), &options),
            Err(DecodeError::UnsupportedImage)
        );
        assert_eq!(
            decode(&Luma::new(47, 400), &options),
            Err(DecodeError::UnsupportedImage)
        );
        assert_eq!(
            decode(&Luma::new(0, 0), &options),
            Err(DecodeError::UnsupportedImage)
        );
        let small_budget = DecodeOptions {
            max_pixels: 1_000,
            ..options
        };
        assert_eq!(
            decode(&Luma::new(100, 100), &small_budget),
            Err(DecodeError::UnsupportedImage)
        );
        let broken = Luma {
            width: 100,
            height: 100,
            data: vec![0; 5],
        };
        assert_eq!(
            decode(&broken, &options),
            Err(DecodeError::UnsupportedImage)
        );
        let identity = Pose::plain(Homography::IDENTITY);
        assert!(decode_at(&Luma::new(8, 8), identity, &options).is_none());
        // a buffer that does not match the stated size must not reach the sampler
        assert!(decode_at(&broken, identity, &options).is_none());
        let (_, rgb) = setup(5);
        let decoded = decode(&rgb.to_luma(), &options).expect("decodes");
        assert!(observed_cells(&broken, &decoded, &options).is_none());
        assert!(field_evidence(&broken, &decoded, &options).is_none());
    }

    #[test]
    fn observed_cells_match_the_drawn_cells_of_a_clean_render() {
        let (encoder, rgb) = setup(3);
        let luma = rgb.to_luma();
        let options = DecodeOptions::default();
        let decoded = decode(&luma, &options).expect("decodes");
        let observed = observed_cells(&luma, &decoded, &options).expect("cells");
        let drawn = encoder.cells(3);
        assert_eq!((observed.dots, observed.petals), (drawn.dots, drawn.petals));
    }

    #[test]
    fn garbage_images_never_panic_or_decode() {
        let mut rng = crate::prng::Xorshift32::new(99);
        for (w, h) in [(64usize, 48usize), (257, 129), (320, 240), (480, 480)] {
            for style in 0..4 {
                let data: Vec<u8> = (0..w * h)
                    .map(|i| match style {
                        0 => rng.next_byte(),           // white noise
                        1 => ((i % w) * 255 / w) as u8, // gradient
                        2 => {
                            if (i / w / 8 + i % w / 8) % 2 == 0 {
                                230
                            } else {
                                20
                            }
                        } // checkerboard
                        _ => {
                            if rng.next_u32().is_multiple_of(50) {
                                255
                            } else {
                                0
                            }
                        } // sparse specks
                    })
                    .collect();
                let image = Luma {
                    width: w,
                    height: h,
                    data,
                };
                assert!(
                    decode(&image, &DecodeOptions::default()).is_err(),
                    "{w}x{h} style {style}"
                );
            }
        }
    }

    #[test]
    fn random_blob_scenes_never_panic() {
        // Scenes with several random bright ellipses (some finder-sized) on noise:
        // exercises the locator, quad selection and pose fitting on degenerate layouts.
        let mut rng = crate::prng::Xorshift32::new(2024);
        for scene in 0..60 {
            let (w, h) = (
                160 + (rng.next_u32() % 400) as usize,
                120 + (rng.next_u32() % 300) as usize,
            );
            let mut data: Vec<u8> = (0..w * h).map(|_| (rng.next_u32() % 40) as u8).collect();
            let blobs = 3 + rng.next_u32() % 8;
            for _ in 0..blobs {
                let (cx, cy) = (
                    (rng.next_u32() as usize % w) as f64,
                    (rng.next_u32() as usize % h) as f64,
                );
                let (rx, ry) = (
                    6.0 + f64::from(rng.next_u32() % 40),
                    6.0 + f64::from(rng.next_u32() % 40),
                );
                for y in 0..h {
                    for x in 0..w {
                        let (dx, dy) = ((x as f64 - cx) / rx, (y as f64 - cy) / ry);
                        if dx * dx + dy * dy <= 1.0 {
                            data[y * w + x] = 230;
                        }
                    }
                }
            }
            let image = Luma {
                width: w,
                height: h,
                data,
            };
            // must not panic; a lucky layout may locate finders but cannot yield lanes
            if let Ok(frame) = decode(&image, &DecodeOptions::default()) {
                assert_eq!(
                    frame.lanes_ok(),
                    0,
                    "scene {scene} produced lane data from blobs"
                );
            }
        }
    }

    /// A 768-pixel render of frame `frame_no` with the blossom of canonical corner
    /// `corner` painted over with background.
    fn hidden_blossom(frame_no: u16, corner: usize) -> (StreamEncoder, crate::image::Rgb) {
        let (encoder, mut rgb) = setup(frame_no);
        let n = rgb.width;
        let scale = n as f64 / 1024.0;
        let (cx, cy) = FINDER_CENTERS[corner];
        let (cx, cy) = (f64::from(cx) * scale, f64::from(cy) * scale);
        for y in 0..n {
            for x in 0..n {
                let (dx, dy) = (x as f64 + 0.5 - cx, y as f64 + 0.5 - cy);
                if dx * dx + dy * dy <= (75.0 * scale).powi(2) {
                    rgb.data[(y * n + x) * 3..(y * n + x) * 3 + 3].fill(0);
                }
            }
        }
        (encoder, rgb)
    }

    #[test]
    fn a_hidden_blossom_is_inferred_and_every_lane_still_reads() {
        for corner in 0..4 {
            let (encoder, rgb) = hidden_blossom(2, corner);
            let luma = rgb.to_luma();
            let decoded = decode(&luma, &DecodeOptions::default()).expect("decodes");
            assert_eq!(
                decoded.inferred_corner,
                Some(corner as u8),
                "corner {corner}"
            );
            assert_eq!(
                (decoded.rotation, decoded.mirrored),
                (0, false),
                "corner {corner}"
            );
            assert_all_lanes(&decoded, &encoder.lane_data(2), &format!("corner {corner}"));
        }
    }

    #[test]
    fn the_inferred_corner_is_reported_in_code_coordinates_when_mirrored() {
        // hide the top-right blossom of the code, then mirror the picture: the hidden
        // blossom appears top-left in the image but is still corner 1 of the code
        let (encoder, rgb) = hidden_blossom(3, 1);
        let n = rgb.width;
        let mut mirrored = rgb.clone();
        for y in 0..n {
            for x in 0..n {
                let (src, dst) = ((y * n + (n - 1 - x)) * 3, (y * n + x) * 3);
                mirrored.data[dst..dst + 3].copy_from_slice(&rgb.data[src..src + 3]);
            }
        }
        let decoded = decode(&mirrored.to_luma(), &DecodeOptions::default()).expect("decodes");
        assert!(decoded.mirrored);
        assert_eq!(decoded.inferred_corner, Some(1));
        assert_eq!(decoded.d.map(|l| l.data), Some(encoder.lane_data(3).d));
    }

    #[test]
    fn a_large_hidden_region_never_reads_wrong_data() {
        // the whole bottom-right quarter is gone: rings and petals with it
        let (encoder, mut rgb) = setup(2);
        let n = rgb.width;
        for y in n * 3 / 4..n {
            for x in n * 3 / 4..n {
                rgb.data[(y * n + x) * 3..(y * n + x) * 3 + 3].fill(0);
            }
        }
        let truth = encoder.lane_data(2);
        if let Ok(frame) = decode(&rgb.to_luma(), &DecodeOptions::default()) {
            for lane in Lane::ALL {
                if let Some(result) = frame.lane(lane) {
                    assert_eq!(result.data, truth.lane(lane), "lane {lane:?}");
                }
            }
        }
    }

    /// The render warped by barrel distortion about the image centre, as a cheap lens does:
    /// pixel `p` shows what an undistorted camera saw at `c + (p − c) / (1 + k r²/s²)`.
    fn barrel(image: &Luma, k: f64) -> Luma {
        let (w, h) = (image.width, image.height);
        let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
        let scale2 = (0.8 * w.max(h) as f64).powi(2);
        let mut out = Luma::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let (dx, dy) = (x as f64 + 0.5 - cx, y as f64 + 0.5 - cy);
                // invert p_d = c + u (1 + k |u|²/s²) for the undistorted offset u
                let (mut ux, mut uy) = (dx, dy);
                for _ in 0..8 {
                    let f = 1.0 + k * (ux * ux + uy * uy) / scale2;
                    ux = dx / f;
                    uy = dy / f;
                }
                out.data[y * w + x] = image.sample(cx + ux, cy + uy).round() as u8;
            }
        }
        out
    }

    #[test]
    fn lens_distortion_is_found_when_the_plain_pose_misses_the_petals() {
        // a small, strongly distorted picture: 480 px of code with the corner blossoms far out
        let (encoder, rgb) = setup(6);
        let small = {
            let luma = rgb.to_luma();
            // downscale 768 → 384 by averaging 2×2 blocks, then frame it in 640×480
            let mut out = Luma::new(640, 480);
            for y in 0..384 {
                for x in 0..384 {
                    let sum: u32 = [(0, 0), (1, 0), (0, 1), (1, 1)]
                        .iter()
                        .map(|&(i, j)| u32::from(luma.data[(2 * y + j) * 768 + 2 * x + i]))
                        .sum();
                    out.data[(y + 48) * 640 + x + 128] = ((sum + 2) / 4) as u8;
                }
            }
            out
        };
        let distorted = barrel(&small, -0.12);
        // the plain pose misses petals at the edge of the field
        let plain = decode_at(
            &distorted,
            fit_pose(&distorted, &found_corners(&distorted), 0.0).expect("pose"),
            &DecodeOptions::default(),
        )
        .expect("levels");
        assert!(
            plain.fields.iter().any(Option::is_none),
            "{:?}",
            plain.letters()
        );
        let decoded = decode(&distorted, &DecodeOptions::default()).expect("decodes");
        assert!(decoded.pose.distortion < 0.0, "{}", decoded.pose.distortion);
        assert_all_lanes(&decoded, &encoder.lane_data(6), "barrel");
    }

    /// The four finder centres of an upright code, in canonical order.
    fn found_corners(image: &Luma) -> Vec<(f64, f64)> {
        let quad = crate::locate::locate(image).expect("four finders");
        quad.iter().map(|f| (f.x, f.y)).collect()
    }

    /// Shifts a luma image by whole pixels, filling with black.
    fn shifted(image: &Luma, dx: isize, dy: isize) -> Luma {
        let mut out = Luma::new(image.width, image.height);
        for y in 0..image.height as isize {
            for x in 0..image.width as isize {
                let (sx, sy) = (x - dx, y - dy);
                if sx >= 0 && sy >= 0 && sx < image.width as isize && sy < image.height as isize {
                    out.data[y as usize * image.width + x as usize] =
                        image.data[sy as usize * image.width + sx as usize];
                }
            }
        }
        out
    }

    /// Places a luma image in the middle of a larger black frame.
    fn padded(image: &Luma, pad: usize) -> Luma {
        let width = image.width + 2 * pad;
        let mut out = Luma::new(width, image.height + 2 * pad);
        for (y, row) in image.data.chunks(image.width).enumerate() {
            let start = (y + pad) * width + pad;
            out.data[start..start + image.width].copy_from_slice(row);
        }
        out
    }

    #[test]
    fn tracking_follows_a_small_movement_and_gives_up_on_a_jump() {
        let (encoder, rgb) = setup(6);
        let luma = padded(&rgb.to_luma(), 100);
        let options = DecodeOptions::default();
        let first = decode(&luma, &options).expect("decodes");
        let moved = shifted(&luma, 9, -6);
        let followed = track(&moved, &first, &options).expect("tracks a 9 px move");
        assert_all_lanes(&followed, &encoder.lane_data(6), "tracked");
        assert_eq!(followed.inferred_corner, None);
        // more than a finder diameter: tracking refuses, a full decode is needed
        let jumped = shifted(&luma, 95, 0);
        assert!(track(&jumped, &first, &options).is_none());
        assert!(decode(&jumped, &options).is_ok());
    }

    #[test]
    fn broken_poses_are_refused_without_panicking() {
        let options = DecodeOptions::default();
        let (_, rgb) = setup(4);
        let luma = rgb.to_luma();
        let mut previous = decode(&luma, &options).expect("decodes");
        assert!(track(&luma, &previous, &options).is_some());
        // a good pose that names a corner that does not exist
        for corner in [4, 255] {
            previous.inferred_corner = Some(corner);
            assert!(track(&luma, &previous, &options).is_none());
        }
        let non_finite = [
            Homography([f64::NAN; 9]),
            Homography([f64::INFINITY, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]),
        ];
        for broken in non_finite {
            assert!(decode_at(&luma, Pose::plain(broken), &options).is_none());
        }
        // the last one makes every finder far larger than the image
        let huge = Homography([50.0, 0.0, 0.0, 0.0, 50.0, 0.0, 0.0, 0.0, 1.0]);
        for broken in non_finite.into_iter().chain([huge]) {
            for inferred in [None, Some(2)] {
                previous.pose = Pose::plain(broken);
                previous.inferred_corner = inferred;
                assert!(track(&luma, &previous, &options).is_none());
            }
        }
    }

    #[test]
    fn tracking_survives_a_blossom_that_disappears() {
        let options = DecodeOptions::default();
        let (_, rgb) = setup(4);
        let first = decode(&rgb.to_luma(), &options).expect("decodes");
        // the same code, slightly moved, now with the bottom-left blossom covered
        let (encoder, covered) = hidden_blossom(4, 3);
        let moved = shifted(&covered.to_luma(), -5, 4);
        let followed = track(&moved, &first, &options).expect("tracks with three blossoms");
        assert_eq!(followed.inferred_corner, Some(3));
        assert_eq!(followed.d.map(|l| l.data), Some(encoder.lane_data(4).d));
    }

    #[test]
    fn a_blossom_that_reappears_is_seen_again() {
        let options = DecodeOptions::default();
        let (_, covered) = hidden_blossom(4, 3);
        let first = decode(&covered.to_luma(), &options).expect("decodes");
        assert_eq!(first.inferred_corner, Some(3));
        // the thumb moves away and the hand moves a little
        let (encoder, rgb) = setup(4);
        let moved = shifted(&rgb.to_luma(), 4, -3);
        let followed = track(&moved, &first, &options).expect("tracks");
        assert_eq!(followed.inferred_corner, None);
        assert_eq!(followed.d.map(|l| l.data), Some(encoder.lane_data(4).d));
        // still covered: still inferred
        let still = shifted(&covered.to_luma(), 4, -3);
        let followed = track(&still, &first, &options).expect("tracks");
        assert_eq!(followed.inferred_corner, Some(3));
    }

    /// A canvas-sized image with the given finder (lit) and reference-canvas (dark)
    /// levels painted where [`reference_levels`] samples them.
    fn level_card(levels: [(u8, u8); 4]) -> Luma {
        let mut luma = Luma::new(1024, 1024);
        let mut paint = |cx: f64, cy: f64, radius: f64, value: u8| {
            for y in (cy - radius) as usize..=(cy + radius) as usize {
                for x in (cx - radius) as usize..=(cx + radius) as usize {
                    luma.data[y * 1024 + x] = value;
                }
            }
        };
        for (&(cx, cy), &(lit, dark)) in FINDER_CENTERS.iter().zip(&levels) {
            let (cx, cy) = (f64::from(cx), f64::from(cy));
            let (sx, sy) = (
                if cx < 512.0 { 1.0 } else { -1.0 },
                if cy < 512.0 { 1.0 } else { -1.0 },
            );
            paint(cx, cy, 30.0, lit);
            paint(cx + sx * 100.0, cy, 12.0, dark);
            paint(cx, cy + sy * 100.0, 12.0, dark);
        }
        luma
    }

    #[test]
    fn an_inferred_corner_needs_contrast_too() {
        let pose = Pose::plain(Homography::IDENTITY);
        // even light: the hidden corner (3) gets levels between the others'
        let even = level_card([(230, 30), (220, 25), (210, 20), (0, 0)]);
        let reference = reference_levels(&even, &pose, Some(3)).expect("levels");
        assert!(
            reference.lit[3] - reference.dark[3] >= 12.0,
            "{:?} {:?}",
            reference.lit,
            reference.dark
        );
        // the hidden corner's neighbours disagree (one dim, one veiled): the
        // estimates cross, so the corner cannot be read
        let uneven = level_card([(60, 45), (250, 20), (200, 185), (0, 0)]);
        assert!(reference_levels(&uneven, &pose, Some(3)).is_none());
        // with every corner seen, the same light is fine
        let seen = level_card([(60, 45), (250, 20), (200, 185), (240, 20)]);
        assert!(reference_levels(&seen, &pose, None).is_some());
    }

    #[test]
    fn merging_one_capture_reads_the_field_lanes_decode_read() {
        let options = DecodeOptions::default();
        let (_, clean) = setup(5);
        let (_, hidden) = hidden_blossom(2, 3);
        for (name, image) in [
            ("clean", clean.to_luma()),
            ("hidden corner", hidden.to_luma()),
        ] {
            let frame = decode(&image, &options).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(frame.fields.iter().all(Option::is_some), "{name}");
            let evidence = field_evidence(&image, &frame, &options).expect("evidence");
            assert_eq!(
                merge_fields(&[evidence], [false; SECTORS]),
                frame.fields,
                "{name}"
            );
        }
    }

    #[test]
    fn averaging_captures_cancels_their_independent_noise() {
        let (encoder, rgb) = setup(5);
        let truth = encoder.lane_data(5);
        let options = DecodeOptions::default();
        let clean = rgb.to_luma();
        let frame = decode(&clean, &options).expect("decodes");
        let clean_evidence = field_evidence(&clean, &frame, &options).expect("evidence");
        let mut rng = crate::prng::Xorshift32::new(9);
        // uniform noise of ±0.6 of the lit level per cell: about one bit in eight flips in one
        // capture, far more than a field codeword corrects
        let captures: Vec<FieldEvidence> = (0..4)
            .map(|_| FieldEvidence {
                levels: clean_evidence
                    .levels
                    .iter()
                    .map(|v| v + (f64::from(rng.next_byte()) - 127.5) / 213.0)
                    .collect(),
            })
            .collect();
        for capture in &captures {
            assert!(
                merge_fields(std::slice::from_ref(capture), [false; SECTORS])
                    .iter()
                    .all(Option::is_none),
                "one noisy capture must not read a field lane, or the test proves nothing"
            );
        }
        let merged = merge_fields(&captures, [false; SECTORS]);
        for (sector, (result, expected)) in merged.iter().zip(&truth.fields).enumerate() {
            assert_eq!(
                result.as_ref().map(|l| &l.data),
                Some(expected),
                "sector {sector}"
            );
        }
        // skipped sectors are not read
        let skipped = merge_fields(&captures, [true, false, true, true]);
        assert!(skipped[0].is_none() && skipped[1].is_some() && skipped[2].is_none());
    }

    #[test]
    fn evidence_needs_a_usable_image_and_a_real_corner() {
        let options = DecodeOptions::default();
        let (_, rgb) = setup(5);
        let image = rgb.to_luma();
        let mut frame = decode(&image, &options).expect("decodes");
        assert!(field_evidence(&Luma::new(20, 20), &frame, &options).is_none());
        frame.inferred_corner = Some(7);
        assert!(field_evidence(&image, &frame, &options).is_none());
        assert_eq!(
            merge_fields(&[], [false; SECTORS]),
            [None, None, None, None]
        );
    }
}
