//! Procedural brushwork for the Proofs view: feathered meshes, brush strokes, the kana い ろ は に,
//! the seal 証, the ensō circle and the asanoha ground.
//!
//! The characters are drawn as strokes, so they look the same on every platform and never depend
//! on an installed Japanese font.

use eframe::egui::{Color32, Mesh, Pos2, Rect, Vec2};
use std::f32::consts::TAU;

/// Vermilion (朱) of the seal; distinct from SORA red, which marks refuted obligations.
pub(super) const VERMILION: Color32 = Color32::from_rgb(204, 62, 34);

/// Points of feather outside an antialiased edge.
const FEATHER: f32 = 0.75;

/// Blend two opaque or premultiplied colors.
pub(super) fn mix(from: Color32, to: Color32, amount: f32) -> Color32 {
    from.lerp_to_gamma(to, amount.clamp(0.0, 1.0))
}

/// Overshooting ease-out used by blooms and stamps.
pub(super) fn ease_out_back(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0) - 1.0;
    let overshoot = 1.4;
    1.0 + (overshoot + 1.0) * t * t * t + overshoot * t * t
}

/// A uniform value in `[0, 1)` from two integers (SplitMix64), for deterministic variation.
pub(super) fn jitter(seed: u64, index: u64) -> f32 {
    let mut z = seed
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(index.wrapping_mul(0xD1B5_4A32_D192_ED03))
        .wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    #[allow(clippy::cast_precision_loss)]
    let value = (z >> 40) as f32 / (1_u64 << 24) as f32;
    value
}

fn next_index(mesh: &Mesh) -> u32 {
    u32::try_from(mesh.vertices.len()).unwrap_or(u32::MAX)
}

/// Fill a star-shaped outline around `center` with per-point colors and a feathered edge.
pub(super) fn fill(
    mesh: &mut Mesh,
    center: Pos2,
    center_color: Color32,
    outline: &[(Pos2, Color32)],
) {
    let count = outline.len();
    if count < 3 {
        return;
    }
    let base = next_index(mesh);
    mesh.colored_vertex(center, center_color);
    for (index, (point, color)) in outline.iter().enumerate() {
        let before = outline[(index + count - 1) % count].0;
        let after = outline[(index + 1) % count].0;
        let tangent = after - before;
        let mut normal = Vec2::new(tangent.y, -tangent.x).normalized();
        if normal.dot(*point - center) < 0.0 {
            normal = -normal;
        }
        mesh.colored_vertex(*point - normal * FEATHER * 0.5, *color);
        mesh.colored_vertex(*point + normal * FEATHER * 0.5, Color32::TRANSPARENT);
    }
    #[allow(clippy::cast_possible_truncation)]
    for index in 0..count as u32 {
        let next = (index + 1) % count as u32;
        let (inner, outer) = (base + 1 + index * 2, base + 2 + index * 2);
        let (next_inner, next_outer) = (base + 1 + next * 2, base + 2 + next * 2);
        mesh.add_triangle(base, inner, next_inner);
        mesh.add_triangle(inner, outer, next_outer);
        mesh.add_triangle(inner, next_outer, next_inner);
    }
}

/// A filled feathered circle.
pub(super) fn disc(mesh: &mut Mesh, center: Pos2, radius: f32, color: Color32) {
    glow(mesh, center, radius, color, color);
}

/// A filled circle whose color changes from center to rim.
pub(super) fn glow(mesh: &mut Mesh, center: Pos2, radius: f32, inner: Color32, rim: Color32) {
    if radius <= 0.0 {
        return;
    }
    let steps = segments(radius);
    let outline = (0..steps)
        .map(|step| {
            #[allow(clippy::cast_precision_loss)]
            let angle = step as f32 / steps as f32 * TAU;
            (center + Vec2::angled(angle) * radius, rim)
        })
        .collect::<Vec<_>>();
    fill(mesh, center, inner, &outline);
}

fn segments(radius: f32) -> usize {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let steps = (radius * 1.6) as usize;
    steps.clamp(8, 96)
}

/// One point of a brush stroke: position, half-width and color.
#[derive(Clone, Copy, Debug)]
pub(super) struct Ink {
    pub(super) at: Pos2,
    pub(super) half: f32,
    pub(super) color: Color32,
}

/// Append a feathered strip of varying width. `round` adds round caps.
pub(super) fn stroke(mesh: &mut Mesh, points: &[Ink], round: bool) {
    if points.len() < 2 {
        return;
    }
    let base = next_index(mesh);
    for (index, ink) in points.iter().enumerate() {
        let before = points[index.saturating_sub(1)].at;
        let after = points[(index + 1).min(points.len() - 1)].at;
        let tangent = (after - before).normalized();
        let normal = Vec2::new(-tangent.y, tangent.x);
        let half = ink.half.max(0.05);
        for (offset, color) in [
            (half + FEATHER, Color32::TRANSPARENT),
            (half, ink.color),
            (-half, ink.color),
            (-half - FEATHER, Color32::TRANSPARENT),
        ] {
            mesh.colored_vertex(ink.at + normal * offset, color);
        }
    }
    #[allow(clippy::cast_possible_truncation)]
    for index in 0..(points.len() - 1) as u32 {
        let row = base + index * 4;
        for lane in 0..3 {
            let (a, b) = (row + lane, row + lane + 1);
            let (c, d) = (a + 4, b + 4);
            mesh.add_triangle(a, b, c);
            mesh.add_triangle(b, d, c);
        }
    }
    if round {
        for ink in [points.first(), points.last()].into_iter().flatten() {
            disc(mesh, ink.at, ink.half, ink.color);
        }
    }
}

/// Points of a Catmull-Rom curve through `points`, `steps` per span.
pub(super) fn smooth(points: &[(f32, f32, f32)], steps: usize) -> Vec<(f32, f32, f32)> {
    let last = points.len().saturating_sub(1);
    let mut out = Vec::with_capacity(last * steps + 1);
    for span in 0..last {
        let p0 = points[span.saturating_sub(1)];
        let (p1, p2) = (points[span], points[span + 1]);
        let p3 = points[(span + 2).min(last)];
        for step in 0..steps {
            #[allow(clippy::cast_precision_loss)]
            let t = step as f32 / steps as f32;
            let curve = |a: f32, b: f32, c: f32, d: f32| {
                0.5 * (2.0 * b
                    + (c - a) * t
                    + (2.0 * a - 5.0 * b + 4.0 * c - d) * t * t
                    + (3.0 * b - a - 3.0 * c + d) * t * t * t)
            };
            out.push((
                curve(p0.0, p1.0, p2.0, p3.0),
                curve(p0.1, p1.1, p2.1, p3.1),
                p1.2 + (p2.2 - p1.2) * t,
            ));
        }
    }
    if let Some(end) = points.last() {
        out.push(*end);
    }
    out
}

/// The four kana that number the workflow: the opening of the iroha.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kana {
    I,
    Ro,
    Ha,
    Ni,
}

/// Control points `(x, y, half-width)` in a 100-unit square, one list per brush stroke.
type Glyph = &'static [&'static [(f32, f32, f32)]];

impl Kana {
    pub(super) const ALL: [Self; 4] = [Self::I, Self::Ro, Self::Ha, Self::Ni];

    const fn strokes(self) -> Glyph {
        match self {
            Self::I => &[
                &[
                    (21.0, 22.0, 5.6),
                    (19.0, 42.0, 4.4),
                    (22.0, 62.0, 4.6),
                    (31.0, 78.0, 5.4),
                    (40.0, 73.0, 3.4),
                    (45.0, 62.0, 1.2),
                ],
                &[
                    (64.0, 26.0, 5.4),
                    (74.0, 36.0, 4.6),
                    (80.0, 50.0, 5.0),
                    (82.0, 63.0, 5.8),
                ],
            ],
            Self::Ro => &[&[
                (27.0, 21.0, 4.6),
                (44.0, 20.0, 3.8),
                (66.0, 17.0, 5.6),
                (54.0, 33.0, 3.8),
                (38.0, 48.0, 4.2),
                (23.0, 63.0, 5.4),
                (40.0, 52.0, 3.4),
                (60.0, 46.0, 3.8),
                (77.0, 55.0, 5.0),
                (77.0, 71.0, 5.4),
                (62.0, 84.0, 4.6),
                (40.0, 89.0, 2.0),
            ]],
            Self::Ha => &[
                &[
                    (21.0, 18.0, 5.4),
                    (18.0, 40.0, 4.2),
                    (17.0, 62.0, 4.6),
                    (21.0, 83.0, 5.4),
                    (27.0, 70.0, 1.4),
                ],
                &[(42.0, 36.0, 4.8), (62.0, 36.0, 4.0), (84.0, 32.0, 5.2)],
                &[
                    (64.0, 15.0, 5.2),
                    (65.0, 38.0, 4.2),
                    (66.0, 60.0, 4.6),
                    (62.0, 79.0, 5.2),
                    (50.0, 85.0, 4.6),
                    (43.0, 77.0, 4.0),
                    (52.0, 69.0, 3.8),
                    (68.0, 73.0, 4.4),
                    (85.0, 85.0, 5.4),
                ],
            ],
            Self::Ni => &[
                &[
                    (22.0, 18.0, 5.4),
                    (19.0, 40.0, 4.2),
                    (18.0, 62.0, 4.6),
                    (22.0, 83.0, 5.4),
                    (29.0, 69.0, 1.4),
                ],
                &[(46.0, 31.0, 4.8), (62.0, 32.0, 4.0), (80.0, 29.0, 5.2)],
                &[
                    (45.0, 64.0, 4.2),
                    (47.0, 78.0, 4.4),
                    (62.0, 85.0, 4.8),
                    (86.0, 81.0, 5.6),
                ],
            ],
        }
    }
}

/// The seal character 証 ("proof"), drawn with the even strokes of carved script.
const SEAL: Glyph = &[
    &[(27.0, 8.0, 4.0), (27.0, 15.0, 4.0)],
    &[(8.0, 25.0, 4.0), (46.0, 25.0, 4.0)],
    &[(13.0, 39.0, 4.0), (41.0, 39.0, 4.0)],
    &[(13.0, 52.0, 4.0), (41.0, 52.0, 4.0)],
    &[(13.0, 66.0, 4.0), (41.0, 66.0, 4.0)],
    &[(41.0, 66.0, 4.0), (41.0, 91.0, 4.0)],
    &[(41.0, 91.0, 4.0), (13.0, 91.0, 4.0)],
    &[(13.0, 91.0, 4.0), (13.0, 66.0, 4.0)],
    &[(55.0, 17.0, 4.0), (93.0, 17.0, 4.0)],
    &[(74.0, 17.0, 4.0), (74.0, 88.0, 4.0)],
    &[(74.0, 52.0, 4.0), (91.0, 52.0, 4.0)],
    &[(60.0, 42.0, 4.0), (60.0, 88.0, 4.0)],
    &[(51.0, 89.0, 4.0), (97.0, 89.0, 4.0)],
];

/// Paint one kana inside `rect` in brush strokes.
pub(super) fn kana(mesh: &mut Mesh, rect: Rect, kana: Kana, color: Color32) {
    let unit = rect.width().min(rect.height()) / 100.0;
    let origin = rect.center() - Vec2::splat(50.0 * unit);
    for points in kana.strokes() {
        let ink = smooth(points, 12)
            .into_iter()
            .map(|(x, y, half)| Ink {
                at: origin + Vec2::new(x, y) * unit,
                half: half * unit,
                color,
            })
            .collect::<Vec<_>>();
        stroke(mesh, &ink, true);
    }
}

/// Pose of the seal while it is stamped.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Stamp {
    /// Overall scale; the seal comes down from above the paper.
    pub(super) scale: f32,
    /// Horizontal stretch on impact; the height is divided by it.
    pub(super) squash: f32,
    /// Ink opacity.
    pub(super) opacity: f32,
    /// Radius of the fading ripple as a share of the seal, if visible.
    pub(super) ripple: Option<f32>,
}

/// Seconds the seal takes to fall, press and settle.
pub(super) const STAMP_SECONDS: f32 = 0.75;

/// The stamping motion `elapsed` seconds after it starts; settled before 0 and after the end.
pub(super) fn stamp(elapsed: f32) -> Stamp {
    let settled = Stamp {
        scale: 1.0,
        squash: 1.0,
        opacity: 1.0,
        ripple: None,
    };
    if !(0.0..STAMP_SECONDS).contains(&elapsed) {
        return settled;
    }
    let fall = 0.16;
    if elapsed < fall {
        let t = elapsed / fall;
        return Stamp {
            scale: 1.9 - 0.9 * t * t,
            squash: 1.0,
            opacity: 0.25 + 0.75 * t,
            ripple: None,
        };
    }
    let t = elapsed - fall;
    Stamp {
        squash: 1.0 + 0.22 * (-7.5 * t).exp() * (19.0 * t).cos(),
        ripple: Some(1.0 + t * 2.2),
        ..settled
    }
}

/// How the seal is cut. Seals come in both styles; here they tell who vouches for the proofs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SealFace {
    /// White characters in a red face (白文): checked in this build or here.
    White,
    /// Red characters on bare paper (朱文): a report's own claim.
    Red,
}

/// Paint the vermilion seal 証 around `center`, or its empty outline while `pose` is `None`.
pub(super) fn seal(
    mesh: &mut Mesh,
    center: Pos2,
    size: f32,
    face: SealFace,
    pose: Option<Stamp>,
    paper: Color32,
    faint: Color32,
) {
    let tilt = -0.07_f32;
    let (sin, cos) = tilt.sin_cos();
    let Some(pose) = pose else {
        // An unsealed place: a dashed frame, so emptiness does not depend on color.
        let half = size / 2.0;
        let corners = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
        for side in 0..4 {
            let (ax, ay): (f32, f32) = corners[side];
            let (bx, by): (f32, f32) = corners[(side + 1) % 4];
            for dash in 0..5 {
                #[allow(clippy::cast_precision_loss)]
                let (from, to) = ((dash as f32 + 0.2) / 5.0, (dash as f32 + 0.8) / 5.0);
                let at = |t: f32| {
                    let (x, y) = ((ax + (bx - ax) * t) * half, (ay + (by - ay) * t) * half);
                    center + Vec2::new(x * cos - y * sin, x * sin + y * cos)
                };
                let ink = [from, to].map(|t| Ink {
                    at: at(t),
                    half: 0.7,
                    color: faint,
                });
                stroke(mesh, &ink, true);
            }
        }
        return;
    };
    let color = VERMILION.gamma_multiply(pose.opacity);
    let (sx, sy) = (pose.scale * pose.squash, pose.scale / pose.squash);
    let at = |x: f32, y: f32| {
        let (x, y) = (x * size * sx, y * size * sy);
        center + Vec2::new(x * cos - y * sin, x * sin + y * cos)
    };
    if let Some(ripple) = pose.ripple {
        let fade = (1.0 - (ripple - 1.0) / 1.3).clamp(0.0, 1.0);
        if fade > 0.0 {
            let ring = (0..=64)
                .map(|step| {
                    #[allow(clippy::cast_precision_loss)]
                    let angle = step as f32 / 64.0 * TAU;
                    Ink {
                        at: center + Vec2::angled(angle) * size * 0.62 * ripple,
                        half: 1.6 * fade,
                        color: VERMILION.gamma_multiply(0.5 * fade),
                    }
                })
                .collect::<Vec<_>>();
            stroke(mesh, &ring, false);
        }
    }
    // The face: a rounded square whose edge is slightly worn, like a carved stone.
    let mut outline = Vec::new();
    for corner in 0..4_u8 {
        let start = f32::from(corner) * TAU / 4.0 - TAU / 2.0;
        let (cx, cy) = match corner {
            0 => (-0.38, -0.38),
            1 => (0.38, -0.38),
            2 => (0.38, 0.38),
            _ => (-0.38, 0.38),
        };
        for step in 0..=6_u8 {
            let angle = start + f32::from(step) / 6.0 * TAU / 4.0;
            let worn = 0.12 - 0.014 * jitter(11, u64::from(corner) * 7 + u64::from(step));
            outline.push((at(cx + worn * angle.cos(), cy + worn * angle.sin()), color));
        }
        // Two worn points along the side that follows.
        let along = |t: f32, push: f32| match corner {
            0 => at(-0.38 + 0.76 * t, -0.5 + push),
            1 => at(0.5 - push, -0.38 + 0.76 * t),
            2 => at(0.38 - 0.76 * t, 0.5 - push),
            _ => at(-0.5 + push, 0.38 - 0.76 * t),
        };
        for (index, t) in [0.3_f32, 0.62].into_iter().enumerate() {
            let wear = 0.012 * jitter(23, u64::from(corner) * 2 + index as u64);
            outline.push((along(t, wear), color));
        }
    }
    let carved = match face {
        SealFace::White => {
            fill(mesh, center, color, &outline);
            paper.gamma_multiply(pose.opacity)
        }
        SealFace::Red => color,
    };
    let mut line = |points: &[(f32, f32)], half: f32| {
        let ink = points
            .iter()
            .map(|(x, y)| Ink {
                at: at(*x, *y),
                half: half * size * pose.scale,
                color: carved,
            })
            .collect::<Vec<_>>();
        stroke(mesh, &ink, true);
    };
    // Border, then the character.
    let (rim, border) = match face {
        SealFace::White => (0.425, 0.011),
        SealFace::Red => (0.465, 0.034),
    };
    line(
        &[
            (-rim, -rim),
            (rim, -rim),
            (rim, rim),
            (-rim, rim),
            (-rim, -rim),
        ],
        border,
    );
    for points in SEAL {
        let scaled = points
            .iter()
            .map(|(x, y, _)| ((x / 100.0 - 0.51) * 0.70, (y / 100.0 - 0.495) * 0.70))
            .collect::<Vec<_>>();
        line(&scaled, 0.028);
    }
}

/// Paint an ensō: a brush circle inked for `share` of its sweep, the rest left as a dry trace.
pub(super) fn enso(
    mesh: &mut Mesh,
    center: Pos2,
    radius: f32,
    share: f32,
    ink: [Color32; 2],
    trace: Color32,
) {
    // The circle stays open, as an ensō does: it starts at the lower left and stops short of it.
    let start = TAU * 0.36;
    let sweep = TAU * 0.93;
    let width = radius * 0.115;
    let bristles = 11_u8;
    let mut arc = |from: f32, to: f32, offset: f32, half: f32, colors: [Color32; 2]| {
        if to - from < 0.002 {
            return;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let steps = ((to - from) * 150.0) as usize + 4;
        let points = (0..=steps)
            .map(|step| {
                #[allow(clippy::cast_precision_loss)]
                let t = from + (to - from) * step as f32 / steps as f32;
                // Ink-laden at the start, lifting toward the end.
                let pressure = 1.0 - 0.42 * t;
                let taper = ((to - t) / 0.02).clamp(0.0, 1.0).sqrt();
                let wobble = 1.0 + 0.012 * (t * 13.0).sin() - 0.02 * (t - 0.4) * (t - 0.4);
                let angle = start + sweep * t;
                Ink {
                    at: center + Vec2::angled(angle) * (radius * wobble + offset * pressure),
                    half: (half * pressure * (0.35 + 0.65 * taper)).max(0.25),
                    color: mix(colors[0], colors[1], t),
                }
            })
            .collect::<Vec<_>>();
        stroke(mesh, &points, true);
    };
    for bristle in 0..bristles {
        let lane = f32::from(bristle) / f32::from(bristles - 1) - 0.5;
        let seed = u64::from(bristle);
        // The unproved remainder: thin separate bristle marks.
        if share < 1.0 && bristle % 3 == 1 {
            let from = (share + 0.015).min(1.0);
            let to = 0.97 + 0.03 * jitter(5, seed);
            arc(from, to, lane * width * 1.9, 0.55, [trace, trace]);
        }
        // Every bristle runs dry at its own point near the end of the inked part.
        let dry = 0.10 * jitter(3, seed) * (1.0 - 1.6 * lane.abs()).clamp(0.15, 1.0);
        let to = (share * (1.0 - dry)).min(1.0);
        let from = 0.006 * jitter(7, seed);
        arc(from, to, lane * width * 1.75, width * 0.135, ink);
    }
}

/// Faint asanoha (hemp-leaf) lines over `rect`, fading out with distance from `focus`.
pub(super) fn asanoha(
    mesh: &mut Mesh,
    rect: Rect,
    cell: f32,
    focus: Pos2,
    reach: f32,
    color: Color32,
) {
    let height = cell * 3.0_f32.sqrt() / 2.0;
    let shade = |point: Pos2| {
        let fade = 1.0 - (point.distance(focus) / reach).clamp(0.0, 1.0);
        color.gamma_multiply(fade * fade)
    };
    let mut line = |a: Pos2, b: Pos2| {
        if !rect.contains(a) || !rect.contains(b) {
            return;
        }
        let (from, to) = (shade(a), shade(b));
        if from.a() < 2 && to.a() < 2 {
            return;
        }
        stroke(
            mesh,
            &[
                Ink {
                    at: a,
                    half: 0.35,
                    color: from,
                },
                Ink {
                    at: b,
                    half: 0.35,
                    color: to,
                },
            ],
            false,
        );
    };
    #[allow(clippy::cast_possible_truncation)]
    let rows = (rect.height() / height).ceil() as i32 + 1;
    #[allow(clippy::cast_possible_truncation)]
    let columns = (rect.width() / cell).ceil() as i32 + 2;
    for row in 0..rows {
        #[allow(clippy::cast_precision_loss)]
        let y = rect.top() + row as f32 * height;
        for column in -1..columns {
            #[allow(clippy::cast_precision_loss)]
            let x = rect.left() + (column as f32 + if row % 2 == 0 { 0.0 } else { 0.5 }) * cell;
            let a = Pos2::new(x, y);
            let b = Pos2::new(x + cell, y);
            let below = Pos2::new(x + cell / 2.0, y + height);
            let above = Pos2::new(x + cell / 2.0, y - height);
            line(a, b);
            line(a, below);
            line(b, below);
            for apex in [below, above] {
                let heart = a + (b - a) * 0.5 + (apex - (a + (b - a) * 0.5)) / 3.0;
                line(heart, a);
                line(heart, b);
                line(heart, apex);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(mesh: &Mesh) -> Rect {
        mesh.calc_bounds()
    }

    #[test]
    fn every_kana_stays_inside_its_square_and_is_distinct() {
        let rect = Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::splat(100.0));
        let mut sizes = Vec::new();
        for glyph in Kana::ALL {
            let mut mesh = Mesh::default();
            kana(&mut mesh, rect, glyph, Color32::BLACK);
            assert!(mesh.is_valid());
            assert!(rect.expand(1.0).contains_rect(bounds(&mesh)), "{glyph:?}");
            sizes.push(mesh.vertices.len());
        }
        sizes.sort_unstable();
        sizes.dedup();
        assert!(sizes.len() >= 3, "the kana differ");
    }

    #[test]
    fn the_seal_falls_presses_and_settles() {
        assert!(stamp(0.0).scale > 1.5);
        assert!(stamp(0.0).opacity < 0.5);
        let pressed = stamp(0.17);
        assert!(pressed.squash > 1.1, "{pressed:?}");
        assert!(pressed.ripple.is_some());
        for settled in [stamp(-1.0), stamp(STAMP_SECONDS), stamp(60.0)] {
            assert_eq!(settled.scale, 1.0);
            assert_eq!(settled.squash, 1.0);
            assert_eq!(settled.ripple, None);
        }
        let late = stamp(STAMP_SECONDS - 0.01);
        assert!((late.squash - 1.0).abs() < 0.02, "settles without a jump");
    }

    #[test]
    fn a_seal_and_its_empty_place_both_paint_around_their_center() {
        let center = Pos2::new(50.0, 50.0);
        let mut sizes = Vec::new();
        for (face, pose) in [
            (SealFace::White, None),
            (SealFace::White, Some(stamp(9.0))),
            (SealFace::Red, Some(stamp(9.0))),
        ] {
            let mut mesh = Mesh::default();
            seal(
                &mut mesh,
                center,
                40.0,
                face,
                pose,
                Color32::WHITE,
                Color32::GRAY,
            );
            assert!(mesh.is_valid() && !mesh.is_empty());
            assert!(bounds(&mesh).center().distance(center) < 3.0);
            assert!(bounds(&mesh).width() < 60.0);
            sizes.push(mesh.vertices.len());
        }
        assert!(sizes[1] > sizes[2], "only the white face is filled");
    }

    #[test]
    fn an_enso_covers_more_of_its_circle_as_more_is_proved() {
        let paint = |share: f32| {
            let mut mesh = Mesh::default();
            enso(
                &mut mesh,
                Pos2::ZERO,
                80.0,
                share,
                [Color32::RED, Color32::RED],
                Color32::GRAY,
            );
            assert!(mesh.is_valid());
            mesh.vertices
                .iter()
                .filter(|vertex| vertex.color == Color32::RED)
                .count()
        };
        assert_eq!(paint(0.0), 0);
        assert!(paint(0.3) > 0);
        assert!(paint(1.0) > paint(0.3));
    }

    #[test]
    fn asanoha_lines_stay_inside_and_fade_from_the_focus() {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(300.0, 200.0));
        let mut mesh = Mesh::default();
        asanoha(
            &mut mesh,
            rect,
            40.0,
            rect.right_top(),
            160.0,
            Color32::from_black_alpha(200),
        );
        assert!(mesh.is_valid() && !mesh.is_empty());
        assert!(rect.expand(2.0).contains_rect(bounds(&mesh)));
        assert!(
            mesh.vertices
                .iter()
                .all(|vertex| vertex.pos.distance(rect.right_top()) < 220.0),
            "nothing is painted beyond the fade"
        );
    }

    #[test]
    fn curves_pass_through_their_control_points() {
        let points = [(0.0, 0.0, 1.0), (10.0, 5.0, 2.0), (20.0, 0.0, 1.0)];
        let curve = smooth(&points, 8);
        assert_eq!(curve.first(), Some(&points[0]));
        assert_eq!(curve.last(), Some(&points[2]));
        assert!(curve.iter().any(|point| (point.0 - 10.0).abs() < 0.01));
        assert!((ease_out_back(1.0) - 1.0).abs() < 1e-5);
        assert!(ease_out_back(0.7) > 1.0, "overshoots before settling");
        assert!((0..100).all(|index| (0.0..1.0).contains(&jitter(1, index))));
    }

    #[test]
    fn degenerate_shapes_add_nothing() {
        let mut mesh = Mesh::default();
        fill(&mut mesh, Pos2::ZERO, Color32::RED, &[]);
        stroke(&mut mesh, &[], true);
        disc(&mut mesh, Pos2::ZERO, 0.0, Color32::RED);
        assert!(mesh.is_empty());
        assert_eq!(mix(Color32::BLACK, Color32::WHITE, 2.0), Color32::WHITE);
    }
}
