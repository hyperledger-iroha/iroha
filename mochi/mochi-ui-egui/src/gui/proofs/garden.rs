//! The proof garden: every obligation is one petal, every function or instruction one blossom.
//!
//! Layout, painting and hit-testing are arithmetic over one mesh, so thousands of petals cost no
//! widgets. Shape carries the meaning alongside color: a proved petal is open, an unknown one is a
//! closed bud, a refuted one is torn in two and an unsupported one is only an outline.

use super::brush::{self, Ink};
use crate::gui::theme::Palette;
use eframe::egui::{Color32, Mesh, Pos2, Rect, Vec2};
use mochi_core::proofs::{ProofReport, ProofStatus, ProofTotals, SubjectKind};
use std::{f32::consts::TAU, ops::Range, sync::OnceLock};

/// Petals per ring, from the heart outward; the ring sizes of a natural flower head.
const RING_CAPACITY: [usize; 8] = [5, 8, 13, 21, 34, 55, 89, 144];
/// Space around the garden inside its panel.
const MARGIN: f32 = 18.0;
/// Height of a family's name above its blossoms.
const BED_TITLE: f32 = 24.0;
/// Space between family beds.
const BED_GAP: f32 = 20.0;
/// Height of a function's name below its blossom.
const NAME_HEIGHT: f32 = 42.0;
/// Angle between the petals of a cherry blossom.
const PETAL_ANGLE: f32 = TAU / 5.0;
/// Seconds one petal takes to open.
const OPEN_SECONDS: f32 = 0.55;
/// Seconds by which the last petal starts opening.
const WAVE_SECONDS: f32 = 1.5;

/// Whole duration of a bloom wave.
pub(super) const BLOOM_SECONDS: f32 = WAVE_SECONDS + OPEN_SECONDS;

/// Petal colors on one theme.
pub(super) struct Petals {
    proved: [Color32; 3],
    unknown: [Color32; 2],
    refuted: Color32,
    unsupported: Color32,
    stamen: Color32,
    sepal: Color32,
    bark: Color32,
}

impl Petals {
    pub(super) fn new(palette: &Palette, dark: bool) -> Self {
        if dark {
            Self {
                proved: [
                    Color32::from_rgb(196, 58, 112),
                    Color32::from_rgb(240, 118, 164),
                    Color32::from_rgb(255, 196, 216),
                ],
                unknown: [palette.kinako.gamma_multiply(0.78), palette.kinako],
                refuted: Color32::from_rgb(255, 74, 82),
                unsupported: palette.muted,
                stamen: Color32::from_rgb(255, 226, 150),
                sepal: palette.matcha.gamma_multiply(0.7),
                bark: Color32::from_rgb(116, 88, 104),
            }
        } else {
            Self {
                proved: [
                    Color32::from_rgb(196, 44, 100),
                    Color32::from_rgb(229, 98, 146),
                    Color32::from_rgb(247, 172, 198),
                ],
                unknown: [Color32::from_rgb(150, 98, 10), palette.kinako],
                refuted: Color32::from_rgb(214, 24, 36),
                unsupported: palette.muted,
                stamen: Color32::from_rgb(255, 240, 190),
                sepal: palette.matcha,
                bark: Color32::from_rgb(146, 112, 104),
            }
        }
    }

    /// The color that stands for a status in text and legends.
    pub(super) fn legend(palette: &Palette, status: ProofStatus) -> (Color32, Color32) {
        match status {
            ProofStatus::Proved => (palette.sakura, palette.sakura_soft),
            ProofStatus::Refuted => (palette.aka, palette.aka_soft),
            ProofStatus::Unknown => (palette.kinako, palette.kinako_soft),
            ProofStatus::Unsupported => (palette.muted, palette.inset),
        }
    }
}

/// Where one petal grows.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Petal {
    base: Pos2,
    direction: Vec2,
    length: f32,
    half: f32,
}

/// One unit's flower head.
#[derive(Clone, Debug)]
pub(super) struct Blossom {
    /// Unit index in the report.
    pub(super) unit: usize,
    pub(super) center: Pos2,
    pub(super) radius: f32,
    /// Index of its first obligation among all tiles.
    first: usize,
    /// Petals per ring from the heart outward.
    rings: Vec<usize>,
    /// Rotation of the whole head.
    turn: f32,
}

impl Blossom {
    fn tiles(&self) -> Range<usize> {
        self.first..self.first + self.rings.iter().sum::<usize>()
    }

    /// Petals of a blossom too small to close its ring; it is seen from the side.
    fn fan(&self) -> Option<usize> {
        match self.rings.as_slice() {
            [count @ 1..=3] => Some(*count),
            _ => None,
        }
    }

    /// Where the petals meet: the center, or the foot of a side-on blossom.
    fn root(&self) -> Pos2 {
        let drop = match self.fan() {
            Some(1) => 0.64,
            Some(2) => 0.52,
            Some(_) => 0.38,
            None => 0.0,
        };
        self.center + Vec2::new(0.0, drop * self.radius)
    }

    fn ring_radius(&self, ring: usize) -> f32 {
        match self.fan() {
            Some(1) => return self.radius * 1.30,
            Some(2) => return self.radius * 1.18,
            Some(_) => return self.radius * 1.0,
            None => {}
        }
        #[allow(clippy::cast_precision_loss)]
        let share = (ring as f32 + 1.35) / (self.rings.len() as f32 + 0.35);
        self.radius * share
    }

    fn angle(&self, ring: usize, index: usize) -> f32 {
        #[allow(clippy::cast_precision_loss)]
        let place = index as f32;
        if let Some(count) = self.fan() {
            #[allow(clippy::cast_precision_loss)]
            let middle = (count as f32 - 1.0) / 2.0;
            return self.turn - TAU / 4.0 + (place - middle) * PETAL_ANGLE;
        }
        #[allow(clippy::cast_precision_loss)]
        let step = TAU / self.rings[ring].max(1) as f32;
        let shift = if ring % 2 == 1 { step / 2.0 } else { 0.0 };
        self.turn - TAU / 4.0 + shift + place * step
    }

    /// Geometry of the petal at `offset` from this blossom's first tile.
    fn petal(&self, offset: usize) -> Petal {
        let (mut ring, mut index) = (0, offset);
        while ring + 1 < self.rings.len() && index >= self.rings[ring] {
            index -= self.rings[ring];
            ring += 1;
        }
        let outer = self.ring_radius(ring);
        let inner = if ring == 0 {
            self.radius * 0.05
        } else {
            self.ring_radius(ring - 1) * 0.5
        };
        let length = outer - inner;
        let direction = Vec2::angled(self.angle(ring, index));
        #[allow(clippy::cast_precision_loss)]
        let sector = if self.fan().is_some() {
            PETAL_ANGLE
        } else {
            TAU / self.rings[ring].max(1) as f32
        };
        let widest = inner + length * 0.66;
        let room = widest * (sector / 2.0).tan() * 1.02;
        Petal {
            base: self.root() + direction * inner,
            direction,
            length,
            half: room.min(length * 0.44),
        }
    }

    /// The tile under a point, by ring radius and petal angle.
    fn tile_at(&self, point: Pos2) -> Option<usize> {
        let offset = point - self.root();
        let distance = offset.length();
        if let Some(count) = self.fan() {
            if distance > self.ring_radius(0) {
                return None;
            }
            return (0..count)
                .find(|index| {
                    let away = offset.angle() - self.angle(0, *index);
                    let away = (away + TAU / 2.0).rem_euclid(TAU) - TAU / 2.0;
                    away.abs() <= PETAL_ANGLE / 2.0
                })
                .map(|index| self.first + index);
        }
        if distance > self.radius || self.rings.is_empty() {
            return None;
        }
        let mut first = self.first;
        for (ring, count) in self.rings.iter().enumerate() {
            if distance <= self.ring_radius(ring) || ring + 1 == self.rings.len() {
                #[allow(clippy::cast_precision_loss)]
                let step = TAU / (*count).max(1) as f32;
                let from = offset.angle() - self.angle(ring, 0) + step / 2.0;
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let index = (from.rem_euclid(TAU) / step) as usize;
                return Some(first + index.min(count - 1));
            }
            first += count;
        }
        None
    }
}

/// How `count` petals share the rings of one head, from the heart outward.
fn rings(count: usize) -> Vec<usize> {
    if count <= 8 {
        return if count == 0 { Vec::new() } else { vec![count] };
    }
    let mut capacity = 0;
    let mut used = 0;
    while used < RING_CAPACITY.len() && capacity < count {
        capacity += RING_CAPACITY[used];
        used += 1;
    }
    if capacity < count {
        // Larger than any natural head: fill every ring in proportion.
        used = RING_CAPACITY.len();
    }
    let mut out = RING_CAPACITY[..used]
        .iter()
        .map(|ring| (ring * count / capacity.max(1)).max(1))
        .collect::<Vec<_>>();
    let shared = out.iter().sum::<usize>();
    let last = used - 1;
    if shared <= count {
        out[last] += count - shared;
    } else {
        out[last] = out[last].saturating_sub(shared - count).max(1);
    }
    out
}

/// One family of instructions, or the whole contract.
#[derive(Clone, Debug)]
pub(super) struct Bed {
    pub(super) label: String,
    pub(super) totals: ProofTotals,
    pub(super) area: Rect,
    pub(super) blossoms: Range<usize>,
}

/// Positions of every blossom for one width, independent of where the garden is painted.
#[derive(Clone, Debug, Default)]
pub(super) struct Layout {
    pub(super) size: Vec2,
    pub(super) beds: Vec<Bed>,
    pub(super) blossoms: Vec<Blossom>,
    /// `(unit, obligation)` of every tile in display order.
    pub(super) tiles: Vec<(usize, usize)>,
    /// Whether blossoms carry their unit's name and sit on boughs.
    pub(super) named: bool,
    boughs: Vec<[f32; 3]>,
}

impl Layout {
    /// Place every unit of `report` in `width` points, aiming for at most `height`.
    pub(super) fn plan(report: &ProofReport, width: f32, height: f32) -> Self {
        let width = width.max(160.0);
        let groups = report.groups();
        if report.subject.kind == SubjectKind::Seiyaku {
            return Self::boughs(report, &groups, width, height);
        }
        let mut cell = 48.0;
        loop {
            let layout = Self::beds(report, &groups, width, cell);
            if layout.size.y <= height || cell <= 13.0 {
                return layout;
            }
            cell -= 1.0;
        }
    }

    /// Family beds in equal columns, each a close-packed field of blossoms.
    fn beds(report: &ProofReport, groups: &[(String, Vec<usize>)], width: f32, cell: f32) -> Self {
        let inner = width - 2.0 * MARGIN;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let columns = (((inner + BED_GAP) / (196.0 + BED_GAP)) as usize)
            .clamp(1, 8)
            .min(groups.len().max(1));
        #[allow(clippy::cast_precision_loss)]
        let column_width = (inner - BED_GAP * (columns - 1) as f32) / columns as f32;
        let step = cell * 0.9;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let per_row = ((column_width / cell - 0.5) as usize).max(1);
        let bed_height = |units: usize| {
            let rows = units.div_ceil(per_row).saturating_sub(1);
            #[allow(clippy::cast_precision_loss)]
            let field = rows as f32 * step;
            BED_TITLE + cell + field + BED_GAP
        };
        let heights = groups
            .iter()
            .map(|(_, units)| bed_height(units.len()))
            .collect::<Vec<_>>();
        let tallest = balanced(&heights, columns);
        let mut layout = Self::default();
        let (mut column, mut top, mut bottom) = (0_usize, MARGIN, MARGIN);
        for ((label, units), height) in groups.iter().zip(heights) {
            if top > MARGIN && top + height > MARGIN + tallest + 0.5 {
                column += 1;
                top = MARGIN;
            }
            #[allow(clippy::cast_precision_loss)]
            let left = MARGIN + column as f32 * (column_width + BED_GAP);
            let first = layout.blossoms.len();
            let mut totals = ProofTotals::default();
            for (index, unit) in units.iter().enumerate() {
                let (row, place) = (index / per_row, index % per_row);
                let shift = if row % 2 == 1 { cell / 2.0 } else { 0.0 };
                #[allow(clippy::cast_precision_loss)]
                let center = Pos2::new(
                    left + cell / 2.0 + place as f32 * cell + shift,
                    top + BED_TITLE + cell / 2.0 + row as f32 * step,
                );
                layout.push(report, *unit, center, cell * 0.47, &mut totals);
            }
            let area = Rect::from_min_size(
                Pos2::new(left, top),
                Vec2::new(column_width, height - BED_GAP),
            );
            layout.beds.push(Bed {
                label: label.clone(),
                totals,
                area,
                blossoms: first..layout.blossoms.len(),
            });
            top += height;
            bottom = bottom.max(area.bottom());
        }
        layout.size = Vec2::new(width, (bottom + MARGIN).max(2.0 * MARGIN));
        layout
    }

    /// Named blossoms on boughs, one per function.
    fn boughs(
        report: &ProofReport,
        groups: &[(String, Vec<usize>)],
        width: f32,
        height: f32,
    ) -> Self {
        let inner = width - 2.0 * MARGIN;
        let units = groups
            .iter()
            .flat_map(|(_, units)| units.iter().copied())
            .collect::<Vec<_>>();
        let place = |cell: f32| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let fitting = ((inner / cell) as usize).max(1);
            // Rows of nearly equal length, rather than full rows and a remainder.
            let rows = units.len().div_ceil(fitting).max(1);
            (units.len().div_ceil(rows).max(1), rows)
        };
        let mut cell = 190.0_f32;
        while cell > 52.0 {
            let (_, rows) = place(cell);
            #[allow(clippy::cast_precision_loss)]
            let needed = rows as f32 * (cell + NAME_HEIGHT) + 2.0 * MARGIN;
            if needed <= height && cell <= inner {
                break;
            }
            cell -= 2.0;
        }
        let (columns, rows) = place(cell);
        // Spread short rows out rather than crowding them in the middle.
        #[allow(clippy::cast_precision_loss)]
        let pitch = (inner / columns as f32).min(cell * 1.6);
        let row_height = cell + NAME_HEIGHT;
        #[allow(clippy::cast_precision_loss)]
        let natural = rows as f32 * row_height + 2.0 * MARGIN;
        let mut layout = Self {
            named: true,
            ..Self::default()
        };
        let mut totals = ProofTotals::default();
        for (index, unit) in units.iter().enumerate() {
            let (row, column) = (index / columns, index % columns);
            let in_row = (units.len() - row * columns).min(columns);
            #[allow(clippy::cast_precision_loss)]
            let left = width / 2.0 - pitch * (in_row as f32 - 1.0) / 2.0;
            let sway = if column % 2 == 0 { -0.05 } else { 0.04 } * cell;
            #[allow(clippy::cast_precision_loss)]
            let center = Pos2::new(
                left + column as f32 * pitch,
                MARGIN + row as f32 * row_height + cell * 0.5 + sway,
            );
            layout.push(report, *unit, center, cell * 0.44, &mut totals);
            if column == 0 {
                // The bough reaches in from the panel's edge and ends beyond its last blossom.
                #[allow(clippy::cast_precision_loss)]
                let right = left + (in_row as f32 - 1.0) * pitch + cell * 0.7;
                #[allow(clippy::cast_precision_loss)]
                let y = MARGIN + row as f32 * row_height + cell * 0.60;
                layout.boughs.push([0.0, right.min(width), y]);
            }
        }
        layout.beds.push(Bed {
            label: report.subject.name.clone(),
            totals,
            area: Rect::from_min_size(Pos2::ZERO, Vec2::new(width, natural)),
            blossoms: 0..layout.blossoms.len(),
        });
        layout.size = Vec2::new(width, natural.max(2.0 * MARGIN));
        layout
    }

    fn push(
        &mut self,
        report: &ProofReport,
        unit: usize,
        center: Pos2,
        radius: f32,
        totals: &mut ProofTotals,
    ) {
        let obligations = &report.units[unit].obligations;
        let first = self.tiles.len();
        for (index, obligation) in obligations.iter().enumerate() {
            self.tiles.push((unit, index));
            totals.add(obligation.status);
        }
        let turn = if self.named {
            0.0
        } else {
            (brush::jitter(41, unit as u64) - 0.5) * 0.5
        };
        self.blossoms.push(Blossom {
            unit,
            center,
            radius,
            first,
            rings: rings(obligations.len()),
            turn,
        });
    }

    /// The tile under `point`, in the layout's own coordinates.
    pub(super) fn tile_at(&self, point: Pos2) -> Option<usize> {
        self.beds
            .iter()
            .filter(|bed| bed.area.expand(4.0).contains(point))
            .flat_map(|bed| &self.blossoms[bed.blossoms.clone()])
            .find_map(|blossom| blossom.tile_at(point))
    }

    /// The blossom that carries a tile.
    pub(super) fn blossom_of(&self, tile: usize) -> Option<&Blossom> {
        let index = self
            .blossoms
            .partition_point(|blossom| blossom.first <= tile)
            .checked_sub(1)?;
        // Blossoms without obligations share the following first tile.
        self.blossoms[..=index]
            .iter()
            .rev()
            .find(|blossom| blossom.tiles().contains(&tile))
    }

    /// Outline of one petal, for selection and hover rings.
    pub(super) fn outline(&self, tile: usize) -> Vec<Pos2> {
        let Some(blossom) = self.blossom_of(tile) else {
            return Vec::new();
        };
        let petal = blossom.petal(tile - blossom.first);
        shape(petal, open_outline(24))
    }

    /// The middle of one petal.
    #[cfg(test)]
    fn petal_center(&self, tile: usize) -> Option<Pos2> {
        let blossom = self.blossom_of(tile)?;
        let petal = blossom.petal(tile - blossom.first);
        Some(petal.base + petal.direction * petal.length * 0.6)
    }

    /// Paint every blossom at `origin`. `lit` dims tiles outside the current filter; `bloom` is
    /// the age of a running bloom wave.
    pub(super) fn paint(
        &self,
        mesh: &mut Mesh,
        origin: Vec2,
        report: &ProofReport,
        colors: &Petals,
        lit: &dyn Fn(usize) -> bool,
        bloom: Option<f32>,
    ) {
        for (row, [left, right, y]) in self.boughs.iter().enumerate() {
            self.paint_bough(mesh, origin, colors, row, [*left, *right, *y]);
        }
        let reach = self.size.length().max(1.0);
        for blossom in &self.blossoms {
            let unit = &report.units[blossom.unit];
            let center = blossom.center + origin;
            let all = blossom.tiles();
            let any_lit = all.clone().any(lit);
            let age = bloom.map(|elapsed| {
                // The wave runs outward from the lower left, where the bough begins.
                let from = Pos2::new(0.0, self.size.y);
                elapsed - blossom.center.distance(from) / reach * WAVE_SECONDS
            });
            let torn = unit
                .obligations
                .iter()
                .any(|obligation| obligation.status == ProofStatus::Refuted);
            if torn && any_lit {
                let fade = age.map_or(1.0, |age| (age / OPEN_SECONDS).clamp(0.0, 1.0));
                ring(
                    mesh,
                    center,
                    blossom.radius * 1.06,
                    (blossom.radius * 0.035).clamp(0.6, 1.5),
                    colors.refuted.gamma_multiply(0.75 * fade),
                );
            }
            // Outer rings first, so inner petals lie on top.
            let mut painted = 0;
            for tile in all.clone().rev() {
                let offset = tile - blossom.first;
                let Some(obligation) = unit.obligations.get(offset) else {
                    continue;
                };
                let mut petal = blossom.petal(offset);
                petal.base += origin;
                let delay = brush::jitter(59, tile as u64) * 0.22;
                let open = age.map_or(1.0, |age| {
                    brush::ease_out_back((age - delay) / (OPEN_SECONDS - 0.22))
                });
                let alpha = if lit(tile) { 1.0 } else { 0.14 };
                paint_petal(mesh, petal, obligation.status, colors, open, alpha, tile);
                painted += 1;
            }
            if painted > 0 {
                let complete = unit.totals().open() == 0;
                let alpha = if any_lit { 1.0 } else { 0.18 };
                let shown = age.map_or(1.0, |age| (age / OPEN_SECONDS - 0.6).clamp(0.0, 1.0));
                if blossom.fan().is_some() {
                    calyx(mesh, blossom.root() + origin, blossom.radius, colors, alpha);
                } else {
                    heart(mesh, center, blossom.radius, colors, complete, alpha, shown);
                }
            }
        }
    }

    fn paint_bough(
        &self,
        mesh: &mut Mesh,
        origin: Vec2,
        colors: &Petals,
        row: usize,
        [left, right, y]: [f32; 3],
    ) {
        let twigs = self
            .blossoms
            .iter()
            .filter(|blossom| {
                (blossom.center.y - y).abs() < blossom.radius && blossom.center.x < right
            })
            .map(|blossom| (blossom.root(), blossom.radius))
            .collect::<Vec<_>>();
        bough(
            mesh,
            origin,
            colors.bark,
            row as u64,
            [left, right, y],
            &twigs,
        );
    }
}

/// A tapering bough along `[left, right, y]` with one twig to each `(root, size)`.
fn bough(
    mesh: &mut Mesh,
    origin: Vec2,
    bark: Color32,
    seed: u64,
    [left, right, y]: [f32; 3],
    twigs: &[(Pos2, f32)],
) {
    let span = (right - left).max(1.0);
    let wave = |x: f32| {
        y + 7.0 * (x / 92.0 + brush::jitter(3, seed) * 6.0).sin()
            + 3.0 * (x / 31.0 + brush::jitter(9, seed) * 6.0).sin()
    };
    let steps = 64_u8;
    let trunk = (0..=steps)
        .map(|step| {
            let t = f32::from(step) / f32::from(steps);
            let x = left + span * t;
            Ink {
                at: Pos2::new(x, wave(x)) + origin,
                half: 4.2 - 3.5 * t + 0.4 * (t * 31.0).sin(),
                color: bark,
            }
        })
        .collect::<Vec<_>>();
    brush::stroke(mesh, &trunk, false);
    for (root, size) in twigs {
        let from = (root.x - size * 0.6).max(left);
        let twig = brush::smooth(
            &[
                (from, wave(from), 2.2),
                (root.x - size * 0.22, (wave(from) + root.y) / 2.0 + 3.0, 1.6),
                (root.x, root.y, 1.2),
            ],
            8,
        )
        .into_iter()
        .map(|(x, y, half)| Ink {
            at: Pos2::new(x, y) + origin,
            half,
            color: bark,
        })
        .collect::<Vec<_>>();
        brush::stroke(mesh, &twig, false);
    }
}

/// A bare bough with closed buds, for a garden that has nothing to show yet.
pub(super) fn winter(mesh: &mut Mesh, rect: Rect, colors: &Petals) {
    let y = rect.center().y;
    let buds = (0..8_u8)
        .map(|index| {
            let t = f32::from(index) / 7.0;
            let x = rect.left() + rect.width() * (0.22 + 0.72 * t);
            let lift = 22.0 + 12.0 * brush::jitter(71, u64::from(index));
            (Pos2::new(x, y - lift), 34.0)
        })
        .collect::<Vec<_>>();
    bough(
        mesh,
        Vec2::ZERO,
        colors.bark,
        4,
        [rect.left(), rect.right(), y],
        &buds,
    );
    for (index, (root, _)) in buds.into_iter().enumerate() {
        let lean = (brush::jitter(73, index as u64) - 0.5) * 0.9;
        let petal = Petal {
            base: root + Vec2::new(0.0, 4.0),
            direction: Vec2::angled(lean - TAU / 4.0),
            length: 26.0 + 8.0 * brush::jitter(79, index as u64),
            half: 11.0,
        };
        paint_petal(mesh, petal, ProofStatus::Unknown, colors, 1.0, 1.0, index);
    }
}

/// The smallest column height that fits `heights` into `columns` contiguous columns.
fn balanced(heights: &[f32], columns: usize) -> f32 {
    let fits = |limit: f32| {
        let (mut used, mut filled) = (1, 0.0);
        for height in heights {
            if filled > 0.0 && filled + height > limit {
                used += 1;
                filled = 0.0;
            }
            filled += height;
        }
        used <= columns
    };
    let mut low = heights.iter().copied().fold(0.0, f32::max);
    let mut high = heights.iter().sum::<f32>().max(low);
    for _ in 0..24 {
        let middle = (low + high) / 2.0;
        if fits(middle) {
            high = middle;
        } else {
            low = middle;
        }
    }
    high
}

/// Half an outline of an open petal, from its base to the notch at its tip; `y` is a share of the
/// half-width.
const OPEN_HALF: [(f32, f32, f32); 7] = [
    (0.0, 0.0, 0.0),
    (0.14, 0.40, 0.0),
    (0.40, 0.84, 0.0),
    (0.66, 1.0, 0.0),
    (0.87, 0.82, 0.0),
    (1.0, 0.36, 0.0),
    (0.91, 0.0, 0.0),
];

/// Outline points of an open petal for roughly `detail` points, cached per level of detail.
fn open_outline(detail: usize) -> &'static [(f32, f32)] {
    static LEVELS: OnceLock<[Vec<(f32, f32)>; 3]> = OnceLock::new();
    let levels = LEVELS.get_or_init(|| {
        let build = |half: Vec<(f32, f32)>| {
            let mirrored = half[1..half.len() - 1]
                .iter()
                .rev()
                .map(|(x, y)| (*x, -*y))
                .collect::<Vec<_>>();
            half.into_iter().chain(mirrored).collect::<Vec<_>>()
        };
        let smooth = |steps: usize| {
            brush::smooth(&OPEN_HALF, steps)
                .into_iter()
                .map(|(x, y, _)| (x, y))
                .collect::<Vec<_>>()
        };
        [
            build(vec![(0.0, 0.0), (0.42, 0.9), (0.82, 0.9), (0.93, 0.0)]),
            build(smooth(1)),
            build(smooth(4)),
        ]
    });
    match detail {
        0..8 => &levels[0],
        8..20 => &levels[1],
        _ => &levels[2],
    }
}

fn shape(petal: Petal, outline: &[(f32, f32)]) -> Vec<Pos2> {
    let side = petal.direction.rot90();
    outline
        .iter()
        .map(|(x, y)| petal.base + petal.direction * (petal.length * x) + side * (petal.half * y))
        .collect()
}

fn detail(length: f32) -> usize {
    if length < 7.0 {
        6
    } else if length < 17.0 {
        12
    } else {
        26
    }
}

fn paint_petal(
    mesh: &mut Mesh,
    petal: Petal,
    status: ProofStatus,
    colors: &Petals,
    open: f32,
    alpha: f32,
    tile: usize,
) {
    if open <= 0.02 {
        return;
    }
    let petal = Petal {
        length: petal.length * (0.35 + 0.65 * open),
        half: petal.half * (0.2 + 0.8 * open),
        ..petal
    };
    let side = petal.direction.rot90();
    match status {
        ProofStatus::Proved => {
            // A little natural variation keeps a large field from looking printed.
            let tone = (brush::jitter(17, tile as u64) - 0.5) * 0.16;
            let tint = |x: f32| {
                let x = (x + tone).clamp(0.0, 1.0);
                let color = if x < 0.5 {
                    brush::mix(colors.proved[0], colors.proved[1], x * 2.0)
                } else {
                    brush::mix(colors.proved[1], colors.proved[2], x * 2.0 - 1.0)
                };
                // Still folded petals are the green-gold of a bud.
                brush::mix(colors.unknown[1], color, open * 1.6 - 0.35).gamma_multiply(alpha)
            };
            let outline = open_outline(detail(petal.length));
            let points = shape(petal, outline)
                .into_iter()
                .zip(outline)
                .map(|(point, (x, _))| (point, tint(*x)))
                .collect::<Vec<_>>();
            let middle = petal.base + petal.direction * petal.length * 0.52;
            brush::fill(mesh, middle, tint(0.56), &points);
            if petal.length > 30.0 && open > 0.9 {
                for bend in [-0.42_f32, 0.0, 0.42] {
                    let vein = brush::smooth(
                        &[
                            (0.10, 0.0, 0.55),
                            (0.40, bend * 0.45, 0.5),
                            (0.74, bend, 0.3),
                        ],
                        6,
                    )
                    .into_iter()
                    .map(|(x, y, half)| Ink {
                        at: petal.base
                            + petal.direction * (petal.length * x)
                            + side * (petal.half * y),
                        half,
                        color: colors.proved[0].gamma_multiply(0.30 * alpha),
                    })
                    .collect::<Vec<_>>();
                    brush::stroke(mesh, &vein, false);
                }
            }
        }
        ProofStatus::Unknown => {
            // A closed bud: short, pointed, held by a sepal.
            let bud = Petal {
                base: petal.base + petal.direction * petal.length * 0.10,
                length: petal.length * 0.66,
                half: (petal.half * 0.46).max(petal.length * 0.10),
                ..petal
            };
            let half = [
                (0.0, 0.35),
                (0.22, 0.9),
                (0.45, 1.0),
                (0.72, 0.62),
                (1.0, 0.0),
            ];
            let outline = half
                .iter()
                .copied()
                .chain(half[..4].iter().rev().map(|(x, y)| (*x, -*y)))
                .collect::<Vec<_>>();
            let points = shape(bud, &outline)
                .into_iter()
                .zip(&outline)
                .map(|(point, (x, _))| {
                    let color = brush::mix(colors.unknown[0], colors.unknown[1], *x);
                    (point, color.gamma_multiply(alpha))
                })
                .collect::<Vec<_>>();
            let middle = bud.base + bud.direction * bud.length * 0.45;
            brush::fill(
                mesh,
                middle,
                colors.unknown[1].gamma_multiply(alpha),
                &points,
            );
            if bud.length > 14.0 {
                // The furled edge of the petal inside.
                let crease = brush::smooth(
                    &[
                        (0.94, 0.05, 0.35),
                        (0.62, -0.34, 0.6),
                        (0.30, 0.30, 0.45),
                        (0.12, 0.10, 0.3),
                    ],
                    6,
                )
                .into_iter()
                .map(|(x, y, half)| Ink {
                    at: bud.base + bud.direction * (bud.length * x) + side * (bud.half * y),
                    half,
                    color: colors.stamen.gamma_multiply(0.75 * alpha),
                })
                .collect::<Vec<_>>();
                brush::stroke(mesh, &crease, false);
            }
            if bud.length > 9.0 {
                let sepal = [-1.0_f32, 1.0].map(|way| Ink {
                    at: bud.base + bud.direction * bud.length * 0.16 + side * bud.half * 1.25 * way,
                    half: 0.5,
                    color: colors.sepal.gamma_multiply(alpha),
                });
                let foot = Ink {
                    at: bud.base - bud.direction * bud.length * 0.06,
                    half: (bud.half * 0.34).max(0.8),
                    color: colors.sepal.gamma_multiply(alpha),
                };
                brush::stroke(mesh, &[sepal[0], foot, sepal[1]], true);
            }
        }
        ProofStatus::Refuted => {
            // Torn lengthwise: two separate halves with a jagged gap between them.
            let color = colors.refuted.gamma_multiply(alpha);
            let deep = brush::mix(colors.refuted, Color32::BLACK, 0.22).gamma_multiply(alpha);
            let outer = open_outline(detail(petal.length).max(12));
            let count = outer.len() / 2;
            for way in [-1.0_f32, 1.0] {
                let turn = way * 0.10;
                let (sin, cos) = turn.sin_cos();
                let direction = petal.direction * cos + side * sin;
                let half = Petal {
                    direction,
                    length: petal.length * 1.02,
                    half: petal.half * 0.94,
                    ..petal
                };
                let mut outline = outer[..=count]
                    .iter()
                    .filter(|(x, y)| *y > 0.16 || *x < 0.05)
                    .map(|(x, y)| (*x, way * y.max(0.10)))
                    .collect::<Vec<_>>();
                outline.extend([
                    (0.80, way * 0.26),
                    (0.66, way * 0.06),
                    (0.50, way * 0.24),
                    (0.34, way * 0.05),
                    (0.16, way * 0.10),
                ]);
                let points = shape(half, &outline)
                    .into_iter()
                    .zip(&outline)
                    .map(|(point, (x, _))| (point, if *x < 0.2 { deep } else { color }))
                    .collect::<Vec<_>>();
                let middle = half.base
                    + direction * half.length * 0.55
                    + direction.rot90() * half.half * 0.55 * way;
                brush::fill(mesh, middle, color, &points);
            }
        }
        ProofStatus::Unsupported => {
            let hollow = Petal {
                base: petal.base + petal.direction * petal.length * 0.06,
                length: petal.length * 0.86,
                half: petal.half * 0.78,
                ..petal
            };
            let mut points = shape(hollow, open_outline(detail(petal.length)));
            points.push(points[0]);
            let half = (petal.length * 0.028).clamp(0.45, 1.1);
            let ink = points
                .into_iter()
                .map(|at| Ink {
                    at,
                    half,
                    color: colors.unsupported.gamma_multiply(alpha),
                })
                .collect::<Vec<_>>();
            brush::stroke(mesh, &ink, true);
        }
    }
}

/// The flower's heart: stamens only once every petal of the unit is proved.
fn heart(
    mesh: &mut Mesh,
    center: Pos2,
    radius: f32,
    colors: &Petals,
    complete: bool,
    alpha: f32,
    shown: f32,
) {
    if shown <= 0.0 {
        return;
    }
    let alpha = alpha * shown;
    if !complete {
        brush::disc(
            mesh,
            center,
            (radius * 0.075).clamp(0.9, 4.0),
            colors.sepal.gamma_multiply(alpha),
        );
        return;
    }
    if radius > 17.0 {
        let count = 7_u8;
        for index in 0..count {
            let angle = f32::from(index) / f32::from(count) * TAU + 0.3;
            let reach = radius * (0.20 + 0.05 * f32::from(index % 2));
            let tip = center + Vec2::angled(angle) * reach;
            brush::stroke(
                mesh,
                &[center, tip].map(|at| Ink {
                    at,
                    half: (radius * 0.008).clamp(0.25, 0.6),
                    color: colors.stamen.gamma_multiply(0.8 * alpha),
                }),
                false,
            );
            brush::disc(
                mesh,
                tip,
                (radius * 0.032).clamp(0.6, 1.9),
                colors.stamen.gamma_multiply(alpha),
            );
        }
        brush::disc(
            mesh,
            center,
            radius * 0.05,
            colors.proved[0].gamma_multiply(alpha),
        );
    } else {
        brush::disc(
            mesh,
            center,
            (radius * 0.12).clamp(0.8, 2.0),
            colors.stamen.gamma_multiply(alpha),
        );
    }
}

/// The green cup and stalk of a blossom seen from the side.
fn calyx(mesh: &mut Mesh, root: Pos2, radius: f32, colors: &Petals, alpha: f32) {
    let color = colors.sepal.gamma_multiply(alpha);
    let size = (radius * 0.11).clamp(0.9, 6.0);
    let points = [
        (root + Vec2::new(-size * 1.5, -size * 1.7), size * 0.18),
        (root + Vec2::new(0.0, size * 0.1), size * 0.75),
        (root + Vec2::new(size * 1.5, -size * 1.7), size * 0.18),
    ]
    .map(|(at, half)| Ink { at, half, color });
    brush::stroke(mesh, &points, true);
    brush::disc(mesh, root, size * 0.9, color);
}

fn ring(mesh: &mut Mesh, center: Pos2, radius: f32, half: f32, color: Color32) {
    let steps = 40_u8;
    let points = (0..=steps)
        .map(|step| Ink {
            at: center + Vec2::angled(f32::from(step) / f32::from(steps) * TAU) * radius,
            half,
            color,
        })
        .collect::<Vec<_>>();
    brush::stroke(mesh, &points, false);
}

/// One unit's whole blossom inside `rect` with a single petal lit, for tooltips.
pub(super) fn portrait(
    mesh: &mut Mesh,
    rect: Rect,
    report: &ProofReport,
    unit: usize,
    obligation: usize,
    colors: &Petals,
) {
    let count = report.units[unit].obligations.len();
    let layout = Layout {
        blossoms: vec![Blossom {
            unit,
            center: rect.center(),
            radius: rect.width() * 0.46,
            first: 0,
            rings: rings(count),
            turn: 0.0,
        }],
        ..Layout::default()
    };
    layout.paint(
        mesh,
        Vec2::ZERO,
        report,
        colors,
        &|tile| tile == obligation,
        None,
    );
}

/// One lone petal for legends, pointing up inside `rect`.
pub(super) fn emblem(mesh: &mut Mesh, rect: Rect, status: ProofStatus, colors: &Petals) {
    let length = rect.height();
    let petal = Petal {
        base: rect.center_bottom(),
        direction: Vec2::new(0.0, -1.0),
        length,
        half: length * 0.42,
    };
    paint_petal(mesh, petal, status, colors, 1.0, 1.0, 5);
}

/// A five-petal blossom for headings and empty states.
pub(super) fn sprig(
    mesh: &mut Mesh,
    center: Pos2,
    radius: f32,
    status: ProofStatus,
    colors: &Petals,
    alpha: f32,
) {
    let blossom = Blossom {
        unit: 0,
        center,
        radius,
        first: 0,
        rings: vec![5],
        turn: 0.0,
    };
    for offset in 0..5 {
        paint_petal(
            mesh,
            blossom.petal(offset),
            status,
            colors,
            1.0,
            alpha,
            offset,
        );
    }
    heart(
        mesh,
        center,
        radius,
        colors,
        status == ProofStatus::Proved,
        alpha,
        1.0,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::proofs::samples;

    #[test]
    fn columns_are_balanced_without_reordering() {
        assert!((balanced(&[10.0, 10.0, 10.0, 10.0], 2) - 20.0).abs() < 0.01);
        assert!((balanced(&[30.0, 10.0, 10.0, 10.0], 2) - 30.0).abs() < 0.01);
        assert!((balanced(&[5.0], 4) - 5.0).abs() < 0.01);
        assert!(balanced(&[], 3).abs() < 0.01);
    }

    #[test]
    fn small_units_are_side_on_blossoms_that_stay_clickable() {
        for count in 1..=3 {
            let report = samples::garden(4, count);
            let layout = Layout::plan(&report, 600.0, 300.0);
            for tile in 0..layout.tiles.len() {
                let petal = layout.petal_center(tile).unwrap();
                assert_eq!(layout.tile_at(petal), Some(tile), "{count} petals");
            }
        }
    }

    #[test]
    fn portraits_and_bare_boughs_stay_in_their_rectangle() {
        let colors = Petals::new(&crate::gui::theme::LIGHT, false);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::splat(70.0));
        let report = samples::auction();
        for (unit, entry) in report.units.iter().enumerate() {
            let mut mesh = Mesh::default();
            portrait(&mut mesh, rect, &report, unit, 0, &colors);
            assert!(
                rect.expand(4.0).contains_rect(mesh.calc_bounds()),
                "{}",
                entry.name
            );
        }
        let mut mesh = Mesh::default();
        let wide = Rect::from_min_size(Pos2::ZERO, Vec2::new(500.0, 120.0));
        winter(&mut mesh, wide, &colors);
        assert!(wide.expand(8.0).contains_rect(mesh.calc_bounds()));
    }

    #[test]
    fn rings_hold_every_petal_and_grow_outward() {
        for count in [0, 1, 5, 8, 9, 13, 14, 26, 27, 80, 400, 5_000] {
            let rings = rings(count);
            assert_eq!(rings.iter().sum::<usize>(), count, "{count}");
            assert!(rings.iter().all(|ring| *ring > 0));
            assert!(rings.is_sorted(), "{count}: {rings:?}");
        }
        assert_eq!(rings(5), [5], "five facts make a cherry blossom");
    }

    #[test]
    fn every_petal_is_found_under_its_own_middle() {
        for report in [samples::garden(40, 7), samples::savings()] {
            let layout = Layout::plan(&report, 720.0, 420.0);
            assert_eq!(layout.tiles.len(), report.totals.all());
            for tile in 0..layout.tiles.len() {
                let middle = layout.petal_center(tile).unwrap();
                assert_eq!(layout.tile_at(middle), Some(tile));
                let (unit, obligation) = layout.tiles[tile];
                assert_eq!(layout.blossom_of(tile).unwrap().unit, unit);
                assert!(report.obligation(unit, obligation).is_some());
                assert!(layout.outline(tile).len() > 6);
            }
            assert_eq!(layout.tile_at(Pos2::new(-50.0, -50.0)), None);
        }
    }

    #[test]
    fn layouts_fit_their_width_and_keep_families_together() {
        let report = samples::garden(60, 9);
        for width in [280.0, 520.0, 760.0, 1400.0] {
            let layout = Layout::plan(&report, width, 420.0);
            for blossom in &layout.blossoms {
                assert!(blossom.center.x - blossom.radius >= 0.0);
                assert!(blossom.center.x + blossom.radius <= width + 1.0, "{width}");
                assert!(blossom.center.y + blossom.radius <= layout.size.y);
            }
            assert_eq!(layout.beds.len(), report.groups().len());
            let covered = layout
                .beds
                .iter()
                .map(|bed| bed.blossoms.len())
                .sum::<usize>();
            assert_eq!(covered, report.units.len());
        }
    }

    #[test]
    fn five_thousand_petals_lay_out_and_paint_quickly() {
        let report = samples::garden(1_000, 5);
        assert_eq!(report.totals.all(), 5_000);
        let started = std::time::Instant::now();
        let layout = Layout::plan(&report, 760.0, 560.0);
        let mut mesh = Mesh::default();
        let colors = Petals::new(&crate::gui::theme::LIGHT, false);
        layout.paint(&mut mesh, Vec2::ZERO, &report, &colors, &|_| true, None);
        assert!(mesh.is_valid());
        assert!(mesh.vertices.len() < 400_000, "{}", mesh.vertices.len());
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn statuses_differ_in_shape_not_only_in_color() {
        let colors = Petals::new(&crate::gui::theme::LIGHT, false);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::splat(24.0));
        let shapes = ProofStatus::ALL.map(|status| {
            let mut mesh = Mesh::default();
            emblem(&mut mesh, rect, status, &colors);
            assert!(mesh.is_valid() && !mesh.is_empty());
            (mesh.vertices.len(), mesh.calc_bounds().height())
        });
        for (index, shape) in shapes.iter().enumerate() {
            assert!(!shapes[index + 1..].contains(shape), "{shapes:?}");
        }
    }

    #[test]
    fn a_bloom_wave_starts_closed_and_ends_at_the_settled_garden() {
        let report = samples::savings();
        let layout = Layout::plan(&report, 720.0, 420.0);
        let colors = Petals::new(&crate::gui::theme::DARK, true);
        let paint = |bloom| {
            let mut mesh = Mesh::default();
            layout.paint(&mut mesh, Vec2::ZERO, &report, &colors, &|_| true, bloom);
            mesh
        };
        let settled = paint(None);
        assert!(paint(Some(0.0)).vertices.len() < settled.vertices.len());
        assert_eq!(
            paint(Some(BLOOM_SECONDS + 0.5)).vertices.len(),
            settled.vertices.len()
        );
    }

    #[test]
    fn filtered_petals_fade_without_moving() {
        let report = samples::savings();
        let layout = Layout::plan(&report, 720.0, 420.0);
        let colors = Petals::new(&crate::gui::theme::LIGHT, false);
        let mut bright = Mesh::default();
        layout.paint(&mut bright, Vec2::ZERO, &report, &colors, &|_| true, None);
        let mut dim = Mesh::default();
        layout.paint(&mut dim, Vec2::ZERO, &report, &colors, &|_| false, None);
        let alpha = |mesh: &Mesh| {
            mesh.vertices
                .iter()
                .map(|vertex| u64::from(vertex.color.a()))
                .sum::<u64>()
        };
        assert!(alpha(&dim) < alpha(&bright));
    }

    #[test]
    fn sprigs_and_emblems_paint_around_their_center() {
        let colors = Petals::new(&crate::gui::theme::LIGHT, false);
        let mut mesh = Mesh::default();
        sprig(
            &mut mesh,
            Pos2::new(30.0, 30.0),
            20.0,
            ProofStatus::Proved,
            &colors,
            1.0,
        );
        assert!(mesh.calc_bounds().center().distance(Pos2::new(30.0, 30.0)) < 5.0);
        for status in ProofStatus::ALL {
            let (fg, bg) = Petals::legend(&crate::gui::theme::LIGHT, status);
            assert_ne!(fg, bg);
        }
    }
}
