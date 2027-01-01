//! Offline commands: AXT issuing, finalized registration packaging and Petal Stream optical
//! handoff.
//!
//! Petal Stream is the animated sakura-petal transport (a storm of petals over a
//! faint `天`, inside dotted rings, with rows of katakana tiles above and below)
//! specified in `specs/petal_stream.md` and implemented by `iroha_petal`.
use crate::{Run, RunContext, cli_output::print_with_optional_text};
use clap::{Args, Subcommand, ValueEnum};
use eyre::{Result, WrapErr, eyre};
use iroha_petal::{
    decode::{DecodeOptions, decode},
    image::Luma,
    kana::{KanaLane, read_kana},
    lanes::Lane,
    qualify::{CameraModel, StreamTrial, TrialOutcome, run_stream_trial},
    render::{RenderOptions, StreamRenderer},
    session::{ScanLimits, ScanPhase, ScanSession},
    stream::{
        AssemblerLimits, DEFAULT_MAX_PAYLOAD_LEN, DLane, MAX_PAYLOAD_LEN, OPENING_FPS, Playback,
        RECOVERY_FPS, StreamEncoder,
    },
    turns::{observed_turns, read_turns},
};
use norito::derive::JsonSerialize;
use std::{
    fs,
    io::{BufReader, BufWriter},
    path::{Path, PathBuf},
};

const ENCODE_SCHEMA: &str = "iroha.offline.petal.encode.v6";
const DECODE_SCHEMA: &str = "iroha.offline.petal.decode.v6";
const INSPECT_SCHEMA: &str = "iroha.offline.petal.inspect.v6";
const SIMULATE_SCHEMA: &str = "iroha.offline.petal.simulate.v6";
const DEFAULT_SIZE: u32 = 1_024;
const MIN_SIZE: u32 = 256;
const MAX_SIZE: u32 = 4_096;
const DEFAULT_FPS: u16 = 12;
const MAX_FPS: u16 = 30;
const MAX_RENDERED_FRAMES: u16 = 4_096;
const MAX_SIMULATION_TRIALS: u32 = 1_000;

mod axt;
mod registration;

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Verify and package finalized universal-token registration originals for wallet import.
    RegistrationPackage(registration::RegistrationPackageArgs),
    /// Prove and sign AXT spends of one exported source call without network access.
    #[command(subcommand)]
    Axt(axt::AxtCommand),
    /// Petal Stream optical handoff tooling.
    #[command(subcommand)]
    Petal(PetalCommand),
}

impl Command {
    pub(crate) fn allows_fallback_config(&self) -> bool {
        match self {
            Self::Axt(_) | Self::Petal(_) | Self::RegistrationPackage(_) => true,
        }
    }

    #[allow(clippy::unnecessary_wraps)]
    pub(crate) fn preflight_before_operator_key_load(&self) -> Result<()> {
        match self {
            Self::Axt(_) | Self::Petal(_) => Ok(()),
            Self::RegistrationPackage(args) => args.preflight(),
        }
    }
}

impl Run for Command {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            Self::Axt(command) => command.run(context),
            Self::Petal(command) => Run::run(command, context),
            Self::RegistrationPackage(args) => args.run(context),
        }
    }
}

#[derive(Subcommand, Debug)]
pub enum PetalCommand {
    /// Encode a payload into a stream of Petal frames (PNG sequence or animated GIF).
    Encode(EncodeArgs),
    /// Reassemble a payload from a directory of rendered or captured PNG frames.
    Decode(DecodeArgs),
    /// Report which lanes of one PNG frame decode.
    Inspect(InspectArgs),
    /// Play a stream on a simulated screen and camera and report completion times.
    Simulate(SimulateArgs),
}

impl Run for PetalCommand {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            Self::Encode(args) => args.run(context),
            Self::Decode(args) => args.run(context),
            Self::Inspect(args) => args.run(context),
            Self::Simulate(args) => args.run(context),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum EncodeFormat {
    /// One PNG per frame (`frame_0000.png`, …).
    Png,
    /// One looping animated GIF (`stream.gif`); requires the `offline-visual-codecs` feature.
    Gif,
}

impl std::fmt::Display for EncodeFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Png => f.write_str("png"),
            Self::Gif => f.write_str("gif"),
        }
    }
}

#[derive(Args, Debug, Clone)]
pub struct EncodeArgs {
    /// Payload file to stream.
    #[arg(long, value_name = "PATH")]
    input: PathBuf,
    /// Output directory for the frames and `manifest.json`.
    #[arg(long, value_name = "DIR")]
    output: PathBuf,
    /// Payload kind byte carried in the beacon (KAGEMUSHA wallet V1 envelope tags: 1 Offer,
    /// 2 Request, 3 Payment, 4 Credited, 5 `SessionControl`, 6 `PolicyData`, 7 Lineage).
    #[arg(long, default_value_t = 0)]
    kind: u8,
    /// Frames to render. Zero budgets a full transfer from one visible petal sector, with repair.
    #[arg(long, default_value_t = 0)]
    frames: u16,
    /// Frame counter of the first rendered frame; later frames use consecutive counters.
    #[arg(long = "first-frame", default_value_t = 0)]
    first_frame: u16,
    /// Card width in pixels; the card (the square code with a band of katakana tiles above and
    /// below it) is 1668/1024 times as tall.
    #[arg(long, default_value_t = DEFAULT_SIZE)]
    size: u32,
    /// Force a fixed rate. Automatic playback uses up to 12 fps, then up to 10 fps.
    #[arg(long)]
    fps: Option<u16>,
    /// Output format.
    #[arg(long, value_enum, default_value_t = EncodeFormat::Png)]
    format: EncodeFormat,
}

#[derive(Args, Debug, Clone)]
pub struct DecodeArgs {
    /// Directory of PNG frames, read in file-name order.
    #[arg(long = "input-dir", value_name = "DIR")]
    input_dir: PathBuf,
    /// File that receives the reassembled payload.
    #[arg(long, value_name = "PATH")]
    output: PathBuf,
    /// Capture rate of the frames, used for the session timeouts.
    #[arg(long, default_value_t = DEFAULT_FPS)]
    fps: u16,
    /// Largest payload accepted.
    #[arg(long = "max-payload", default_value_t = DEFAULT_MAX_PAYLOAD_LEN)]
    max_payload: usize,
}

#[derive(Args, Debug, Clone)]
pub struct InspectArgs {
    /// PNG frame to inspect.
    #[arg(long, value_name = "PATH")]
    input: PathBuf,
}

#[derive(Args, Debug, Clone)]
pub struct SimulateArgs {
    /// Payload file; omit to use pseudo-random bytes of `--bytes` length.
    #[arg(long, value_name = "PATH")]
    input: Option<PathBuf>,
    /// Payload length when no input file is given.
    #[arg(long, default_value_t = 2_048)]
    bytes: usize,
    /// Camera model: modern, legacy, soft or worst.
    #[arg(long, default_value = "modern")]
    camera: String,
    /// Force a fixed rate. Automatic playback uses up to 12 fps, then up to 10 fps.
    #[arg(long)]
    fps: Option<u16>,
    /// Number of independent trials (random pose and phase each).
    #[arg(long, default_value_t = 4)]
    trials: u32,
    /// Give up on a trial after this many simulated seconds.
    #[arg(long = "horizon-seconds", default_value_t = 90)]
    horizon_seconds: u32,
    /// Seed of the first trial.
    #[arg(long, default_value_t = 1)]
    seed: u64,
    /// Payload kind byte.
    #[arg(long, default_value_t = 0)]
    kind: u8,
}

#[derive(Clone, Debug, JsonSerialize)]
struct EncodeReport {
    schema: String,
    input_path: String,
    output_dir: String,
    payload_bytes: u64,
    kind: u8,
    payload_crc32c: String,
    stream_tag: u8,
    source_atoms: u64,
    systematic_frames: u64,
    format: String,
    size: u32,
    /// Card height in pixels.
    height: u32,
    fps: u16,
    opening_frames: u32,
    recovery_fps: u16,
    first_frame: u16,
    rendered_frames: u16,
    frame_durations_ms: Vec<u32>,
    estimated_payload_bytes_per_second: u64,
    files: Vec<String>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct DecodeReport {
    schema: String,
    input_dir: String,
    output_path: Option<String>,
    frames_read: u64,
    frames_located: u64,
    frames_readable: u64,
    /// Zero-based index of the first capture that established a stream identity.
    first_lock_at_frame: Option<u64>,
    /// Captures that increased rank, counting a new stream from zero.
    frames_advancing: u64,
    /// Captures with a lock but no recent rank growth.
    frames_stalled: u64,
    merge_attempts: u64,
    integrity_failures: u64,
    /// Frames read by following the previous pose instead of a full search.
    frames_tracked: u64,
    /// Frames read with one corner blossom hidden and inferred.
    frames_inferred: u64,
    lane_d_frames: u64,
    /// Field lanes read, summed over the frames (up to four per frame).
    field_lanes: u64,
    /// Field lanes recovered by merging captures of one shown frame.
    merged_field_lanes: u64,
    /// Turn lanes read (each at most once per shown frame).
    turn_lanes: u64,
    /// Kana lanes read (each band at most once per shown frame).
    kana_lanes: u64,
    completed_at_frame: Option<u64>,
    payload_bytes: Option<u64>,
    kind: Option<u8>,
    payload_crc32c: Option<String>,
    phase: String,
    guidance: String,
    rank: u64,
    source_atoms: u64,
}

#[derive(Clone, Debug, JsonSerialize)]
struct LaneReport {
    /// `D` for the rings, `0`–`3` for the field sectors (or, among the turn lanes, the sector whose
    /// petals' turns carry them), and `P0`, `K0`, `P1`, `K1` for the kana lanes (polarity and
    /// glyphs of the bands above and below the square).
    lane: String,
    corrected_bytes: u64,
    erased_bytes: u64,
}

#[derive(Clone, Debug, JsonSerialize)]
struct InspectReport {
    schema: String,
    input_path: String,
    width: u32,
    height: u32,
    error: Option<String>,
    rotation_quarter_turns: Option<u8>,
    mirrored: Option<bool>,
    /// Canonical index of a corner blossom that was hidden and inferred (0 top-left, clockwise).
    inferred_corner: Option<u8>,
    /// Radial lens distortion of the decoded pose (0 = none, negative is barrel).
    lens_distortion: Option<f64>,
    /// The lanes that passed their Reed–Solomon check.
    lanes: Vec<LaneReport>,
    /// The turn lanes that passed their Reed–Solomon and identity checks.
    turn_lanes: Vec<LaneReport>,
    /// The blur (Gaussian σ in canvas units) that fits the petals best; turns read below 2.5.
    turn_blur: Option<f64>,
    /// The kana lanes that passed their Reed–Solomon and identity checks.
    kana_lanes: Vec<LaneReport>,
    frame_counter: Option<u16>,
    beacon_kind: Option<u8>,
    beacon_payload_bytes: Option<u64>,
    beacon_payload_crc32c: Option<String>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct SimulateReport {
    schema: String,
    camera: String,
    payload_bytes: u64,
    display_fps: u16,
    opening_frames: u32,
    recovery_fps: u16,
    trials: u64,
    completed: u64,
    wrong_payloads: u64,
    completion_seconds_mean: Option<f64>,
    completion_seconds_median: Option<f64>,
    completion_seconds_worst: Option<f64>,
    effective_payload_bytes_per_second: Option<f64>,
    /// Field lanes read per frame, as a share of the four.
    field_lane_share: f64,
    /// Turn lanes read per field lane read.
    turn_lane_share: f64,
    /// Kana lanes read per second (up to four per shown frame).
    kana_lanes_per_second: f64,
    mean_decode_milliseconds: f64,
}

impl Run for EncodeArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let report = self.encode()?;
        let text = format!(
            "encoded {} bytes into {} {} frame(s) ({} systematic) at {}px → {}",
            report.payload_bytes,
            report.rendered_frames,
            report.format,
            report.systematic_frames,
            report.size,
            report.output_dir
        );
        print_with_optional_text(context, Some(text), &report)
    }
}

impl EncodeArgs {
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Display-only throughput estimates intentionally use floating-point rounding and saturating integer conversion."
    )]
    fn encode(&self) -> Result<EncodeReport> {
        if !(MIN_SIZE..=MAX_SIZE).contains(&self.size) {
            return Err(eyre!(
                "--size must be between {MIN_SIZE} and {MAX_SIZE} pixels"
            ));
        }
        if self.fps.is_some_and(|fps| !(1..=MAX_FPS).contains(&fps)) {
            return Err(eyre!("--fps must be between 1 and {MAX_FPS}"));
        }
        let payload = fs::read(&self.input)
            .wrap_err_with(|| format!("failed to read payload {}", self.input.display()))?;
        if payload.len() > MAX_PAYLOAD_LEN {
            return Err(eyre!(
                "payload of {} bytes exceeds the stream limit of {MAX_PAYLOAD_LEN}",
                payload.len()
            ));
        }
        let encoder = StreamEncoder::new(&payload, self.kind)
            .map_err(|error| eyre!("cannot stream this payload: {error}"))?;
        let meta = encoder.meta();
        let systematic = encoder.systematic_frames();
        let playback = self
            .fps
            .map_or_else(|| encoder.playback(), |fps| Playback::fixed(f64::from(fps)));
        let requested = if self.frames == 0 {
            // Preserve the entire one-sector recovery budget even if the
            // receiver cannot see a single frame of the opening pass.
            encoder.recommended_loop_frames() + playback.opening_frames() as usize
        } else {
            usize::from(self.frames)
        };
        let frames = u16::try_from(requested)
            .ok()
            .filter(|n| *n <= MAX_RENDERED_FRAMES)
            .ok_or_else(|| {
                eyre!(
                    "{requested} frames exceed the limit of {MAX_RENDERED_FRAMES}; lower --frames"
                )
            })?;
        if self.format == EncodeFormat::Gif {
            validate_gif_available()?;
        }
        fs::create_dir_all(&self.output)
            .wrap_err_with(|| format!("failed to create {}", self.output.display()))?;
        let options = RenderOptions {
            size: self.size as usize,
            ..RenderOptions::default()
        };
        let height = iroha_petal::render::card_height_px(self.size as usize) as u32;
        let mut files = Vec::new();
        let frame_durations_ms = playback_delays(playback, frames, self.format);
        // A robust export can run for hundreds of frames. Render lazily so a GIF
        // only holds one card in memory at a time.
        let renderer = StreamRenderer::new(&options);
        let images = (0..frames).map(|index| {
            let frame = self.first_frame.wrapping_add(index);
            renderer.render(&encoder.cells(frame)).data
        });
        match self.format {
            EncodeFormat::Png => {
                for (index, rgb) in images.enumerate() {
                    let name = format!("frame_{index:04}.png");
                    write_png_rgb(&self.output.join(&name), &rgb, self.size, height)?;
                    files.push(name);
                }
            }
            EncodeFormat::Gif => {
                write_gif(
                    &self.output.join("stream.gif"),
                    images,
                    self.size,
                    height,
                    &frame_durations_ms,
                )?;
                files.push("stream.gif".to_owned());
            }
        }
        let seconds_per_pass = playback.seconds_at(systematic as u32);
        let report = EncodeReport {
            schema: ENCODE_SCHEMA.to_owned(),
            input_path: self.input.display().to_string(),
            output_dir: self.output.display().to_string(),
            payload_bytes: payload.len() as u64,
            kind: self.kind,
            payload_crc32c: format!("{:08x}", meta.crc),
            stream_tag: meta.tag(),
            source_atoms: meta.source_atoms() as u64,
            systematic_frames: systematic as u64,
            format: self.format.to_string(),
            size: self.size,
            height,
            fps: self.fps.unwrap_or(OPENING_FPS),
            opening_frames: playback.opening_frames(),
            recovery_fps: self.fps.unwrap_or(RECOVERY_FPS),
            first_frame: self.first_frame,
            rendered_frames: frames,
            frame_durations_ms,
            estimated_payload_bytes_per_second: (payload.len() as f64 / seconds_per_pass).round()
                as u64,
            files,
        };
        let manifest =
            norito::json::to_vec_pretty(&report).wrap_err("failed to serialise the manifest")?;
        fs::write(self.output.join("manifest.json"), manifest)
            .wrap_err_with(|| format!("failed to write {}/manifest.json", self.output.display()))?;
        Ok(report)
    }
}

impl Run for DecodeArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let report = self.decode()?;
        let text = match (&report.completed_at_frame, &report.payload_bytes) {
            (Some(at), Some(bytes)) => format!(
                "reassembled {bytes} bytes after {} frame(s) (lane D read in {} frames, {} field lanes, {} turn lanes, {} kana lanes)",
                at + 1,
                report.lane_d_frames,
                report.field_lanes,
                report.turn_lanes,
                report.kana_lanes
            ),
            _ if report.source_atoms == 0 => format!("{} — {}", report.phase, report.guidance),
            _ => format!(
                "{} — collected {}/{} independent atoms. {}",
                report.phase, report.rank, report.source_atoms, report.guidance
            ),
        };
        print_with_optional_text(context, Some(text), &report)?;
        if report.completed_at_frame.is_none() {
            return Err(eyre!(
                "incomplete Petal transfer in {} ({}). {}",
                report.input_dir,
                report.phase,
                report.guidance
            ));
        }
        Ok(())
    }
}

impl DecodeArgs {
    fn decode(&self) -> Result<DecodeReport> {
        if self.fps == 0 || self.fps > 240 {
            return Err(eyre!("--fps must be between 1 and 240"));
        }
        let mut frames: Vec<PathBuf> = fs::read_dir(&self.input_dir)
            .wrap_err_with(|| format!("failed to read {}", self.input_dir.display()))?
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|path| {
                path.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
            })
            .collect();
        frames.sort();
        if frames.is_empty() {
            return Err(eyre!("no PNG frames found in {}", self.input_dir.display()));
        }
        let limits = ScanLimits {
            assembler: AssemblerLimits {
                max_payload_len: self.max_payload,
                ..AssemblerLimits::default()
            },
            ..ScanLimits::default()
        };
        // frames read from files keep no camera waiting: every capture has time for the turn lanes
        let mut session = ScanSession::with_work_cost(limits, |_, _| 0.0);
        let mut report = DecodeReport {
            schema: DECODE_SCHEMA.to_owned(),
            input_dir: self.input_dir.display().to_string(),
            output_path: None,
            frames_read: 0,
            frames_located: 0,
            frames_readable: 0,
            first_lock_at_frame: None,
            frames_advancing: 0,
            frames_stalled: 0,
            merge_attempts: 0,
            integrity_failures: 0,
            frames_tracked: 0,
            frames_inferred: 0,
            lane_d_frames: 0,
            field_lanes: 0,
            merged_field_lanes: 0,
            turn_lanes: 0,
            kana_lanes: 0,
            completed_at_frame: None,
            payload_bytes: None,
            kind: None,
            payload_crc32c: None,
            phase: ScanPhase::Searching.name().to_owned(),
            guidance: ScanPhase::Searching.guidance().to_owned(),
            rank: 0,
            source_atoms: 0,
        };
        for (index, path) in frames.iter().enumerate() {
            let luma = read_png_luma(path)?;
            let now_ms = index as u64 * 1_000 / u64::from(self.fps);
            let previous = session.progress();
            let outcome = session.push(&luma, now_ms);
            if outcome.progress.meta.is_some() {
                report.first_lock_at_frame.get_or_insert(index as u64);
            }
            let starting_rank = if previous.meta == outcome.progress.meta {
                previous.rank
            } else {
                0
            };
            report.frames_advancing += u64::from(outcome.progress.rank > starting_rank);
            report.frames_stalled += u64::from(outcome.phase == ScanPhase::Stalled);
            report.integrity_failures = u64::from(outcome.progress.integrity_failures);
            report.frames_read += 1;
            outcome.phase.name().clone_into(&mut report.phase);
            outcome.phase.guidance().clone_into(&mut report.guidance);
            report.rank = outcome.progress.rank as u64;
            report.source_atoms = outcome.progress.source_atoms as u64;
            if let Some(done) = outcome.completed {
                fs::write(&self.output, &done.payload)
                    .wrap_err_with(|| format!("failed to write {}", self.output.display()))?;
                report.output_path = Some(self.output.display().to_string());
                report.completed_at_frame = Some(index as u64);
                report.payload_bytes = Some(done.payload.len() as u64);
                report.kind = Some(done.meta.kind);
                report.payload_crc32c = Some(format!("{:08x}", done.meta.crc));
                break;
            }
        }
        let stats = session.stats();
        report.frames_located = u64::from(stats.located);
        report.frames_readable = u64::from(stats.readable);
        report.frames_tracked = u64::from(stats.tracked);
        report.frames_inferred = u64::from(stats.inferred);
        report.lane_d_frames = u64::from(stats.lane_d);
        report.field_lanes = u64::from(stats.field_lanes);
        report.merge_attempts = u64::from(stats.merges);
        report.merged_field_lanes = u64::from(stats.merged_lanes);
        report.turn_lanes = u64::from(stats.turn_lanes);
        report.kana_lanes = u64::from(stats.kana_lanes);
        Ok(report)
    }
}

impl Run for InspectArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let report = self.inspect()?;
        let lanes: String = report.lanes.iter().map(|lane| lane.lane.as_str()).collect();
        let turns: String = report
            .turn_lanes
            .iter()
            .map(|lane| lane.lane.as_str())
            .collect();
        let kana: String = report
            .kana_lanes
            .iter()
            .map(|lane| lane.lane.as_str())
            .collect();
        let or_none = |lanes: &str| {
            if lanes.is_empty() {
                "none".to_owned()
            } else {
                lanes.to_owned()
            }
        };
        let text = report.error.as_ref().map_or_else(
            || {
                format!(
                    "lanes decoded: {lanes}; turn lanes: {}; kana lanes: {}",
                    or_none(&turns),
                    or_none(&kana)
                )
            },
            |error| format!("no lane decoded: {error}"),
        );
        let readable = !lanes.is_empty();
        print_with_optional_text(context, Some(text), &report)?;
        if readable {
            Ok(())
        } else {
            Err(eyre!(
                "no Petal lane could be decoded from {}",
                self.input.display()
            ))
        }
    }
}

impl InspectArgs {
    fn inspect(&self) -> Result<InspectReport> {
        let luma = read_png_luma(&self.input)?;
        let mut report = InspectReport {
            schema: INSPECT_SCHEMA.to_owned(),
            input_path: self.input.display().to_string(),
            width: u32::try_from(luma.width).wrap_err("PNG width exceeds u32")?,
            height: u32::try_from(luma.height).wrap_err("PNG height exceeds u32")?,
            error: None,
            rotation_quarter_turns: None,
            mirrored: None,
            inferred_corner: None,
            lens_distortion: None,
            lanes: Vec::new(),
            turn_lanes: Vec::new(),
            turn_blur: None,
            kana_lanes: Vec::new(),
            frame_counter: None,
            beacon_kind: None,
            beacon_payload_bytes: None,
            beacon_payload_crc32c: None,
        };
        match decode(&luma, &DecodeOptions::default()) {
            Err(error) => report.error = Some(error.to_string()),
            Ok(frame) => {
                report.rotation_quarter_turns = Some(frame.rotation);
                report.mirrored = Some(frame.mirrored);
                report.inferred_corner = frame.inferred_corner;
                report.lens_distortion = Some(frame.pose.distortion);
                report.lanes = Lane::ALL
                    .into_iter()
                    .filter_map(|lane| {
                        frame.lane(lane).map(|r| LaneReport {
                            lane: lane.letter().to_string(),
                            corrected_bytes: r.corrected as u64,
                            erased_bytes: r.erasures as u64,
                        })
                    })
                    .collect();
                report.turn_lanes = read_turns(&luma, &frame, [false; 4])
                    .iter()
                    .zip(Lane::FIELDS)
                    .filter_map(|(result, lane)| {
                        result.as_ref().map(|r| LaneReport {
                            lane: lane.letter().to_string(),
                            corrected_bytes: r.corrected as u64,
                            erased_bytes: r.erasures as u64,
                        })
                    })
                    .collect();
                report.turn_blur = observed_turns(&luma, &frame).map(|turns| turns.blur);
                // the kana lanes are bound to the frame the square's lanes name
                let header = match frame.d_lane() {
                    Some(DLane::Beacon(beacon)) => Some(beacon.header),
                    Some(DLane::Atoms(packet)) => Some(packet.header),
                    None => frame.atom_packets().first().map(|packet| packet.header),
                };
                if let Some(header) = header {
                    report.kana_lanes = read_kana(&luma, &frame, header, [false; 2])
                        .iter()
                        .flatten()
                        .zip(KanaLane::ALL)
                        .filter_map(|(result, lane)| {
                            result.as_ref().map(|r| LaneReport {
                                lane: lane.name(),
                                corrected_bytes: r.result.corrected as u64,
                                erased_bytes: r.result.erasures as u64,
                            })
                        })
                        .collect();
                }
                report.frame_counter = header.map(|header| header.frame);
                if let Some(beacon) = frame.beacon() {
                    report.frame_counter = Some(beacon.header.frame);
                    report.beacon_kind = Some(beacon.meta.kind);
                    report.beacon_payload_bytes = Some(u64::from(beacon.meta.len));
                    report.beacon_payload_crc32c = Some(format!("{:08x}", beacon.meta.crc));
                }
                if frame.lanes_ok() == 0 {
                    report.error = Some(
                        "a code was located but no lane passed its Reed-Solomon check".to_owned(),
                    );
                }
            }
        }
        Ok(report)
    }
}

impl Run for SimulateArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let report = self.simulate()?;
        let text = match report.completion_seconds_mean {
            Some(mean) => format!(
                "{}: {}/{} trials completed {} bytes in {:.1} s on average ({:.0} B/s, {:.0} % of the field lanes read, {:.0} % of those with their turns, {:.1} kana lanes a second)",
                report.camera,
                report.completed,
                report.trials,
                report.payload_bytes,
                mean,
                report.effective_payload_bytes_per_second.unwrap_or(0.0),
                report.field_lane_share * 100.0,
                report.turn_lane_share * 100.0,
                report.kana_lanes_per_second
            ),
            None => format!("{}: no trial completed within the horizon", report.camera),
        };
        print_with_optional_text(context, Some(text), &report)
    }
}

impl SimulateArgs {
    #[expect(
        clippy::cast_precision_loss,
        reason = "Simulation summaries intentionally report approximate floating-point means and shares."
    )]
    fn simulate(&self) -> Result<SimulateReport> {
        if self.trials == 0 || self.trials > MAX_SIMULATION_TRIALS {
            return Err(eyre!(
                "--trials must be between 1 and {MAX_SIMULATION_TRIALS}"
            ));
        }
        if self.fps.is_some_and(|fps| !(1..=MAX_FPS).contains(&fps)) {
            return Err(eyre!("--fps must be between 1 and {MAX_FPS}"));
        }
        let camera = CameraModel::named(&self.camera).ok_or_else(|| {
            eyre!(
                "unknown camera '{}', expected one of: {}",
                self.camera,
                CameraModel::NAMES.join(", ")
            )
        })?;
        let payload = if let Some(path) = &self.input {
            fs::read(path).wrap_err_with(|| format!("failed to read payload {}", path.display()))?
        } else {
            let mut rng = iroha_petal::prng::Xorshift32::new(0x5EED_0001);
            (0..self.bytes).map(|_| rng.next_byte()).collect()
        };
        if payload.is_empty() || payload.len() > MAX_PAYLOAD_LEN {
            return Err(eyre!(
                "payload length {} is outside 1..={MAX_PAYLOAD_LEN}",
                payload.len()
            ));
        }
        let threads = std::thread::available_parallelism()
            .map_or(2, usize::from)
            .min(self.trials as usize);
        let next = std::sync::atomic::AtomicU32::new(0);
        let outcomes = std::sync::Mutex::new(Vec::<TrialOutcome>::new());
        std::thread::scope(|scope| {
            for _ in 0..threads {
                scope.spawn(|| {
                    loop {
                        let trial = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        if trial >= self.trials {
                            break;
                        }
                        let spec = StreamTrial {
                            display_fps: self.fps.map(f64::from),
                            horizon_s: f64::from(self.horizon_seconds),
                            ..StreamTrial::typical(camera, self.seed.wrapping_add(u64::from(trial)))
                        };
                        let outcome = run_stream_trial(&payload, self.kind, &spec);
                        outcomes
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .push(outcome);
                    }
                });
            }
        });
        let outcomes = outcomes
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut times: Vec<f64> = outcomes
            .iter()
            .filter(|o| o.payload_matches)
            .filter_map(|o| o.completed_at_s)
            .collect();
        times.sort_by(f64::total_cmp);
        let mean = (!times.is_empty()).then(|| times.iter().sum::<f64>() / times.len() as f64);
        let frames: u64 = outcomes.iter().map(|o| u64::from(o.frames)).sum();
        let field_lanes: u64 = outcomes.iter().map(|o| u64::from(o.field_lanes)).sum();
        let turn_lanes: u64 = outcomes.iter().map(|o| u64::from(o.turn_lanes)).sum();
        let kana_lanes: u64 = outcomes.iter().map(|o| u64::from(o.kana_lanes)).sum();
        let camera_seconds = frames as f64 / StreamTrial::typical(camera, 0).camera_fps;
        Ok(SimulateReport {
            schema: SIMULATE_SCHEMA.to_owned(),
            camera: self.camera.clone(),
            payload_bytes: payload.len() as u64,
            display_fps: self.fps.unwrap_or(OPENING_FPS),
            opening_frames: if self.fps.is_some() {
                0
            } else {
                StreamEncoder::new(&payload, self.kind)
                    .map_err(|err| eyre!("{err}"))?
                    .playback()
                    .opening_frames()
            },
            recovery_fps: self.fps.unwrap_or(RECOVERY_FPS),
            trials: outcomes.len() as u64,
            completed: times.len() as u64,
            wrong_payloads: outcomes
                .iter()
                .filter(|o| o.completed_at_s.is_some() && !o.payload_matches)
                .count() as u64,
            completion_seconds_mean: mean,
            completion_seconds_median: times.get(times.len().saturating_sub(1) / 2).copied(),
            completion_seconds_worst: times.last().copied(),
            effective_payload_bytes_per_second: mean.map(|m| payload.len() as f64 / m),
            field_lane_share: field_lanes as f64 / (4 * frames.max(1)) as f64,
            turn_lane_share: turn_lanes as f64 / field_lanes.max(1) as f64,
            kana_lanes_per_second: kana_lanes as f64 / camera_seconds.max(1e-9),
            mean_decode_milliseconds: outcomes.iter().map(|o| o.mean_decode_ms).sum::<f64>()
                / outcomes.len().max(1) as f64,
        })
    }
}

fn write_png_rgb(path: &Path, pixels: &[u8], width: u32, height: u32) -> Result<()> {
    let file = fs::File::create(path)
        .wrap_err_with(|| format!("failed to create PNG {}", path.display()))?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder
        .write_header()
        .wrap_err_with(|| format!("failed to write PNG header {}", path.display()))?;
    writer
        .write_image_data(pixels)
        .wrap_err_with(|| format!("failed to write PNG pixels {}", path.display()))
}

/// Reads an 8-bit PNG (gray, gray+alpha, RGB or RGBA; palettes are expanded)
/// as a Rec. 601 luma plane.
fn read_png_luma(path: &Path) -> Result<Luma> {
    let file =
        fs::File::open(path).wrap_err_with(|| format!("failed to open PNG {}", path.display()))?;
    let mut decoder = png::Decoder::new(BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .wrap_err_with(|| format!("failed to read PNG info {}", path.display()))?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| eyre!("PNG output buffer size unavailable"))?;
    let mut buffer = vec![0; size];
    let info = reader
        .next_frame(&mut buffer)
        .wrap_err_with(|| format!("failed to decode PNG {}", path.display()))?;
    let bytes = &buffer[..info.buffer_size()];
    let (channels, is_color) = match info.color_type {
        png::ColorType::Grayscale => (1, false),
        png::ColorType::GrayscaleAlpha => (2, false),
        png::ColorType::Rgb => (3, true),
        png::ColorType::Rgba => (4, true),
        png::ColorType::Indexed => return Err(eyre!("indexed PNG was not expanded")),
    };
    let data: Vec<u8> = bytes
        .chunks_exact(channels)
        .map(|px| {
            if is_color {
                u8::try_from(
                    (299 * u32::from(px[0])
                        + 587 * u32::from(px[1])
                        + 114 * u32::from(px[2])
                        + 500)
                        / 1_000,
                )
                .expect("weighted RGB luma fits one byte")
            } else {
                px[0]
            }
        })
        .collect();
    Luma::from_raw(info.width as usize, info.height as usize, data)
        .ok_or_else(|| eyre!("PNG pixel buffer does not match its dimensions"))
}

#[cfg(feature = "offline-visual-codecs")]
#[allow(clippy::unnecessary_wraps)]
fn validate_gif_available() -> Result<()> {
    Ok(())
}

#[cfg(not(feature = "offline-visual-codecs"))]
fn validate_gif_available() -> Result<()> {
    Err(eyre!(
        "--format gif requires building iroha_cli with --features offline-visual-codecs"
    ))
}

// GIF stores centiseconds. Use the same rounded deadlines in the manifest
// and encoder, so the delay sequence follows the phase shifts without drift.
fn playback_delays(playback: Playback, frames: u16, format: EncodeFormat) -> Vec<u32> {
    let unit = if format == EncodeFormat::Gif { 10 } else { 1 };
    let boundary = |index| (playback.seconds_at(index) * (1000.0 / f64::from(unit))).round() as u32;
    (0..u32::from(frames))
        .map(|i| unit * (boundary(i + 1) - boundary(i)))
        .collect()
}

#[cfg(feature = "offline-visual-codecs")]
fn write_gif(
    path: &Path,
    frames: impl Iterator<Item = Vec<u8>>,
    width: u32,
    height: u32,
    delays: &[u32],
) -> Result<()> {
    use std::io::Write as _;

    let width = u16::try_from(width).wrap_err("GIF width exceeds 16 bits")?;
    let height = u16::try_from(height).wrap_err("GIF height exceeds 16 bits")?;
    if width == 0 || height == 0 || delays.is_empty() {
        return Err(eyre!("GIF requires nonempty frames and timing"));
    }
    let rgb_len = usize::from(width)
        .checked_mul(usize::from(height))
        .and_then(|pixels| pixels.checked_mul(3))
        .ok_or_else(|| eyre!("GIF frame size overflow"))?;
    let file = fs::File::create(path)
        .wrap_err_with(|| format!("failed to create GIF {}", path.display()))?;
    let mut encoder = gif::Encoder::new(BufWriter::new(file), width, height, &[])
        .wrap_err_with(|| format!("failed to write GIF header {}", path.display()))?;
    encoder
        .set_repeat(gif::Repeat::Infinite)
        .wrap_err_with(|| format!("failed to set GIF repeat {}", path.display()))?;
    let mut frames = frames;
    for &delay_ms in delays {
        let rgb = frames.next().ok_or_else(|| eyre!("missing GIF frame"))?;
        // The codec asserts the exact RGB buffer length before quantization.
        if rgb.len() != rgb_len {
            return Err(eyre!("invalid GIF frame buffer"));
        }
        if !delay_ms.is_multiple_of(10) {
            return Err(eyre!("GIF frame timing must use whole centiseconds"));
        }
        let mut frame = gif::Frame::from_rgb(width, height, &rgb);
        frame.delay = u16::try_from(delay_ms / 10).wrap_err("GIF frame delay exceeds 16 bits")?;
        frame.dispose = gif::DisposalMethod::Background;
        encoder
            .write_frame(&frame)
            .wrap_err_with(|| format!("failed to write GIF frame {}", path.display()))?;
    }
    if frames.next().is_some() {
        return Err(eyre!("missing GIF frame delay"));
    }
    encoder
        .into_inner()
        .wrap_err_with(|| format!("failed to finish GIF {}", path.display()))?
        .flush()
        .wrap_err_with(|| format!("failed to flush GIF {}", path.display()))
}

#[cfg(not(feature = "offline-visual-codecs"))]
fn write_gif(
    _path: &Path,
    _frames: impl Iterator<Item = Vec<u8>>,
    _width: u32,
    _height: u32,
    _delays: &[u32],
) -> Result<()> {
    validate_gif_available()
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_petal::crc::crc32c;
    use tempfile::tempdir;

    fn sample_payload(len: usize) -> Vec<u8> {
        (0..len)
            .map(|i| (i.wrapping_mul(31) ^ (i >> 3)).to_le_bytes()[0])
            .collect()
    }

    fn encode_args(input: &Path, output: &Path) -> EncodeArgs {
        EncodeArgs {
            input: input.to_path_buf(),
            output: output.to_path_buf(),
            kind: 2,
            frames: 0,
            first_frame: 0,
            size: 512,
            fps: Some(12),
            format: EncodeFormat::Png,
        }
    }

    #[test]
    fn encode_then_decode_roundtrips_a_payload() {
        let dir = tempdir().expect("tempdir");
        let payload = sample_payload(300);
        let input = dir.path().join("payload.bin");
        fs::write(&input, &payload).expect("write payload");
        let frames = dir.path().join("frames");
        let report = encode_args(&input, &frames).encode().expect("encode");
        assert_eq!(report.schema, ENCODE_SCHEMA);
        assert_eq!(report.payload_bytes, 300);
        assert_eq!(report.rendered_frames, 16);
        assert_eq!(report.kind, 2);
        assert!(u64::from(report.rendered_frames) >= report.systematic_frames);
        assert_eq!(report.files.len(), usize::from(report.rendered_frames));
        assert!(frames.join("manifest.json").exists());
        let output = dir.path().join("decoded.bin");
        let decoded = DecodeArgs {
            input_dir: frames,
            output: output.clone(),
            fps: 8,
            max_payload: DEFAULT_MAX_PAYLOAD_LEN,
        }
        .decode()
        .expect("decode");
        assert!(decoded.completed_at_frame.is_some());
        assert_eq!(decoded.payload_bytes, Some(300));
        assert_eq!(decoded.phase, "complete");
        assert_eq!(decoded.first_lock_at_frame, Some(0));
        assert_eq!(decoded.frames_stalled, 0);
        assert_eq!(decoded.integrity_failures, 0);
        assert_eq!(decoded.rank, decoded.source_atoms);
        assert_eq!(decoded.kind, Some(2));
        assert_eq!(fs::read(output).expect("payload out"), payload);
        assert_eq!(
            decoded.payload_crc32c,
            Some(format!("{:08x}", crc32c(&payload)))
        );
    }

    #[test]
    fn decode_reports_incomplete_streams() {
        let dir = tempdir().expect("tempdir");
        let input = dir.path().join("payload.bin");
        fs::write(&input, sample_payload(3_000)).expect("write payload");
        let frames = dir.path().join("frames");
        let mut args = encode_args(&input, &frames);
        args.frames = 3;
        args.encode().expect("encode");
        let report = DecodeArgs {
            input_dir: frames,
            output: dir.path().join("out.bin"),
            fps: 8,
            max_payload: DEFAULT_MAX_PAYLOAD_LEN,
        }
        .decode()
        .expect("decode runs");
        assert!(report.completed_at_frame.is_none());
        assert!(report.rank > 0 && report.rank < report.source_atoms);
        assert_eq!(report.phase, "receiving");
    }

    #[test]
    fn repeated_frames_report_a_stall_without_inflating_progress() {
        let dir = tempdir().expect("tempdir");
        let input = dir.path().join("payload.bin");
        fs::write(&input, sample_payload(3_000)).expect("write payload");
        let frames = dir.path().join("frames");
        let mut args = encode_args(&input, &frames);
        args.frames = 1;
        args.first_frame = 1;
        args.encode().expect("encode");
        for index in 1..=3 {
            fs::copy(
                frames.join("frame_0000.png"),
                frames.join(format!("frame_{index:04}.png")),
            )
            .unwrap();
        }
        let report = DecodeArgs {
            input_dir: frames,
            output: dir.path().join("out.bin"),
            fps: 2,
            max_payload: DEFAULT_MAX_PAYLOAD_LEN,
        }
        .decode()
        .expect("decode");
        assert_eq!(report.phase, "stalled");
        assert_eq!(report.first_lock_at_frame, Some(0));
        assert_eq!(report.frames_readable, 4);
        assert_eq!(report.frames_advancing, 1);
        assert_eq!(report.frames_stalled, 1);
        assert_eq!(report.merge_attempts, 0);
        assert_eq!(report.completed_at_frame, None);
        assert!(!dir.path().join("out.bin").exists());
    }

    #[test]
    fn inspect_reads_lanes_and_the_beacon() {
        let dir = tempdir().expect("tempdir");
        let input = dir.path().join("payload.bin");
        fs::write(&input, sample_payload(100)).expect("write payload");
        let frames = dir.path().join("frames");
        encode_args(&input, &frames).encode().expect("encode");
        let report = InspectArgs {
            input: frames.join("frame_0000.png"),
        }
        .inspect()
        .expect("inspect");
        assert!(report.error.is_none(), "{:?}", report.error);
        let lanes: String = report.lanes.iter().map(|lane| lane.lane.as_str()).collect();
        assert_eq!(lanes, "D0123");
        let turns: String = report
            .turn_lanes
            .iter()
            .map(|lane| lane.lane.as_str())
            .collect();
        assert_eq!(turns, "0123");
        assert!(report.turn_blur.is_some_and(|blur| blur < 2.5));
        let kana: String = report
            .kana_lanes
            .iter()
            .map(|lane| lane.lane.as_str())
            .collect();
        assert_eq!(kana, "P0K0P1K1");
        assert_eq!((report.width, report.height), (512, 834));
        assert_eq!(report.frame_counter, Some(0));
        assert_eq!(report.beacon_kind, Some(2));
        assert_eq!(report.beacon_payload_bytes, Some(100));
        assert_eq!(report.mirrored, Some(false));
        assert_eq!(report.inferred_corner, None);
        let odd = InspectArgs {
            input: frames.join("frame_0001.png"),
        }
        .inspect()
        .expect("inspect field beacon");
        assert_eq!(odd.frame_counter, Some(1));
        assert_eq!(odd.beacon_kind, Some(2));
        assert_eq!(odd.beacon_payload_bytes, Some(100));
    }

    #[test]
    fn inspect_reports_blank_images_without_panicking() {
        let dir = tempdir().expect("tempdir");
        let blank = dir.path().join("blank.png");
        write_png_rgb(&blank, &vec![0u8; 128 * 128 * 3], 128, 128).expect("png");
        let report = InspectArgs { input: blank }.inspect().expect("inspect");
        assert!(report.error.is_some());
        assert!(report.lanes.is_empty());
    }

    #[test]
    fn manifest_durations_follow_phase_shift_and_preserve_recovery_time() {
        let playback = StreamEncoder::new(&sample_payload(12_182), 2)
            .unwrap()
            .playback();
        for format in [EncodeFormat::Gif, EncodeFormat::Png] {
            let delays = playback_delays(playback, 247, format);
            assert_eq!(delays.len(), 247);
            assert_eq!(delays[3], 100);
            assert_eq!(delays[31], 100);
            assert_eq!(delays[..16].iter().sum::<u32>(), 1400);
            assert_eq!(delays[39..51].iter().sum::<u32>(), 1250);
            assert_eq!(
                delays.iter().sum::<u32>(),
                if format == EncodeFormat::Gif {
                    25_070
                } else {
                    25_067
                }
            );
        }
        let fixed = playback_delays(Playback::fixed(30.0), 30, EncodeFormat::Png);
        assert_eq!(fixed.iter().sum::<u32>(), 1000);
        assert!(fixed.iter().all(|&d| d == 33 || d == 34));
    }

    #[test]
    fn simulate_reports_a_completed_trial() {
        let report = SimulateArgs {
            input: None,
            bytes: 60,
            camera: "modern".to_owned(),
            fps: None,
            trials: 1,
            horizon_seconds: 30,
            seed: 3,
            kind: 1,
        }
        .simulate()
        .expect("simulate");
        assert_eq!(report.schema, SIMULATE_SCHEMA);
        assert_eq!(
            (
                report.display_fps,
                report.opening_frames,
                report.recovery_fps
            ),
            (12, 1, 10)
        );
        assert_eq!(report.completed, 1);
        assert_eq!(report.wrong_payloads, 0);
        assert!(report.completion_seconds_mean.is_some());
    }

    #[test]
    fn invalid_arguments_are_rejected() {
        let dir = tempdir().expect("tempdir");
        let input = dir.path().join("payload.bin");
        fs::write(&input, [1u8, 2, 3]).expect("write payload");
        let mut args = encode_args(&input, &dir.path().join("out"));
        args.size = 100;
        assert!(args.encode().unwrap_err().to_string().contains("--size"));
        let mut args = encode_args(&input, &dir.path().join("out"));
        args.fps = Some(0);
        assert!(args.encode().unwrap_err().to_string().contains("--fps"));
        let empty = dir.path().join("empty.bin");
        fs::write(&empty, []).expect("write empty");
        assert!(
            encode_args(&empty, &dir.path().join("out"))
                .encode()
                .is_err()
        );
        let unknown = SimulateArgs {
            input: None,
            bytes: 10,
            camera: "potato".to_owned(),
            fps: Some(8),
            trials: 1,
            horizon_seconds: 5,
            seed: 1,
            kind: 0,
        };
        assert!(
            unknown
                .simulate()
                .unwrap_err()
                .to_string()
                .contains("unknown camera")
        );
        assert!(
            DecodeArgs {
                input_dir: dir.path().join("missing"),
                output: dir.path().join("o"),
                fps: 8,
                max_payload: 1
            }
            .decode()
            .is_err()
        );
    }

    #[cfg(not(feature = "offline-visual-codecs"))]
    #[test]
    fn gif_requires_the_visual_codecs_feature() {
        let dir = tempdir().expect("tempdir");
        let input = dir.path().join("payload.bin");
        fs::write(&input, [7u8; 20]).expect("write payload");
        let mut args = encode_args(&input, &dir.path().join("out"));
        args.format = EncodeFormat::Gif;
        assert!(
            args.encode()
                .unwrap_err()
                .to_string()
                .contains("offline-visual-codecs")
        );
    }

    #[cfg(feature = "offline-visual-codecs")]
    #[test]
    fn gif_rejects_malformed_frames_and_timing() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("stream.gif");
        for len in [0, 2, 4, 6] {
            assert!(write_gif(&path, [vec![0; len]].into_iter(), 1, 1, &[10]).is_err());
        }
        for (width, height) in [(0, 1), (1, 0), (65_536, 1), (1, 65_536)] {
            assert!(write_gif(&path, [vec![0; 3]].into_iter(), width, height, &[10]).is_err());
        }
        for delays in [&[][..], &[10, 10], &[11], &[655_360]] {
            assert!(write_gif(&path, [vec![0; 3]].into_iter(), 1, 1, delays).is_err());
        }
        assert!(write_gif(&path, std::iter::empty(), 1, 1, &[10]).is_err());
    }

    #[cfg(feature = "offline-visual-codecs")]
    #[test]
    fn gif_preserves_opaque_rgb_pixels_and_loop_metadata() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("stream.gif");
        let frames = [vec![255, 0, 0, 0, 0, 255], vec![0, 255, 0, 0, 0, 0]];
        write_gif(&path, frames.into_iter(), 2, 1, &[10, 655_350]).expect("write GIF");
        let bytes = fs::read(path).expect("read GIF");
        assert_eq!(bytes.last(), Some(&0x3b));
        let mut options = gif::DecodeOptions::new();
        options.set_color_output(gif::ColorOutput::RGBA);
        let mut decoder = options.read_info(bytes.as_slice()).expect("decode GIF");
        assert_eq!(decoder.repeat(), gif::Repeat::Infinite);
        for (delay, rgba) in [
            (1, [255, 0, 0, 255, 0, 0, 255, 255]),
            (u16::MAX, [0, 255, 0, 255, 0, 0, 0, 255]),
        ] {
            let frame = decoder.read_next_frame().expect("decode").expect("frame");
            assert_eq!(frame.delay, delay);
            assert_eq!(frame.dispose, gif::DisposalMethod::Background);
            assert_eq!(frame.buffer.as_ref(), rgba);
        }
        assert!(decoder.read_next_frame().expect("end of GIF").is_none());
    }

    #[cfg(feature = "offline-visual-codecs")]
    #[test]
    fn gif_output_is_a_single_looping_animation() {
        let dir = tempdir().expect("tempdir");
        let input = dir.path().join("payload.bin");
        fs::write(&input, sample_payload(80)).expect("write payload");
        let mut args = encode_args(&input, &dir.path().join("out"));
        args.format = EncodeFormat::Gif;
        args.size = 256;
        let report = args.encode().expect("encode gif");
        assert_eq!(report.files, vec!["stream.gif".to_owned()]);
        let read_delays = |report: &EncodeReport| {
            let bytes = fs::read(dir.path().join("out/stream.gif")).expect("gif");
            assert_eq!(&bytes[..6], b"GIF89a");
            let mut decoder = gif::Decoder::new(bytes.as_slice()).expect("read GIF");
            assert_eq!(decoder.repeat(), gif::Repeat::Infinite);
            let mut delays = Vec::new();
            while let Some(frame) = decoder.read_next_frame().expect("read frame") {
                assert_eq!((frame.left, frame.top), (0, 0));
                assert_eq!(u32::from(frame.width), report.size);
                assert_eq!(u32::from(frame.height), report.height);
                assert_eq!(frame.dispose, gif::DisposalMethod::Background);
                delays.push(u32::from(frame.delay) * 10);
            }
            assert_eq!(delays, report.frame_durations_ms);
            delays
        };
        let delays = read_delays(&report);
        assert_eq!(delays.len(), 16);
        assert_eq!(&delays[..3], &[80, 90, 80]);
        assert_eq!(delays.iter().take(12).sum::<u32>(), 1000);

        args.fps = None;
        let report = args.encode().expect("automatic gif");
        assert_eq!(
            (report.fps, report.opening_frames, report.recovery_fps),
            (12, 1, 10)
        );
        let delays = read_delays(&report);
        assert_eq!(delays.len(), 17);
        assert_eq!(&delays[..4], &[80, 100, 100, 120]);
    }
}
