//! Monte-Carlo qualification of the decoder against simulated cameras.
//!
//! `cargo run --release -p iroha_petal --example qualify -- [trials] [filter] [--sender-width N] [--verbose] [--threads N]`
//!
//! `--verbose` prints one line per trial (pose and the lanes that decoded); `--threads` runs that
//! many trials at once (default: every core). `--sender-width` sets the rendered card width
//! in physical pixels (default 768), independently of the simulated camera and framing.
//!
//! `P%` and `K%` count polarity and katakana glyph lanes respectively (two opportunities each
//! per capture, including unreadable and clipped bands). `kana%` combines all four. Each reported
//! band lane must match the displayed frame's header and data bytes. Verification is outside
//! `ms/dec`. `kanaB` is the bands' contribution to payload bytes per frame. `px/petal` and
//! `px/glyph` use the nominal scale at the square's centre for the petal pitch and glyph box.
//! Rows marked `upright` hold the phone upright (the card turned 90° or 270°, ± 15°, in the
//! landscape frame), so the katakana bands above and below the square are in view.
#[path = "support/count.rs"]
mod count;
#[path = "support/floor.rs"]
mod floor;

use count::count_as_f64;
use floor::floor_u64;

#[path = "support/trial.rs"]
mod trial;

use std::sync::atomic::AtomicUsize;
use std::time::Instant;
use trial::next_trial;

use iroha_petal::decode::{DecodeOptions, decode};
use iroha_petal::glyphs::{GLYPH_GRID, STROKE_WIDTH};
use iroha_petal::kana::{KANA_GLYPH_ATOMS, KANA_POLARITY_ATOMS, KanaResult, read_kana};
use iroha_petal::lanes::ATOM_LEN;
use iroha_petal::layout::{CANVAS, KANA_BANDS, KANA_GLYPH_BOX};
use iroha_petal::locate::locate;
use iroha_petal::qualify::CameraModel;
use iroha_petal::render::{RenderOptions, StreamRenderer};
use iroha_petal::sim::{CaptureConfig, capture, fit_to_frame, pixels_per_unit};
use iroha_petal::stream::{LaneData, LaneHeader, StreamEncoder};
use iroha_petal::turns::read_turns;

struct TrialResult {
    d: bool,
    fields: usize,
    ms: f64,
    located: bool,
    turns: usize,
    polarity: u8,
    glyphs: u8,
    base_bytes: usize,
    scale: f64,
}

#[derive(Clone)]
struct Scenario {
    name: String,
    base: CaptureConfig,
    rotate_any: bool,
    tilt_max: f64,
    upright: bool,
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        count_as_f64(self.0 >> 11) / 9_007_199_254_740_992.0
    }
    fn frame(&mut self) -> u16 {
        let frame =
            floor_u64(self.next() * 60_000.0).expect("random frame is finite and nonnegative");
        u16::try_from(frame).expect("random frame is below 60000")
    }

    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        // Preserve the established separate product and addition rounding.
        let offset = (hi - lo) * self.next();
        lo + offset
    }
}

fn scenarios() -> Vec<Scenario> {
    let mut out = Vec::new();
    let mut add = |name: String, base: CaptureConfig, rotate_any: bool, tilt_max: f64| {
        out.push(Scenario {
            name,
            base,
            rotate_any,
            tilt_max,
            upright: false,
        });
    };
    let flat = |w: usize, h: usize, fill: f64, blur: f64, noise: f64| CaptureConfig {
        width: w,
        height: h,
        fill,
        blur_sigma: blur,
        noise,
        ..CaptureConfig::modern()
    };
    add("modern 720p".into(), CaptureConfig::modern(), true, 15.0);
    add("legacy 720p".into(), CaptureConfig::legacy(), true, 15.0);
    add("worst 480p".into(), CaptureConfig::worst(), true, 22.0);
    for fill in [0.5, 0.6, 0.7, 0.8, 0.9] {
        add(
            format!("480p fill {fill:.1} blur1.2 noise5"),
            flat(640, 480, fill, 1.2, 5.0),
            true,
            12.0,
        );
    }
    for blur in [0.7, 1.0, 1.4, 1.8, 2.2] {
        add(
            format!("720p blur {blur:.1} noise5"),
            flat(1280, 720, 0.8, blur, 5.0),
            true,
            12.0,
        );
    }
    for blur in [2.6, 3.2, 4.0] {
        add(
            format!("720p defocus {blur:.1} noise5"),
            flat(1280, 720, 0.8, blur, 5.0),
            true,
            12.0,
        );
    }
    for blur in [2.0, 2.6, 3.2] {
        add(
            format!("480p defocus {blur:.1} noise5"),
            flat(640, 480, 0.8, blur, 5.0),
            true,
            12.0,
        );
    }
    for noise in [3.0, 6.0, 9.0, 13.0] {
        add(
            format!("720p noise {noise:.0} blur1.2"),
            flat(1280, 720, 0.8, 1.2, noise),
            true,
            12.0,
        );
    }
    for tilt in [0.0, 15.0, 25.0, 35.0, 45.0] {
        add(
            format!("720p tilt<={tilt:.0} blur1.2"),
            flat(1280, 720, 0.8, 1.2, 5.0),
            true,
            tilt,
        );
    }
    for fill in [0.6, 0.8] {
        for blur in [1.2, 1.6] {
            out.push(Scenario {
                name: format!("480p upright fill {fill:.1} blur{blur:.1}"),
                base: flat(640, 480, fill, blur, 5.0),
                rotate_any: false,
                tilt_max: 12.0,
                upright: true,
            });
        }
    }
    for name in CameraModel::NAMES {
        let model = CameraModel::named(name).expect("camera");
        out.push(Scenario {
            name: format!("{name} upright"),
            base: model.config,
            rotate_any: false,
            tilt_max: model.tilt_max_deg,
            upright: true,
        });
    }
    out
}

/// Share the camera and payload sequence with the recovery tests.
fn trial_pose(scenario: &Scenario, trial: usize) -> (u16, CaptureConfig) {
    let mut rng = Rng(0x1234_5678
        ^ u64::try_from(trial)
            .expect("trial fits u64")
            .wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let frame = rng.frame();
    let mut config = scenario.base;
    config.seed = u64::try_from(trial)
        .expect("trial fits u64")
        .checked_add(1)
        .expect("camera seed fits u64");
    if scenario.upright {
        let quarter = if rng.next() < 0.5 { 90.0 } else { 270.0 };
        config.rotation_deg = quarter + rng.range(-15.0, 15.0);
    } else if scenario.rotate_any {
        config.rotation_deg = rng.range(0.0, 360.0);
    }
    config.tilt_x_deg = rng.range(-scenario.tilt_max, scenario.tilt_max);
    config.tilt_y_deg = rng.range(-scenario.tilt_max, scenario.tilt_max);
    config.shift = (rng.range(-0.04, 0.04), rng.range(-0.04, 0.04));
    config.gradient_deg = rng.range(0.0, 360.0);
    let config = fit_to_frame(&config, 4.0);
    (frame, config)
}

const DEFAULT_SENDER_WIDTH: usize = 768;

fn test_stream(sender_width: usize) -> (StreamEncoder, StreamRenderer) {
    let payload: Vec<u8> = (0..900u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 11).to_le_bytes()[0])
        .collect();
    let encoder = StreamEncoder::new(&payload, 2).expect("payload");
    let renderer = StreamRenderer::new(&RenderOptions {
        size: sender_width,
        supersample: 2,
        ..RenderOptions::default()
    });
    (encoder, renderer)
}

/// Return polarity and glyph masks, one bit per band. Each simulated exposure shows a
/// single frame, so even a valid lane from a neighbouring frame would be a false read.
fn checked_kana(
    read: &[[Option<KanaResult>; 2]; KANA_BANDS],
    header: LaneHeader,
    expected: &LaneData,
    trial: usize,
) -> [u8; 2] {
    let mut masks = [0; 2];
    for (band, pair) in read.iter().enumerate() {
        for (kind, result) in pair.iter().enumerate() {
            if let Some(result) = result {
                assert_eq!(result.header, header, "trial {trial}, band {band} header");
                assert_eq!(
                    result.result.data, expected.kana[band][kind],
                    "trial {trial}, band {band} data"
                );
                masks[kind] |= 1 << band;
            }
        }
    }
    masks
}

fn main() {
    let verbose = std::env::args().any(|a| a == "--verbose");
    let mut threads = std::thread::available_parallelism().map_or(4, usize::from);
    let mut sender_width = DEFAULT_SENDER_WIDTH;
    let mut positional = Vec::new();
    let mut args = std::env::args().skip(1).filter(|a| a != "--verbose");
    while let Some(arg) = args.next() {
        if arg == "--threads" {
            threads = args
                .next()
                .and_then(|v| v.parse().ok())
                .filter(|n: &usize| *n > 0)
                .expect("--threads needs a positive count");
        } else if arg == "--sender-width" {
            sender_width = args
                .next()
                .and_then(|v| v.parse().ok())
                .filter(|n| (1..=4096).contains(n))
                .expect("--sender-width needs a card width in pixels (1–4096)");
        } else {
            positional.push(arg);
        }
    }
    let mut args = positional.into_iter();
    let trials: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(24);
    let filter = args.next();
    let (encoder, renderer) = test_stream(sender_width);
    let glyph = count_as_f64(sender_width) * f64::from(KANA_GLYPH_BOX) / f64::from(CANVAS);
    let stroke = glyph * f64::from(STROKE_WIDTH) / f64::from(GLYPH_GRID);
    println!("Sender {sender_width} px wide, {glyph:.2} px glyph box, {stroke:.2} px stroke");
    println!(
        "{:<34} {:>6} {:>6} {:>6} {:>6} {:>6} {:>6} {:>6} {:>6} {:>6} {:>7} {:>8} {:>8}",
        "scenario",
        "any%",
        "D%",
        "F%",
        "T%",
        "P%",
        "K%",
        "kana%",
        "B/frm",
        "kanaB",
        "ms/dec",
        "px/petal",
        "px/glyph"
    );
    for scenario in scenarios() {
        if filter
            .as_ref()
            .is_some_and(|f| !scenario.name.contains(f.as_str()))
        {
            continue;
        }
        let next = AtomicUsize::new(0);
        let results = std::sync::Mutex::new(Vec::new());
        let started = Instant::now();
        std::thread::scope(|scope| {
            for _ in 0..threads {
                scope.spawn(|| {
                    while let Some(trial) = next_trial(&next, trials) {
                        let (frame, config) = trial_pose(&scenario, trial);
                        let source = renderer.render(&encoder.cells(frame));
                        let image = capture(&source, &config);
                        let located = locate(&image).is_some();
                        let t0 = Instant::now();
                        let outcome = decode(&image, &DecodeOptions::default());
                        let turns = outcome.as_ref().map_or(0, |frame| {
                            read_turns(&image, frame, [false; 4])
                                .iter()
                                .filter(|t| t.is_some())
                                .count()
                        });
                        let kana = outcome.as_ref().ok().and_then(|frame| {
                            let header = frame
                                .atom_packets()
                                .first()
                                .map(|p| p.header)
                                .or_else(|| frame.beacon().map(|b| b.header))?;
                            Some(read_kana(&image, frame, header, [false; KANA_BANDS]))
                        });
                        let ms = t0.elapsed().as_secs_f64() * 1000.0;
                        let [polarity, glyphs] = kana.as_ref().map_or([0; 2], |read| {
                            let header = LaneHeader { tag: encoder.meta().tag(), frame };
                            checked_kana(read, header, &encoder.lane_data(frame), trial)
                        });
                        let (d, fields) = outcome.as_ref().map_or((false, 0), |frame| {
                            (
                                frame.d.is_some(),
                                frame.fields.iter().filter(|f| f.is_some()).count(),
                            )
                        });
                        let base_bytes = outcome.as_ref().map_or(0, |frame| {
                            frame
                                .atom_packets()
                                .iter()
                                .map(|p| ATOM_LEN * p.atoms.len())
                                .sum::<usize>()
                        });
                        if verbose {
                            println!(
                                "  trial {trial}: rot {:.0} tilt ({:.0},{:.0}) -> {:?} P1P0={polarity:02b} K1K0={glyphs:02b}",
                                config.rotation_deg,
                                config.tilt_x_deg,
                                config.tilt_y_deg,
                                outcome
                                    .as_ref()
                                    .map(|f| (f.letters(), f.rotation, f.mirrored))
                            );
                        }
                        let scale = pixels_per_unit(&config);
                        results.lock().unwrap().push(TrialResult {
                            d, fields, ms, located, turns, polarity, glyphs, base_bytes, scale,
                        });
                    }
                });
            }
        });
        let results = results.into_inner().unwrap();
        let mean_scale =
            results.iter().map(|r| r.scale).sum::<f64>() / count_as_f64(results.len().max(1));
        let n = count_as_f64(results.len());
        let pct = |f: &dyn Fn(&TrialResult) -> bool| {
            100.0 * count_as_f64(results.iter().filter(|r| f(r)).count()) / n
        };
        let field_lanes: usize = results.iter().map(|r| r.fields).sum();
        let turn_lanes: usize = results.iter().map(|r| r.turns).sum();
        let polarity: usize = results
            .iter()
            .map(|r| r.polarity.count_ones() as usize)
            .sum();
        let glyphs: usize = results.iter().map(|r| r.glyphs.count_ones() as usize).sum();
        let kana_bytes = ATOM_LEN * (polarity * KANA_POLARITY_ATOMS + glyphs * KANA_GLYPH_ATOMS);
        let base_bytes = results.iter().map(|r| r.base_bytes).sum::<usize>();
        let bytes = count_as_f64(base_bytes + 64 * turn_lanes + kana_bytes) / n;
        println!(
            "{:<34} {:>6.0} {:>6.0} {:>6.0} {:>6.0} {:>6.1} {:>6.1} {:>6.1} {:>6.0} {:>6.0} {:>7.1} {:>6.1}px {:>6.1}px  loc {:>3.0}%  ({:.0}s)",
            scenario.name,
            pct(&|r| r.d || r.fields > 0),
            pct(&|r| r.d),
            25.0 * count_as_f64(field_lanes) / n,
            25.0 * count_as_f64(turn_lanes) / n,
            50.0 * count_as_f64(polarity) / n,
            50.0 * count_as_f64(glyphs) / n,
            25.0 * count_as_f64(polarity + glyphs) / n,
            bytes,
            count_as_f64(kana_bytes) / n,
            results.iter().map(|r| r.ms).sum::<f64>() / n,
            mean_scale * 12.5,
            mean_scale * f64::from(KANA_GLYPH_BOX),
            pct(&|r| r.located),
            started.elapsed().as_secs_f64()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cameras in the paired decoder study in §8 of the Petal Stream spec.
    fn recovery_scenarios() -> [Scenario; 8] {
        let flat = |width, height, blur_sigma, noise| CaptureConfig {
            width,
            height,
            blur_sigma,
            noise,
            fill: 0.8,
            ..CaptureConfig::modern()
        };
        let profiles = [
            CaptureConfig::worst(),
            flat(640, 480, 1.2, 5.0),
            flat(640, 480, 1.4, 6.0),
            flat(1280, 720, 2.2, 5.0),
            flat(1280, 720, 2.6, 5.0),
            CaptureConfig {
                blur_sigma: 1.8,
                ..CaptureConfig::legacy()
            },
            CaptureConfig::legacy(),
            CaptureConfig::legacy(),
        ];
        core::array::from_fn(|i| Scenario {
            name: format!("recovery {i}"),
            base: profiles[i],
            upright: i != 7,
            rotate_any: i == 7,
            tilt_max: if i == 0 { 22.0 } else { 15.0 },
        })
    }

    /// Count only lanes matching all displayed bytes. Rows are F, T, P
    /// and K, with one bit per sector or band.
    fn checked_reads(
        encoder: &StreamEncoder,
        renderer: &StreamRenderer,
        scenario: &Scenario,
        trial: usize,
    ) -> [u8; 4] {
        let (frame, config) = trial_pose(scenario, trial);
        let image = capture(&renderer.render(&encoder.cells(frame)), &config);
        let mut masks = [0; 4];
        let Ok(decoded) = decode(&image, &DecodeOptions::default()) else {
            return masks;
        };
        let Some(header) = decoded
            .atom_packets()
            .first()
            .map(|p| p.header)
            .or_else(|| decoded.beacon().map(|b| b.header))
        else {
            return masks;
        };
        let expected = encoder.lane_data(frame);
        let turns = read_turns(&image, &decoded, [false; 4]);
        for (s, turn) in turns.iter().enumerate() {
            if let Some(field) = &decoded.fields[s] {
                assert_eq!(field.data, expected.fields[s], "trial {trial}, F{s}");
                masks[0] |= 1 << s;
            }
            if let Some(turn) = turn {
                assert_eq!(turn.data, expected.turns[s], "trial {trial}, T{s}");
                masks[1] |= 1 << s;
            }
        }
        let read = read_kana(&image, &decoded, header, [false; KANA_BANDS]);
        let displayed = LaneHeader {
            tag: encoder.meta().tag(),
            frame,
        };
        [masks[2], masks[3]] = checked_kana(&read, displayed, &expected, trial);
        masks
    }

    #[test]
    fn kana_masks_distinguish_polarity_from_glyphs_and_check_the_displayed_lane() {
        let encoder = StreamEncoder::new(&[7; 128], 2).unwrap();
        let header = LaneHeader {
            tag: encoder.meta().tag(),
            frame: 42,
        };
        let expected = encoder.lane_data(header.frame);
        let lane = |data: &[u8]| KanaResult {
            header,
            result: iroha_petal::decode::LaneResult {
                data: data.to_vec(),
                corrected: 0,
                erasures: 0,
            },
        };
        let mut read = [
            [Some(lane(&expected.kana[0][0])), None],
            [None, Some(lane(&expected.kana[1][1]))],
        ];
        let check = |read: &_| checked_kana(read, header, &expected, 1);
        assert_eq!(check(&read), [0b01, 0b10]);
        read[1][1] = None;
        assert_eq!(check(&read), [0b01, 0]);
        let mut wrong = lane(&expected.kana[1][1]);
        wrong.header.frame += 1;
        read[1][1] = Some(wrong);
        assert!(std::panic::catch_unwind(|| check(&read)).is_err());
        read[1][1] = Some(lane(&expected.kana[0][1]));
        assert!(std::panic::catch_unwind(|| check(&read)).is_err());
    }

    #[test]
    fn upright_resolution_sweep_pairs_the_same_pose_across_fill_and_blur() {
        let mut count = 0;
        let mut rotation = None;
        for profile in scenarios()
            .iter()
            .filter(|s| s.name.starts_with("480p upright"))
        {
            assert!(profile.upright);
            assert_eq!((profile.base.width, profile.base.height), (640, 480));
            let (_, camera) = trial_pose(profile, 0);
            let angle = camera.rotation_deg.to_bits();
            assert_eq!(*rotation.get_or_insert(angle), angle);
            count += 1;
        }
        assert_eq!(count, 4);
    }

    #[test]
    fn sender_resolution_changes_the_raster_at_a_fixed_camera_pose() {
        let profile = scenarios()
            .into_iter()
            .find(|s| s.name == "480p upright fill 0.8 blur1.2")
            .expect("480p profile");
        let trial = 8;
        let (frame, _) = trial_pose(&profile, trial);
        for width in [160, 320] {
            let (encoder, renderer) = test_stream(width);
            let source = renderer.render(&encoder.cells(frame));
            assert_eq!(source.width, width);
            assert_eq!(source.height, iroha_petal::render::card_height_px(width));
            let [fields, _, polarity, glyphs] = checked_reads(&encoder, &renderer, &profile, trial);
            // The square still provides data at subpixel stroke widths.
            assert_ne!(fields, 0);
            if width == 320 {
                assert_eq!([polarity, glyphs], [0b11, 0b11]);
            }
        }
    }

    #[test]
    fn small_blurred_glyphs_recover_on_both_sides_of_the_card() {
        let (encoder, renderer) = test_stream(DEFAULT_SENDER_WIDTH);
        let profile = scenarios()
            .into_iter()
            .find(|s| s.name == "480p upright fill 0.6 blur1.6")
            .expect("480p profile");
        // Both poses previously read only the polarity bits. Check every
        // recovered byte and the band that was missed on each side.
        for (trial, band) in [(862, 0), (863, 1)] {
            let [_, _, polarity, glyphs] = checked_reads(&encoder, &renderer, &profile, trial);
            assert_eq!(polarity, 0b11);
            assert_ne!(glyphs & (1 << band), 0);
        }
    }

    #[test]
    fn tiny_glyphs_survive_moderate_blur_with_the_same_polarity() {
        let (encoder, renderer) = test_stream(DEFAULT_SENDER_WIDTH);
        let mut profile = Scenario {
            name: "tiny glyphs".into(),
            base: CaptureConfig {
                width: 640,
                height: 480,
                fill: 0.6,
                blur_sigma: 1.2,
                noise: 5.0,
                ..CaptureConfig::modern()
            },
            rotate_any: false,
            tilt_max: 12.0,
            upright: true,
        };
        // A 6.46 px glyph box. The full-tile classifier missed both K words.
        let sharp = checked_reads(&encoder, &renderer, &profile, 1);
        assert_eq!([sharp[2], sharp[3]], [0b11, 0b11]);
        // The paired read now recovers both glyph words at the heavier blur,
        // including a pose where only the two polarity words used to verify.
        profile.base.blur_sigma = 1.6;
        for trial in [1, 12] {
            let soft = checked_reads(&encoder, &renderer, &profile, trial);
            assert_eq!([soft[2], soft[3]], [0b11, 0b11]);
        }
        // The optical fit recovers the missing first band on this pose.
        let recovered = checked_reads(&encoder, &renderer, &profile, 13_107);
        assert_eq!([recovered[2], recovered[3]], [0b11, 0b11]);
        let partial = checked_reads(&encoder, &renderer, &profile, 10);
        assert_eq!([partial[2], partial[3]], [0b11, 0b01]);
        // Both polarities can still pass when neither glyph word verifies.
        profile.base.blur_sigma = 1.8;
        let unresolved = checked_reads(&encoder, &renderer, &profile, 44);
        assert_eq!([unresolved[2], unresolved[3]], [0b11, 0]);
    }

    #[test]
    fn turn_recovery_at_arbitrary_rotation_and_under_motion_blur() {
        let (encoder, renderer) = test_stream(DEFAULT_SENDER_WIDTH);
        let [.., mut scenario] = recovery_scenarios();
        // Trial 229 at 150.5° originally lost T1. Both T0 and T1 now need
        // the stronger spill correction, while T2 and T3 decode normally.
        assert_eq!(
            checked_reads(&encoder, &renderer, &scenario, 229)[1],
            0b1111
        );
        // With motion the original reader lost T0 and T3 on the legacy
        // camera and all four turns on the second camera.
        scenario.base.blur_sigma = 1.1;
        scenario.base.motion_px = 2.2;
        assert_eq!(
            checked_reads(&encoder, &renderer, &scenario, 409)[1],
            0b1111
        );
        scenario.base = CaptureConfig {
            blur_sigma: 1.2,
            motion_px: 2.8,
            ..CaptureConfig::modern()
        };
        assert_eq!(
            checked_reads(&encoder, &renderer, &scenario, 404)[1],
            0b1111
        );
    }

    #[test]
    fn recovery_under_barrel_distortion_and_arbitrary_rotation() {
        let (encoder, renderer) = test_stream(DEFAULT_SENDER_WIDTH);
        let profiles = recovery_scenarios();
        for (profile, trial, kind, index) in [
            (0, 135, 0, 2),
            (0, 152, 0, 2),
            (0, 166, 0, 2),
            (0, 138, 2, 1),
            (7, 124, 1, 1),
            (7, 148, 1, 2),
            (7, 230, 1, 1),
        ] {
            let reads = checked_reads(&encoder, &renderer, &profiles[profile], trial);
            assert_ne!(reads[kind] & (1 << index), 0, "trial {trial}");
        }
    }

    #[test]
    fn weak_glyphs_reuse_coarse_samples_and_preserve_smaller_sender_reads() {
        let profiles = scenarios();
        for (width, name, trial) in [
            // At 60% fill trial 2 needs both scores. Trial 20 falls below
            // the first 6×6 threshold and needs the neighbour score alone.
            (768, "480p upright fill 0.6 blur1.6", 2),
            (768, "480p upright fill 0.6 blur1.6", 20),
            // The same correction can still recover a 480 px sender.
            (480, "480p upright fill 0.6 blur1.6", 13_031),
            // Small-sender cases at both fills that require the first score with uniform sampling.
            (320, "480p upright fill 0.6 blur1.2", 1621),
            (320, "480p upright fill 0.8 blur1.6", 1621),
        ] {
            let (encoder, renderer) = test_stream(width);
            let profile = profiles.iter().find(|s| s.name == name).unwrap();
            let [_, _, polarity, glyphs] = checked_reads(&encoder, &renderer, profile, trial);
            assert_eq!(polarity & glyphs & 1, 1, "{width} {name} trial {trial}");
        }
    }

    #[test]
    fn narrow_sender_recovers_both_sides_under_heavy_blur() {
        let (encoder, renderer) = test_stream(320);
        let profile = scenarios()
            .into_iter()
            .find(|s| s.name == "480p upright fill 0.6 blur1.6")
            .unwrap();
        // Keep all SDKs on the same raw 640 × 480 Y plane, including
        // readers with no optical simulator. Only P0 and P1 used to verify.
        let (counter, config) = trial_pose(&profile, 1);
        assert_eq!(counter, 41881);
        let image = capture(&renderer.render(&encoder.cells(counter)), &config);
        let fixture = include_bytes!("../../../fixtures/petal/narrow_320_480p.y");
        assert!(image.data.as_slice() == fixture);
        let [_, _, p, k] = checked_reads(&encoder, &renderer, &profile, 1);
        assert_eq!((p, k), (3, 3));
        for (trial, band) in [(0, 1), (2, 0)] {
            let [_, _, polarity, glyphs] = checked_reads(&encoder, &renderer, &profile, trial);
            assert_eq!(polarity, 0b11);
            assert_ne!(glyphs & (1 << band), 0);
        }
    }

    #[test]
    #[ignore = "480 paired 480p poses, run in release mode"]
    fn glyph_recovery_at_480p() {
        let profiles = scenarios();
        for (width, minimum) in [
            (
                DEFAULT_SENDER_WIDTH,
                [(120, 120), (120, 119), (119, 103), (119, 95)],
            ),
            (320, [(120, 120), (120, 120), (119, 103), (119, 90)]),
        ] {
            let (encoder, renderer) = test_stream(width);
            std::thread::scope(|scope| {
                for (name, (min_p, min_k)) in [
                    "480p upright fill 0.6 blur1.2",
                    "480p upright fill 0.6 blur1.6",
                    "480p upright fill 0.8 blur1.2",
                    "480p upright fill 0.8 blur1.6",
                ]
                .into_iter()
                .zip(minimum)
                {
                    let profile = profiles
                        .iter()
                        .find(|s| s.name == name)
                        .expect("480p profile");
                    let (encoder, renderer) = (&encoder, &renderer);
                    scope.spawn(move || {
                        let mut polarity = 0;
                        let mut glyphs = 0;
                        for trial in 0..60 {
                            let [_, _, p, k] = checked_reads(encoder, renderer, profile, trial);
                            polarity += p.count_ones();
                            glyphs += k.count_ones();
                        }
                        assert!(
                            polarity >= min_p,
                            "{width}px {name} recovered {polarity} polarity lanes"
                        );
                        assert!(
                            glyphs >= min_k,
                            "{width}px {name} recovered {glyphs} glyph lanes"
                        );
                    });
                }
            });
        }
    }

    fn narrow_stream() -> (StreamEncoder, StreamRenderer) {
        let mut rng = iroha_petal::prng::Xorshift32::new(20_261_215);
        let payload: Vec<_> = (0..15_411).map(|_| rng.next_byte()).collect();
        let encoder = StreamEncoder::new(&payload, 2).unwrap();
        let renderer = StreamRenderer::new(&RenderOptions {
            size: 320,
            supersample: 2,
            ..RenderOptions::default()
        });
        (encoder, renderer)
    }

    fn narrow_scenario(camera: CaptureConfig) -> Scenario {
        Scenario {
            name: "480p narrow glyphs with heavy blur".into(),
            base: CaptureConfig {
                width: 640,
                height: 480,
                fill: 0.6,
                blur_sigma: 1.6,
                ..camera
            },
            rotate_any: false,
            tilt_max: 12.0,
            upright: true,
        }
    }

    #[test]
    fn narrow_sender_recovers_both_glyphs_with_older_optics() {
        let (encoder, renderer) = narrow_stream();
        let scenario = narrow_scenario(CaptureConfig::legacy());
        let (counter, config) = trial_pose(&scenario, 6182);
        assert_eq!(counter, 36937);
        let image = capture(&renderer.render(&encoder.cells(counter)), &config);
        let fixture = include_bytes!("../../../fixtures/petal/narrow_320_legacy.y");
        assert!(image.data.as_slice() == fixture);
        let [_, _, p, k] = checked_reads(&encoder, &renderer, &scenario, 6182);
        assert_eq!((p, k), (3, 3));
    }

    #[test]
    #[ignore = "200 heavy-blur captures on a separate stream, run in release mode"]
    fn narrow_glyphs_with_older_camera_optics() {
        let (encoder, renderer) = narrow_stream();
        for (camera, min_p, min_k) in [
            (
                CaptureConfig {
                    noise: 5.0,
                    ..CaptureConfig::modern()
                },
                200,
                200,
            ),
            (CaptureConfig::legacy(), 197, 162),
        ] {
            let scenario = narrow_scenario(camera);
            let (mut polarity, mut glyphs) = (0, 0);
            for trial in 6100..6200 {
                let [_, _, p, k] = checked_reads(&encoder, &renderer, &scenario, trial);
                polarity += p.count_ones();
                glyphs += k.count_ones();
            }
            assert!(polarity >= min_p, "recovered {polarity} polarity lanes");
            assert!(glyphs >= min_k, "recovered {glyphs} glyph lanes");
        }
    }

    #[test]
    #[ignore = "1,920 full camera simulations, run in release mode"]
    fn recovery_matrix() {
        let (encoder, renderer) = test_stream(DEFAULT_SENDER_WIDTH);
        let profiles = recovery_scenarios();
        for (first, minimum) in [
            (120, [3822, 916, 1807, 1479]),
            (240, [3813, 881, 1816, 1478]),
        ] {
            let totals: [u32; 4] = std::thread::scope(|scope| {
                // Spawn every camera before joining any of them.
                let workers = profiles.each_ref().map(|profile| {
                    scope.spawn(|| {
                        let mut counts = [0_u32; 4];
                        for trial in first..first + 120 {
                            let reads = checked_reads(&encoder, &renderer, profile, trial);
                            for (count, mask) in counts.iter_mut().zip(reads) {
                                *count += mask.count_ones();
                            }
                        }
                        counts
                    })
                });
                workers.into_iter().fold([0; 4], |total, worker| {
                    let counts = worker.join().unwrap();
                    core::array::from_fn(|i| total[i] + counts[i])
                })
            });
            println!("Trials {first}..{} [F,T,P,K] {totals:?}", first + 120);
            for (got, want) in totals.into_iter().zip(minimum) {
                assert!(got >= want, "{got} lanes, need at least {want}");
            }
        }
    }

    #[test]
    fn random_stream_and_frame_selection_preserve_exact_samples() {
        let mut rng = Rng(0x1234_5678);
        let mut state = 0x1234_5678_u64;
        for _ in 0..1000 {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let high = u32::try_from(state >> 32).unwrap();
            let low = u32::try_from((state >> 11) & 0x1F_FFFF).unwrap();
            let whole = f64::from(high).mul_add(2_097_152.0, f64::from(low));
            let expected = whole / 9_007_199_254_740_992.0;
            assert_eq!(rng.next().to_bits(), expected.to_bits());
        }
        let mut rng = Rng(0x1234_5678);
        for expected in [47590, 32141, 2261, 6379, 19654, 36929, 29392, 34167] {
            assert_eq!(rng.frame(), expected);
        }
    }

    #[test]
    fn random_ranges_keep_separate_rounding_and_one_draw() {
        let mut actual = Rng(0x1234_5678);
        let mut reference = Rng(0x1234_5678);
        for (lo, hi) in [(-22.0, 22.0), (-0.04, 0.04), (0.0, 360.0)] {
            let product = (hi - lo) * reference.next();
            let expected = lo + product;
            assert_eq!(actual.range(lo, hi).to_bits(), expected.to_bits());
            assert_eq!(actual.0, reference.0);
        }
    }
}
