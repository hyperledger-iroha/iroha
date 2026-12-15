//! Monte-Carlo qualification of the decoder against simulated cameras.
//!
//! `cargo run --release -p iroha_petal --example qualify -- [trials] [filter] [--verbose] [--threads N]`
//!
//! `--verbose` prints one line per trial (pose and the lanes that decoded); `--threads` runs that
//! many trials at once (default: every core).
//!
//! Columns: frames with any lane, frames with lane `D`, field lanes read (of four per frame), turn
//! lanes read (of four per frame), kana lanes read (of four per frame), payload bytes per frame and
//! of them the bytes from the katakana bands, decode time (turn and kana lanes included), and
//! pixels per petal pitch (12.5 canvas units).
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
use iroha_petal::kana::{KanaLane, read_kana};
use iroha_petal::locate::locate;
use iroha_petal::qualify::CameraModel;
use iroha_petal::render::{RenderOptions, render};
use iroha_petal::sim::{CaptureConfig, capture, fit_to_frame, pixels_per_unit};
use iroha_petal::stream::StreamEncoder;
use iroha_petal::turns::read_turns;

/// Lane `D` decoded, field lanes decoded, decode milliseconds, finders located, turn lanes read,
/// kana lanes read, their coded bytes and the actual field and ring atom bytes.
type TrialResult = (bool, usize, f64, bool, usize, usize, usize, usize);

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

fn main() {
    let verbose = std::env::args().any(|a| a == "--verbose");
    let mut threads = std::thread::available_parallelism().map_or(4, usize::from);
    let mut positional = Vec::new();
    let mut args = std::env::args().skip(1).filter(|a| a != "--verbose");
    while let Some(arg) = args.next() {
        if arg == "--threads" {
            threads = args
                .next()
                .and_then(|v| v.parse().ok())
                .filter(|n: &usize| *n > 0)
                .expect("--threads needs a positive count");
        } else {
            positional.push(arg);
        }
    }
    let mut args = positional.into_iter();
    let trials: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(24);
    let filter = args.next();
    let payload: Vec<u8> = (0..900u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 11).to_le_bytes()[0])
        .collect();
    let encoder = StreamEncoder::new(&payload, 2).expect("payload");
    println!(
        "{:<34} {:>6} {:>6} {:>6} {:>6} {:>6} {:>6} {:>6} {:>7} {:>8}",
        "scenario", "any%", "D%", "F%", "T%", "K%", "B/frm", "kanaB", "ms/dec", "px/petal"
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
        let scale_sum = std::sync::Mutex::new(Vec::new());
        let started = Instant::now();
        std::thread::scope(|scope| {
            for _ in 0..threads {
                scope.spawn(|| {
                    while let Some(trial) = next_trial(&next, trials) {
                        let mut rng = Rng(0x1234_5678
                            ^ u64::try_from(trial)
                                .expect("trial fits u64")
                                .wrapping_mul(0x9E37_79B9_7F4A_7C15));
                        let frame = rng.frame();
                        let source = render(
                            &encoder.cells(frame),
                            &RenderOptions {
                                size: 768,
                                supersample: 2,
                                ..RenderOptions::default()
                            },
                        );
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
                        scale_sum.lock().unwrap().push(pixels_per_unit(&config));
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
                        let (kana, kana_bytes) = outcome.as_ref().map_or((0, 0), |frame| {
                            let Some(header) = frame
                                .atom_packets()
                                .first()
                                .map(|p| p.header)
                                .or_else(|| frame.beacon().map(|b| b.header))
                            else {
                                return (0, 0);
                            };
                            let read = read_kana(&image, frame, header, [false; 2]);
                            let mut lanes = 0;
                            let mut bytes = 0;
                            for (lane, result) in
                                KanaLane::ALL.into_iter().zip(read.iter().flatten())
                            {
                                if result.is_some() {
                                    lanes += 1;
                                    bytes += lane.atoms() * 16;
                                }
                            }
                            (lanes, bytes)
                        });
                        let ms = t0.elapsed().as_secs_f64() * 1000.0;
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
                                .map(|p| 16 * p.atoms.len())
                                .sum::<usize>()
                        });
                        if verbose {
                            println!(
                                "  trial {trial}: rot {:.0} tilt ({:.0},{:.0}) -> {:?}",
                                config.rotation_deg,
                                config.tilt_x_deg,
                                config.tilt_y_deg,
                                outcome
                                    .as_ref()
                                    .map(|f| (f.letters(), f.rotation, f.mirrored))
                            );
                        }
                        results
                            .lock()
                            .unwrap()
                            .push((d, fields, ms, located, turns, kana, kana_bytes, base_bytes));
                    }
                });
            }
        });
        let results = results.into_inner().unwrap();
        let scales = scale_sum.into_inner().unwrap();
        let mean_scale = scales.iter().sum::<f64>() / count_as_f64(scales.len().max(1));
        let n = count_as_f64(results.len());
        let pct = |f: &dyn Fn(&TrialResult) -> bool| {
            100.0 * count_as_f64(results.iter().filter(|r| f(r)).count()) / n
        };
        let field_lanes: usize = results.iter().map(|r| r.1).sum();
        let turn_lanes: usize = results.iter().map(|r| r.4).sum();
        let kana_lanes: usize = results.iter().map(|r| r.5).sum();
        let kana_bytes: usize = results.iter().map(|r| r.6).sum();
        let base_bytes = results.iter().map(|r| r.7).sum::<usize>();
        let bytes = count_as_f64(base_bytes + 64 * turn_lanes + kana_bytes) / n;
        println!(
            "{:<34} {:>6.0} {:>6.0} {:>6.0} {:>6.0} {:>6.0} {:>6.0} {:>6.0} {:>7.1} {:>6.1}px  loc {:>3.0}%  ({:.0}s)",
            scenario.name,
            pct(&|r| r.0 || r.1 > 0),
            pct(&|r| r.0),
            25.0 * count_as_f64(field_lanes) / n,
            25.0 * count_as_f64(turn_lanes) / n,
            25.0 * count_as_f64(kana_lanes) / n,
            bytes,
            count_as_f64(kana_bytes) / n,
            results.iter().map(|r| r.2).sum::<f64>() / n,
            mean_scale * 12.5,
            pct(&|r| r.3),
            started.elapsed().as_secs_f64()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            let whole = f64::from(high) * 2_097_152.0 + f64::from(low);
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
