#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
//! Etenraku (越天楽) in hyōjō, scheduled for the monitor's synthesizers.
//!
//! The score follows the performed form of the tōgaku piece. A solo ryūteki
//! opens over the drums, the ensemble joins on the first strong taiko stroke,
//! the sections run A A B B C C A A B B while the pulse gradually quickens,
//! the percussion doubles its pattern when A returns, and a short free coda
//! ends on the strings. The live renderer and the optional MIDI export share
//! the same note events and tempo map.
use eyre::Result;
use std::{
    cmp::Ordering,
    f32::consts::PI,
    fs, io,
    path::{Path, PathBuf},
};

/// One percussion cycle: four measures of four slow beats (haya-yohyōshi).
pub const HYOSHI_BEATS: f32 = 16.0;
/// The strong taiko stroke lands in the middle of the cycle.
pub const OBACHI_OFFSET_BEATS: f32 = HYOSHI_BEATS * 0.5;
const SECTION_BEATS: f32 = 2.0 * HYOSHI_BEATS;
const FORM: [&Section; 10] = [
    &SECTION_A, &SECTION_A, &SECTION_B, &SECTION_B, &SECTION_C, &SECTION_C, &SECTION_A, &SECTION_A,
    &SECTION_B, &SECTION_B,
];
/// The percussion doubles its pattern (kuwae) from the return of A.
const KUWAE_BEAT: f32 = 6.0 * SECTION_BEATS;
/// The free coda (tomede), played by one musician per part.
const TOMEDE_BEAT: f32 = FORM.len() as f32 * SECTION_BEATS;
const TOTAL_BEATS: f32 = TOMEDE_BEAT + HYOSHI_BEATS;
/// Seconds per beat at a given beat. The opening is very slow. The pulse
/// quickens through the repeats and lets go in the coda.
const TEMPO_ARC: [(f32, f32); 9] = [
    (0.0, 2.02),
    (32.0, 1.98),
    (64.0, 1.86),
    (96.0, 1.72),
    (128.0, 1.61),
    (KUWAE_BEAT, 1.51),
    (TOMEDE_BEAT, 1.40),
    (TOMEDE_BEAT + 8.0, 1.95),
    (TOTAL_BEATS, 2.10),
];
const TEMPO_SUBDIVISIONS_PER_BEAT: usize = 64;
const MIDI_TICKS_PER_BEAT: u16 = 480;
const RELEASE_VELOCITY: u8 = 64;
#[cfg_attr(
    not(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", feature = "linux-builtin-synth")
    )),
    allow(dead_code)
)]
const A4_TUNING_HZ: f32 = 430.0;

/// Written beat within the section, length in beats, pitch and ornament.
type WindNote = (f32, f32, &'static str, Option<OrnamentMark>);
/// Beat, strings swept from low to high onto the beat, then left-hand notes
/// as offsets from that beat.
type BiwaStroke = (f32, &'static [&'static str], &'static [(f32, &'static str)]);

/// One 32-beat section, as each part plays it.
struct Section {
    hichiriki: &'static [WindNote],
    ryuteki: &'static [WindNote],
    sho: &'static [(f32, f32, Aitake)],
    biwa: &'static [BiwaStroke],
    koto: &'static [(f32, KotoPattern)],
}

use OrnamentMark::{Enbai, Osu, Tataku, Yuri};

static SECTION_A: Section = Section {
    hichiriki: &[
        (0.0, 2.0, "D5", None),
        (2.0, 2.0, "E5", None),
        (4.0, 0.5, "B4", None),
        (5.0, 1.0, "B4", None),
        (6.0, 1.0, "A4", None),
        (7.0, 0.5, "B4", None),
        (8.0, 2.0, "E5", Some(Enbai)),
        (10.0, 1.0, "E5", Some(Osu)),
        (11.0, 1.0, "D5", None),
        (12.0, 3.0, "E5", Some(Yuri)),
        (16.0, 2.0, "D5", None),
        (18.0, 2.0, "E5", None),
        (20.0, 0.5, "F5", None),
        (21.0, 0.6, "F5", None),
        (21.6, 1.4, "A5", Some(Enbai)),
        (23.0, 0.6, "F5", None),
        (23.6, 0.4, "E5", None),
        (24.0, 1.0, "E5", None),
        (25.0, 0.4, "F#5", None),
        (25.4, 1.1, "E5", Some(Enbai)),
        (26.5, 1.5, "D5", None),
        (28.0, 3.0, "E5", Some(Yuri)),
    ],
    ryuteki: &[
        (0.0, 2.0, "D6", None),
        (2.0, 2.0, "E6", None),
        (4.0, 0.5, "B5", None),
        (5.0, 0.75, "B5", None),
        (5.75, 0.25, "Bb5", None),
        (6.0, 1.0, "A5", None),
        (7.0, 0.5, "B5", None),
        (8.0, 2.0, "E6", Some(Yuri)),
        (10.0, 1.0, "E6", Some(Osu)),
        (11.0, 1.0, "D6", None),
        (12.0, 3.0, "E6", Some(Yuri)),
        (16.0, 2.0, "D6", None),
        (18.0, 2.0, "E6", None),
        (20.0, 1.0, "F6", None),
        (21.0, 0.5, "F#6", None),
        (21.5, 0.5, "G6", None),
        (22.0, 0.75, "A6", None),
        (22.75, 0.85, "F6", None),
        (23.6, 0.4, "G6", None),
        (24.0, 1.0, "E6", None),
        (25.0, 1.5, "E6", Some(Osu)),
        (26.5, 1.5, "D6", None),
        (28.0, 3.0, "E6", Some(Yuri)),
    ],
    sho: &[
        (0.0, 4.0, Aitake::Bo),
        (4.0, 4.0, Aitake::Ichi),
        (8.0, 8.0, Aitake::Otsu),
        (16.0, 4.0, Aitake::Bo),
        (20.0, 4.0, Aitake::Ge),
        (24.0, 8.0, Aitake::Otsu),
    ],
    biwa: &[
        (0.0, &["E2", "B2", "E3", "D4"], &[(1.0, "C#4"), (2.0, "D4")]),
        (4.0, &["E2", "B2", "E3", "B3"], &[]),
        (8.0, &["E2", "E3"], &[]),
        (12.0, &["E2", "E3"], &[]),
        (
            16.0,
            &["E2", "B2", "E3", "D4"],
            &[(1.0, "C#4"), (2.0, "D4")],
        ),
        (20.0, &["E2", "B2", "G3"], &[(1.0, "F#3"), (2.0, "G3")]),
        (24.0, &["E2", "E3"], &[]),
        (28.0, &["E2", "E3"], &[]),
    ],
    koto: &[
        (0.0, KotoPattern::Shizugaki(["D4", "E4", "F#4", "D5"])),
        (4.0, KotoPattern::Kozume("B4")),
        (8.0, KotoPattern::Shizugaki(["E4", "F#4", "A4", "E5"])),
        (12.0, KotoPattern::Kozume("E5")),
        (16.0, KotoPattern::Shizugaki(["D4", "E4", "F#4", "D5"])),
        (20.0, KotoPattern::Kozume("F#4")),
        (24.0, KotoPattern::Shizugaki(["E4", "F#4", "A4", "E5"])),
        (28.0, KotoPattern::Kozume("E5")),
    ],
};
static SECTION_B: Section = Section {
    hichiriki: &[
        (0.0, 2.0, "B4", None),
        (2.0, 2.0, "B4", Some(Osu)),
        (4.0, 0.5, "B4", Some(Tataku)),
        (5.0, 1.0, "B4", None),
        (6.0, 1.0, "A4", None),
        (7.0, 0.5, "F4", None),
        (8.0, 2.0, "B4", Some(Enbai)),
        (10.0, 1.0, "A4", None),
        (11.0, 0.5, "B4", None),
        (12.0, 2.0, "E5", Some(Enbai)),
        (14.0, 1.0, "B4", None),
        (15.0, 0.5, "A4", None),
        (16.0, 1.75, "F5", Some(Enbai)),
        (17.75, 0.25, "E5", None),
        (18.0, 1.0, "A5", Some(Enbai)),
        (19.0, 0.5, "F#5", None),
        (19.5, 0.5, "E5", None),
        (20.0, 0.5, "B4", None),
        (21.0, 1.0, "B4", None),
        (22.0, 1.0, "A4", None),
        (23.0, 0.5, "F4", None),
        (24.0, 2.0, "E5", Some(Enbai)),
        (26.0, 1.0, "E5", Some(Osu)),
        (27.0, 1.0, "D5", None),
        (28.0, 0.5, "E5", None),
        (29.0, 1.0, "E5", None),
        (30.0, 1.0, "E5", Some(Osu)),
    ],
    ryuteki: &[
        (0.0, 2.0, "B5", Some(Yuri)),
        (2.0, 2.0, "B5", Some(Osu)),
        (4.0, 0.5, "B5", Some(Tataku)),
        (5.0, 0.5, "B5", None),
        (5.5, 0.5, "A5", None),
        (6.0, 1.0, "F#5", None),
        (7.0, 0.5, "G5", None),
        (8.0, 1.75, "B5", None),
        (9.75, 0.25, "Bb5", None),
        (10.0, 1.0, "A5", None),
        (11.0, 0.5, "B5", None),
        (12.0, 2.0, "E6", Some(Yuri)),
        (14.0, 0.75, "B5", None),
        (14.75, 0.25, "Bb5", None),
        (15.0, 0.5, "A5", None),
        (16.0, 1.25, "F6", None),
        (17.25, 0.75, "F#6", None),
        (18.0, 1.0, "G6", None),
        (19.0, 0.5, "A6", None),
        (20.0, 1.75, "B6", Some(Yuri)),
        (21.75, 0.25, "Bb6", None),
        (22.0, 1.0, "A6", None),
        (23.0, 0.75, "F6", None),
        (23.75, 0.25, "G6", None),
        (24.0, 1.0, "E6", None),
        (26.0, 1.0, "E6", None),
        (27.0, 1.0, "D6", None),
        (28.0, 0.5, "E6", None),
        (29.0, 1.0, "E6", None),
        (30.0, 1.0, "E6", Some(Osu)),
    ],
    sho: &[
        (0.0, 4.0, Aitake::Ichi),
        (4.0, 2.0, Aitake::Ichi),
        (6.0, 2.0, Aitake::Kotsu),
        (8.0, 4.0, Aitake::Ichi),
        (12.0, 4.0, Aitake::Otsu),
        (16.0, 4.0, Aitake::Ge),
        (20.0, 2.0, Aitake::Ichi),
        (22.0, 2.0, Aitake::Kotsu),
        (24.0, 8.0, Aitake::Otsu),
    ],
    biwa: &[
        (0.0, &["E2", "B2"], &[]),
        (4.0, &["E2", "B2", "E3", "B3"], &[(2.0, "A3"), (3.0, "G3")]),
        (8.0, &["E2", "B2", "E3", "B3"], &[]),
        (12.0, &["E2", "D3"], &[(1.0, "C#3"), (2.0, "D3")]),
        (16.0, &["E2", "B2", "G3"], &[(1.0, "F#3"), (2.0, "G3")]),
        (20.0, &["E2", "B2", "E3", "B3"], &[(2.0, "A3")]),
        (24.0, &["E2", "E3"], &[]),
        (28.0, &["E3"], &[]),
    ],
    koto: &[
        (0.0, KotoPattern::Shizugaki(["B3", "D4", "E4", "B4"])),
        (4.0, KotoPattern::Kozume("A4")),
        (8.0, KotoPattern::Shizugaki(["B3", "D4", "E4", "B4"])),
        (12.0, KotoPattern::Kozume("D4")),
        (16.0, KotoPattern::Shizugaki(["F#3", "A3", "B3", "F#4"])),
        (20.0, KotoPattern::Kozume("B4")),
        (24.0, KotoPattern::Shizugaki(["E3", "F#3", "A3", "E4"])),
        (28.0, KotoPattern::Kozume("E4")),
    ],
};
static SECTION_C: Section = Section {
    hichiriki: &[
        (0.0, 2.0, "E5", None),
        (2.0, 2.0, "E5", Some(Osu)),
        (4.0, 0.5, "E5", Some(Tataku)),
        (5.0, 1.0, "E5", None),
        (6.0, 1.0, "E5", Some(Osu)),
        (8.0, 3.75, "F5", Some(Enbai)),
        (11.75, 0.25, "E5", None),
        (12.0, 0.5, "A5", Some(Enbai)),
        (13.0, 1.0, "A5", None),
        (14.0, 1.0, "A5", Some(Osu)),
        (16.0, 2.0, "B4", None),
        (18.0, 1.0, "C5", None),
        (20.0, 2.0, "B4", None),
        (22.0, 1.5, "A4", None),
        (23.5, 0.25, "G4", None),
        (23.75, 0.25, "C5", None),
        (24.0, 1.0, "A5", Some(Enbai)),
        (26.0, 2.0, "A5", None),
        (28.0, 3.0, "A5", Some(Osu)),
    ],
    ryuteki: &[
        (0.0, 2.0, "E6", Some(Yuri)),
        (2.0, 2.0, "E6", Some(Osu)),
        (4.0, 0.5, "E6", Some(Tataku)),
        (5.0, 0.5, "E6", None),
        (5.5, 0.5, "D6", None),
        (6.0, 1.0, "C#6", None),
        (8.0, 1.75, "F6", None),
        (9.75, 0.25, "F#6", None),
        (10.0, 1.0, "G6", None),
        (11.0, 0.5, "G6", Some(Tataku)),
        (11.5, 0.5, "B6", None),
        (12.0, 0.5, "A6", None),
        (13.0, 1.0, "A6", None),
        (14.0, 1.0, "A6", Some(Osu)),
        (16.0, 2.0, "C#6", None),
        (18.0, 2.0, "D6", None),
        (20.0, 0.5, "C#6", None),
        (21.0, 0.5, "C#6", None),
        (21.5, 0.5, "D6", None),
        (22.0, 2.0, "A5", None),
        (24.0, 1.0, "A5", Some(Tataku)),
        (26.0, 2.0, "A5", Some(Yuri)),
        (28.0, 3.0, "A5", Some(Osu)),
    ],
    sho: &[
        (0.0, 8.0, Aitake::Otsu),
        (8.0, 4.0, Aitake::Ge),
        (12.0, 4.0, Aitake::Kotsu),
        (16.0, 2.0, Aitake::Ichi),
        (18.0, 4.0, Aitake::Ku),
        (22.0, 2.0, Aitake::Ichi),
        (24.0, 8.0, Aitake::Kotsu),
    ],
    biwa: &[
        (0.0, &["E2", "E3"], &[]),
        (4.0, &["E3"], &[]),
        (8.0, &["E2", "B2", "F#3"], &[(1.0, "E3"), (2.0, "F#3")]),
        (12.0, &["A3"], &[]),
        (16.0, &["E2", "B2", "E3", "B3"], &[]),
        (20.0, &["E2", "B2", "E3", "C#4"], &[(2.0, "A3")]),
        (24.0, &["E2", "B2", "A3"], &[]),
        (28.0, &["A3"], &[]),
    ],
    koto: &[
        (0.0, KotoPattern::Shizugaki(["E3", "F#3", "A3", "E4"])),
        (4.0, KotoPattern::Kozume("E4")),
        (8.0, KotoPattern::Shizugaki(["F#3", "A3", "B3", "F#4"])),
        (12.0, KotoPattern::Kozume("A4")),
        (16.0, KotoPattern::Shizugaki(["B3", "D4", "E4", "B4"])),
        (20.0, KotoPattern::Kozume("B4")),
        (24.0, KotoPattern::Shizugaki(["A3", "B3", "D4", "A4"])),
        (28.0, KotoPattern::Kozume("A4")),
    ],
};
/// The coda. The winds and drums close first, then the biwa, then the koto.
static TOMEDE: Section = Section {
    hichiriki: &[
        (0.0, 2.0, "E5", None),
        (2.0, 1.0, "D5", None),
        (3.0, 1.0, "B4", None),
        (4.0, 3.2, "E5", Some(Enbai)),
    ],
    ryuteki: &[
        (0.0, 2.0, "E6", Some(Yuri)),
        (2.0, 1.0, "D6", None),
        (3.0, 1.0, "B5", None),
        (4.0, 3.4, "E6", Some(Yuri)),
    ],
    sho: &[(0.0, 7.6, Aitake::Otsu)],
    biwa: &[
        (0.0, &["E2", "E3"], &[]),
        (4.0, &["E2", "B2", "E3", "B3"], &[]),
        (9.0, &["E2", "B2", "E3", "B3"], &[(1.2, "A3")]),
        (11.2, &["E2", "E3"], &[]),
    ],
    koto: &[
        (0.0, KotoPattern::Shizugaki(["E4", "F#4", "A4", "E5"])),
        (4.0, KotoPattern::Kozume("E5")),
        (12.2, KotoPattern::Kozume("B4")),
        (12.9, KotoPattern::Kozume("A4")),
        (13.7, KotoPattern::Kozume("E4")),
    ],
};

/// Shō pipe clusters, named after the lowest pipe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Aitake {
    Bo,
    Ichi,
    Otsu,
    Kotsu,
    Ge,
    Ku,
}
impl Aitake {
    fn pipes(self) -> [&'static str; 6] {
        match self {
            Self::Bo => ["D5", "E5", "A5", "B5", "E6", "F#6"],
            Self::Ichi => ["B4", "D5", "E5", "A5", "B5", "F#6"],
            Self::Otsu => ["E5", "A5", "B5", "D6", "E6", "F#6"],
            Self::Kotsu => ["A4", "E5", "A5", "B5", "E6", "F#6"],
            Self::Ge => ["F#5", "G#5", "A5", "B5", "D6", "F#6"],
            Self::Ku => ["C#5", "D5", "E5", "G#5", "A5", "B5"],
        }
    }
}
#[derive(Clone, Copy)]
enum KotoPattern {
    /// Slow rake: middle, low and middle strings, then a grace onto the octave.
    Shizugaki([&'static str; 4]),
    /// One thumb stroke.
    Kozume(&'static str),
}

const TAIKO_NOTE: u8 = 48;
const TAIKO_SOFT: u8 = 74;
const TAIKO_STRONG: u8 = 122;
const SHOKO_NOTE: u8 = 81;
pub const KAKKO_HIGH_NOTE: u8 = 76;
const KAKKO_LOW_NOTE: u8 = 77;
/// The ordinary 16-beat kakko pattern before its closing roll: single strokes
/// that crowd together into the strong taiko stroke.
const KAKKO_APPROACH: [(f32, u8); 14] = [
    (0.0, 92),
    (4.0, 84),
    (5.0, 66),
    (5.5, 68),
    (6.0, 72),
    (6.33, 66),
    (6.67, 68),
    (7.0, 74),
    (7.25, 70),
    (7.5, 76),
    (7.75, 82),
    (7.88, 60),
    (7.94, 66),
    (8.0, 100),
];
/// The doubled pattern spans eight beats, half a cycle.
const KAKKO_KUWAE_FIGURE: [(f32, u8); 7] = [
    (2.0, 86),
    (2.5, 74),
    (3.0, 82),
    (3.33, 72),
    (3.67, 78),
    (3.83, 84),
    (4.0, 104),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SequenceLayer {
    Hichiriki,
    Ryuteki,
    Sho,
    Koto,
    Biwa,
    Taiko,
    Shoko,
    Kakko,
}
impl SequenceLayer {
    /// The ryūteki and the drums play alone until the first strong taiko
    /// stroke. The other winds and the biwa join there, and the koto a
    /// measure later.
    fn entry_beat(self) -> f32 {
        match self {
            Self::Ryuteki | Self::Taiko | Self::Shoko | Self::Kakko => 0.0,
            Self::Hichiriki | Self::Sho | Self::Biwa => OBACHI_OFFSET_BEATS,
            Self::Koto => OBACHI_OFFSET_BEATS + 4.0,
        }
    }
}
/// Wind ornaments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrnamentMark {
    /// Let the tone sink, then press it out again on the same pitch.
    Osu,
    /// Tap the neighboring finger hole at the attack.
    Tataku,
    /// Slide slowly into the pitch on the breath.
    Enbai,
    /// Widen the vibrato as the tone is held.
    Yuri,
}
#[derive(Clone, Copy, Debug)]
pub struct SequenceEvent {
    pub t: f64,
    pub on: bool,
    pub note: u8,
    pub vel: u8,
    pub layer: SequenceLayer,
    #[cfg_attr(
        not(any(
            target_os = "macos",
            target_os = "windows",
            all(target_os = "linux", feature = "linux-builtin-synth")
        )),
        allow(dead_code)
    )]
    pub ornament: Option<OrnamentMark>,
}
#[derive(Clone, Debug)]
struct NoteSpec {
    start_beats: f32,
    duration_beats: f32,
    note: u8,
    layer: SequenceLayer,
    velocity: u8,
    ornament: Option<OrnamentMark>,
}
impl NoteSpec {
    fn new(
        layer: SequenceLayer,
        start_beats: f32,
        duration_beats: f32,
        note: u8,
        velocity: u8,
    ) -> Self {
        Self {
            start_beats,
            duration_beats,
            note,
            layer,
            velocity,
            ornament: None,
        }
    }
    fn end_beats(&self) -> f32 {
        self.start_beats + self.duration_beats
    }
}

/// The beat clock. Times are double precision because one pass lasts more
/// than nine minutes at 48 kHz.
#[derive(Clone)]
pub struct ScoreTimeline {
    times: Vec<f64>,
}
impl ScoreTimeline {
    fn new() -> Self {
        let step = 1.0 / TEMPO_SUBDIVISIONS_PER_BEAT as f32;
        let steps = (TOTAL_BEATS / step).round() as usize;
        let mut times = Vec::with_capacity(steps + 1);
        let mut elapsed = 0.0;
        times.push(elapsed);
        for idx in 0..steps {
            elapsed += f64::from(seconds_per_beat((idx as f32 + 0.5) * step) * step);
            times.push(elapsed);
        }
        Self { times }
    }
    pub fn total_seconds(&self) -> f64 {
        *self.times.last().unwrap_or(&0.0)
    }
    pub fn seconds_at(&self, beat: f32) -> f64 {
        let position = beat.clamp(0.0, TOTAL_BEATS) * TEMPO_SUBDIVISIONS_PER_BEAT as f32;
        let idx = (position.floor() as usize).min(self.times.len() - 2);
        let (from, to) = (self.times[idx], self.times[idx + 1]);
        (to - from).mul_add(f64::from(position - idx as f32), from)
    }
    #[cfg_attr(
        not(any(
            target_os = "macos",
            target_os = "windows",
            all(target_os = "linux", feature = "linux-builtin-synth")
        )),
        allow(dead_code)
    )]
    pub fn beat_at(&self, seconds: f64) -> f32 {
        let seconds = seconds.clamp(0.0, self.total_seconds());
        let idx = self
            .times
            .partition_point(|&time| time <= seconds)
            .clamp(1, self.times.len() - 1)
            - 1;
        let (from, to) = (self.times[idx], self.times[idx + 1]);
        let position = idx as f64 + (seconds - from) / (to - from);
        (position / TEMPO_SUBDIVISIONS_PER_BEAT as f64) as f32
    }
    pub fn average_seconds_per_beat(&self) -> f64 {
        self.total_seconds() / f64::from(TOTAL_BEATS)
    }
}
fn seconds_per_beat(beat: f32) -> f32 {
    let next = TEMPO_ARC
        .partition_point(|&(at, _)| at <= beat)
        .clamp(1, TEMPO_ARC.len() - 1);
    let ((from, slow), (to, fast)) = (TEMPO_ARC[next - 1], TEMPO_ARC[next]);
    let base = (fast - slow).mul_add((beat - from) / (to - from), slow);
    // Hold back slightly into the strong taiko stroke, most of all at the start.
    let approach = beat.rem_euclid(HYOSHI_BEATS) - (OBACHI_OFFSET_BEATS - 2.0);
    let hold = if (0.0..2.0).contains(&approach) {
        (PI * approach * 0.5).sin() * (1.0 - beat / TOTAL_BEATS) * 0.09
    } else {
        0.0
    };
    base * (1.0 + hold)
}

/// Every section of one pass with its first beat, including the coda.
fn sections() -> impl Iterator<Item = (f32, &'static Section)> {
    FORM.into_iter()
        .chain([&TOMEDE])
        .enumerate()
        .map(|(idx, section)| (idx as f32 * SECTION_BEATS, section))
}
/// The ensemble grows from the bare opening to the doubled drums.
fn dynamics(beat: f32) -> f32 {
    if beat >= TOMEDE_BEAT {
        0.84
    } else {
        (beat / KUWAE_BEAT).min(1.0).mul_add(0.14, 0.86)
    }
}
fn velocity_at(beat: f32, velocity: u8) -> u8 {
    (f32::from(velocity) * dynamics(beat)).round() as u8
}
fn wind_specs(layer: SequenceLayer) -> Vec<NoteSpec> {
    let mut specs = Vec::new();
    for (base, section) in sections() {
        let (notes, velocity) = if layer == SequenceLayer::Ryuteki {
            (section.ryuteki, 100)
        } else {
            (section.hichiriki, 106)
        };
        for &(offset, duration, name, ornament) in notes {
            let start = base + offset;
            if start < layer.entry_beat() {
                continue;
            }
            let mut spec = NoteSpec::new(
                layer,
                start,
                duration,
                note_name_to_midi(name),
                velocity_at(start, velocity),
            );
            spec.ornament = ornament;
            specs.push(spec);
        }
    }
    specs
}
/// Loosen the written onsets, then join the notes of a slur on one breath.
/// A written rest keeps its length.
fn perform_winds(notes: &mut [NoteSpec], spread: f32, seed: u64) {
    let written: Vec<_> = notes
        .iter()
        .map(|note| (note.start_beats, note.end_beats()))
        .collect();
    let mut rng = ScoreRng::new(seed);
    for note in notes.iter_mut() {
        // The players meet on the strong stroke and drift apart around it.
        let on_obachi =
            (note.start_beats.rem_euclid(HYOSHI_BEATS) - OBACHI_OFFSET_BEATS).abs() < 0.01;
        if !on_obachi && note.start_beats > 0.0 {
            note.start_beats = rng
                .next_gaussian()
                .clamp(-2.0, 2.0)
                .mul_add(spread, note.start_beats);
        }
    }
    for idx in 0..notes.len() {
        let slurred = written
            .get(idx + 1)
            .filter(|next| next.0 - written[idx].1 < 0.05)
            .map(|_| notes[idx + 1].start_beats - 0.004);
        let note = &mut notes[idx];
        note.duration_beats = slurred.unwrap_or(written[idx].1) - note.start_beats;
    }
}
/// Hand changes (te-utsuri): shared pipes sound through, leaving pipes close
/// just ahead of the beat and new pipes open one after another into it.
fn sho_specs() -> Vec<NoteSpec> {
    let entry = SequenceLayer::Sho.entry_beat();
    let chords: Vec<_> = sections()
        .flat_map(|(base, section)| {
            section
                .sho
                .iter()
                .map(move |&(offset, duration, chord)| (base + offset, duration, chord))
        })
        .filter(|&(start, ..)| start >= entry)
        .collect();
    let mut specs: Vec<NoteSpec> = Vec::new();
    let mut held: Vec<usize> = Vec::new();
    for (start, duration, chord) in chords {
        let pipes = chord.pipes().map(note_name_to_midi);
        let end = start + duration;
        let fresh_breath = held.is_empty();
        held.retain(|&idx| {
            let keep = pipes.contains(&specs[idx].note);
            if !keep {
                specs[idx].duration_beats = start - 0.16 - specs[idx].start_beats;
            }
            keep
        });
        let mut opened = 0.0;
        for note in pipes {
            if let Some(&idx) = held.iter().find(|&&idx| specs[idx].note == note) {
                specs[idx].duration_beats = end - specs[idx].start_beats;
                continue;
            }
            let lead = if fresh_breath { 0.0 } else { -0.22 };
            let at = 0.08_f32.mul_add(opened, start + lead);
            opened += 1.0;
            held.push(specs.len());
            specs.push(NoteSpec::new(
                SequenceLayer::Sho,
                at,
                end - at,
                note,
                velocity_at(start, 92),
            ));
        }
    }
    specs
}
fn koto_specs() -> Vec<NoteSpec> {
    let mut specs = Vec::new();
    let mut pluck = |beat: f32, duration: f32, name: &str, velocity: u8| {
        specs.push(NoteSpec::new(
            SequenceLayer::Koto,
            beat,
            duration,
            note_name_to_midi(name),
            velocity_at(beat, velocity),
        ));
    };
    for (base, section) in sections() {
        for &(offset, pattern) in section.koto {
            let beat = base + offset;
            if beat < SequenceLayer::Koto.entry_beat() {
                continue;
            }
            match pattern {
                KotoPattern::Shizugaki([low, middle, grace, octave]) => {
                    pluck(beat, 1.0, middle, 84);
                    pluck(beat + 1.0, 0.5, low, 90);
                    pluck(beat + 1.5, 0.5, middle, 92);
                    pluck(beat + 1.88, 1.0, grace, 72);
                    pluck(beat + 2.0, 2.0, octave, 100);
                }
                KotoPattern::Kozume(string) => pluck(beat, 3.0, string, 104),
            }
        }
    }
    specs
}
fn biwa_specs() -> Vec<NoteSpec> {
    let mut specs = Vec::new();
    for (base, section) in sections() {
        for &(offset, strings, left_hand) in section.biwa {
            let beat = base + offset;
            if beat < SequenceLayer::Biwa.entry_beat() {
                continue;
            }
            let strokes = strings.iter().rev().enumerate().map(|(idx, &name)| {
                // The plectrum crosses the lower strings on its way to the beat.
                let at = (idx as f32).mul_add(-0.11, beat);
                (at, name, if idx == 0 { 112 } else { 92 })
            });
            let tapped = left_hand
                .iter()
                .map(|&(offset, name)| (beat + offset, name, 70));
            for (at, name, velocity) in strokes.chain(tapped) {
                specs.push(NoteSpec::new(
                    SequenceLayer::Biwa,
                    at,
                    2.0,
                    note_name_to_midi(name),
                    velocity_at(beat, velocity),
                ));
            }
        }
    }
    specs
}
fn taiko_strokes() -> Vec<(f32, u8)> {
    let mut strokes = Vec::new();
    let cycles = (TOTAL_BEATS / HYOSHI_BEATS) as usize;
    for cycle in 0..cycles {
        let base = cycle as f32 * HYOSHI_BEATS;
        strokes.push((base + 6.0, TAIKO_SOFT));
        strokes.push((base + OBACHI_OFFSET_BEATS, TAIKO_STRONG));
        if (KUWAE_BEAT..TOMEDE_BEAT).contains(&base) {
            strokes.push((base + 14.0, TAIKO_SOFT));
            strokes.push((base + HYOSHI_BEATS, TAIKO_STRONG));
        } else if base + HYOSHI_BEATS == KUWAE_BEAT {
            // The first doubled stroke announces the return of A.
            strokes.push((base + 14.0, TAIKO_SOFT));
            strokes.push((KUWAE_BEAT, TAIKO_STRONG));
        }
    }
    strokes
}
fn shoko_strokes() -> Vec<(f32, u8)> {
    let mut strokes = Vec::new();
    let mut beat = 0.0;
    while beat <= TOMEDE_BEAT + OBACHI_OFFSET_BEATS {
        if beat.rem_euclid(OBACHI_OFFSET_BEATS) < 0.5 {
            strokes.push((beat - 0.09, 66));
        }
        strokes.push((beat + 0.015, 98));
        beat += 4.0;
    }
    strokes.retain(|&(beat, _)| beat >= 0.0);
    strokes
}
fn kakko_strokes() -> Vec<(f32, u8)> {
    fn roll(base: f32, count: usize) -> impl Iterator<Item = (f32, u8)> {
        (0..count).map(move |idx| {
            let accent = if idx % 4 == 0 { 82 } else { 62 };
            (0.25_f32.mul_add(idx as f32, base), accent)
        })
    }
    let mut strokes = Vec::new();
    let mut base = 0.0;
    while base < KUWAE_BEAT {
        strokes.extend(KAKKO_APPROACH.map(|(offset, velocity)| (base + offset, velocity)));
        strokes.extend(roll(base + 12.0, 16));
        base += HYOSHI_BEATS;
    }
    let mut base = KUWAE_BEAT - 4.0;
    while base < TOMEDE_BEAT {
        let figure = KAKKO_KUWAE_FIGURE.map(|(offset, velocity)| (base + offset, velocity));
        strokes.extend(
            roll(base, 8)
                .chain(figure)
                .chain(roll(base + 6.0, 8))
                .filter(|(beat, _)| (KUWAE_BEAT..TOMEDE_BEAT).contains(beat)),
        );
        base += OBACHI_OFFSET_BEATS;
    }
    strokes.extend(KAKKO_APPROACH.map(|(offset, velocity)| (TOMEDE_BEAT + offset, velocity)));
    strokes.sort_by(|left, right| left.0.total_cmp(&right.0));
    strokes.dedup_by(|later, earlier| later.0 - earlier.0 < 0.03);
    strokes
}
fn percussion_specs() -> Vec<NoteSpec> {
    let taiko = taiko_strokes()
        .into_iter()
        .map(|(beat, velocity)| (SequenceLayer::Taiko, beat, TAIKO_NOTE, velocity));
    let shoko = shoko_strokes()
        .into_iter()
        .map(|(beat, velocity)| (SequenceLayer::Shoko, beat, SHOKO_NOTE, velocity));
    // The two kakko heads alternate.
    let kakko = kakko_strokes()
        .into_iter()
        .enumerate()
        .map(|(idx, (beat, velocity))| {
            let head = if idx % 2 == 0 {
                KAKKO_HIGH_NOTE
            } else {
                KAKKO_LOW_NOTE
            };
            (SequenceLayer::Kakko, beat, head, velocity)
        });
    taiko
        .chain(shoko)
        .chain(kakko)
        .map(|(layer, beat, note, velocity)| {
            NoteSpec::new(layer, beat, 0.06, note, velocity_at(beat, velocity))
        })
        .collect()
}

/// Slow swell over one percussion cycle, shared with the animated banner.
pub fn hyoshi_breath_scalar(beat: f32) -> f32 {
    let phase = beat.rem_euclid(HYOSHI_BEATS) / HYOSHI_BEATS;
    let sin = (PI * phase).sin();
    0.55_f32.mul_add(sin * sin, 0.45)
}
#[cfg_attr(
    not(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", feature = "linux-builtin-synth")
    )),
    allow(dead_code)
)]
pub fn layer_intonation_cents(layer: SequenceLayer, note: u8) -> f32 {
    let base_offset = 1200.0 * (A4_TUNING_HZ / 440.0).log2();
    let scale_adjust = match note % 12 {
        1 | 6 => -8.0, // C#, F#
        2 => -3.0,     // D
        4 | 9 => -3.5, // E, A
        11 => 3.5,     // B
        _ => 0.0,
    };
    match layer {
        SequenceLayer::Hichiriki
        | SequenceLayer::Ryuteki
        | SequenceLayer::Sho
        | SequenceLayer::Koto
        | SequenceLayer::Biwa => base_offset + scale_adjust,
        _ => 0.0,
    }
}
#[derive(Clone)]
struct MidiEvent {
    tick: u32,
    order: u8,
    data: Vec<u8>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum MidiTrackId {
    Hichiriki,
    Ryuteki,
    Sho,
    Koto,
    Biwa,
    Percussion,
}
#[derive(Clone, Copy)]
struct MidiTrackConfig {
    id: MidiTrackId,
    name: &'static str,
    channel: u8,
    program: Option<u8>,
    volume: u8,
    pan: u8,
    reverb: u8,
    expression: u8,
}
const MIDI_TRACKS: [MidiTrackConfig; 6] = [
    MidiTrackConfig {
        id: MidiTrackId::Hichiriki,
        name: "Hichiriki",
        channel: 0,
        program: Some(81), // Sawtooth lead
        volume: 98,
        pan: 54,
        reverb: 46,
        expression: 112,
    },
    MidiTrackConfig {
        id: MidiTrackId::Ryuteki,
        name: "Ryuteki",
        channel: 1,
        program: Some(80), // Square lead
        volume: 92,
        pan: 78,
        reverb: 38,
        expression: 106,
    },
    MidiTrackConfig {
        id: MidiTrackId::Sho,
        name: "Sho",
        channel: 2,
        program: Some(90), // Polysynth pad
        volume: 84,
        pan: 64,
        reverb: 58,
        expression: 102,
    },
    MidiTrackConfig {
        id: MidiTrackId::Koto,
        name: "Koto",
        channel: 3,
        program: Some(98), // Crystal
        volume: 88,
        pan: 86,
        reverb: 26,
        expression: 104,
    },
    MidiTrackConfig {
        id: MidiTrackId::Biwa,
        name: "Biwa",
        channel: 4,
        program: Some(38), // Synth bass
        volume: 86,
        pan: 46,
        reverb: 18,
        expression: 100,
    },
    MidiTrackConfig {
        id: MidiTrackId::Percussion,
        name: "Percussion",
        channel: 9,
        program: None,
        volume: 108,
        pan: 64,
        reverb: 20,
        expression: 112,
    },
];
/// The built-in score in a file of this process, for an external player; removed on drop.
///
/// Other accounts can write in a shared temporary directory. The name is therefore random and
/// the file must be new: under a fixed name, a link that another account left there would make
/// this process overwrite the file that the link names.
pub struct DemoMidiFile(PathBuf);
impl DemoMidiFile {
    /// Create a file that did not exist in `directory` and write `score` to it.
    fn create(directory: &Path, score: &[u8]) -> io::Result<Self> {
        let path = directory.join(format!(
            "iroha_monitor_etenraku_{:032x}.mid",
            rand::random::<u128>()
        ));
        Self::create_at(path, score)
    }
    fn create_at(path: PathBuf, score: &[u8]) -> io::Result<Self> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        let owned = Self(path);
        io::Write::write_all(&mut file, score)?;
        Ok(owned)
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for DemoMidiFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
pub fn write_demo_midi_file() -> Result<DemoMidiFile> {
    let (events, timeline) = synth_events();
    let ticks_per_beat = MIDI_TICKS_PER_BEAT;
    let seconds_per_beat = timeline.average_seconds_per_beat();
    let tempo_micros = (seconds_per_beat * 1_000_000.0).round() as u32;
    let end_tick = seconds_to_ticks(timeline.total_seconds(), seconds_per_beat, ticks_per_beat);
    let mut conductor = vec![
        track_name_event(0, "Conductor"),
        tempo_event(0, tempo_micros),
        time_signature_event(0),
        end_of_track_event(end_tick),
    ];
    conductor.sort_by(|left, right| {
        left.tick
            .cmp(&right.tick)
            .then_with(|| left.order.cmp(&right.order))
    });
    let mut file = Vec::new();
    file.extend_from_slice(b"MThd");
    file.extend_from_slice(&6u32.to_be_bytes());
    file.extend_from_slice(&1u16.to_be_bytes());
    file.extend_from_slice(
        &u16::try_from(MIDI_TRACKS.len() + 1)
            .unwrap_or(1)
            .to_be_bytes(),
    );
    file.extend_from_slice(&ticks_per_beat.to_be_bytes());
    write_track_chunk(&mut file, &encode_midi_track(conductor));
    for track in MIDI_TRACKS {
        let mut track_events = vec![track_name_event(0, track.name)];
        if let Some(program) = track.program {
            track_events.push(program_event(0, track.channel, program));
        }
        track_events.push(controller_event(0, track.channel, 0x07, track.volume));
        track_events.push(controller_event(0, track.channel, 0x0A, track.pan));
        track_events.push(controller_event(0, track.channel, 0x0B, track.expression));
        track_events.push(controller_event(0, track.channel, 0x5B, track.reverb));
        for event in &events {
            if midi_track_id(event.layer) != track.id {
                continue;
            }
            let tick = seconds_to_ticks(event.t, seconds_per_beat, ticks_per_beat);
            track_events.push(note_event(
                tick,
                event.on,
                track.channel,
                event.note,
                event.vel.min(127),
            ));
        }
        track_events.push(end_of_track_event(end_tick));
        let encoded = encode_midi_track(track_events);
        write_track_chunk(&mut file, &encoded);
    }
    Ok(DemoMidiFile::create(&std::env::temp_dir(), &file)?)
}
pub fn synth_events() -> (Vec<SequenceEvent>, ScoreTimeline) {
    let timeline = ScoreTimeline::new();
    let mut hichiriki = wind_specs(SequenceLayer::Hichiriki);
    perform_winds(&mut hichiriki, 0.014, 0xB137_1F11);
    let mut ryuteki = wind_specs(SequenceLayer::Ryuteki);
    perform_winds(&mut ryuteki, 0.011, 0xC001_FEED);
    let mut specs = [
        hichiriki,
        ryuteki,
        sho_specs(),
        koto_specs(),
        biwa_specs(),
        percussion_specs(),
    ]
    .concat();
    specs.sort_by(|left, right| left.start_beats.total_cmp(&right.start_beats));
    let mut events = Vec::with_capacity(specs.len() * 2);
    for spec in specs {
        let start = timeline.seconds_at(spec.start_beats);
        let end = timeline.seconds_at(spec.end_beats()).max(start + 0.01);
        let attack = SequenceEvent {
            t: start,
            on: true,
            note: spec.note,
            vel: spec.velocity,
            layer: spec.layer,
            ornament: spec.ornament,
        };
        events.push(attack);
        events.push(SequenceEvent {
            t: end.min(timeline.total_seconds()),
            on: false,
            vel: RELEASE_VELOCITY,
            ornament: None,
            ..attack
        });
    }
    events.sort_by(|left, right| {
        left.t
            .partial_cmp(&right.t)
            .unwrap_or(Ordering::Equal)
            .then_with(|| left.on.cmp(&right.on))
            .then_with(|| left.note.cmp(&right.note))
    });
    (events, timeline)
}
fn midi_track_id(layer: SequenceLayer) -> MidiTrackId {
    match layer {
        SequenceLayer::Hichiriki => MidiTrackId::Hichiriki,
        SequenceLayer::Ryuteki => MidiTrackId::Ryuteki,
        SequenceLayer::Sho => MidiTrackId::Sho,
        SequenceLayer::Koto => MidiTrackId::Koto,
        SequenceLayer::Biwa => MidiTrackId::Biwa,
        SequenceLayer::Taiko | SequenceLayer::Shoko | SequenceLayer::Kakko => {
            MidiTrackId::Percussion
        }
    }
}
fn track_name_event(tick: u32, name: &str) -> MidiEvent {
    let mut data = vec![0xFF, 0x03, u8::try_from(name.len()).unwrap_or(0)];
    data.extend_from_slice(name.as_bytes());
    MidiEvent {
        tick,
        order: 0,
        data,
    }
}
fn tempo_event(tick: u32, tempo_micros: u32) -> MidiEvent {
    MidiEvent {
        tick,
        order: 0,
        data: vec![
            0xFF,
            0x51,
            0x03,
            (tempo_micros >> 16) as u8,
            (tempo_micros >> 8) as u8,
            tempo_micros as u8,
        ],
    }
}
fn time_signature_event(tick: u32) -> MidiEvent {
    MidiEvent {
        tick,
        order: 0,
        data: vec![0xFF, 0x58, 0x04, 4, 2, 24, 8],
    }
}
fn program_event(tick: u32, channel: u8, program: u8) -> MidiEvent {
    MidiEvent {
        tick,
        order: 0,
        data: vec![0xC0 | channel, program],
    }
}
fn controller_event(tick: u32, channel: u8, controller: u8, value: u8) -> MidiEvent {
    MidiEvent {
        tick,
        order: 0,
        data: vec![0xB0 | channel, controller, value],
    }
}
fn note_event(tick: u32, on: bool, channel: u8, note: u8, velocity: u8) -> MidiEvent {
    MidiEvent {
        tick,
        order: if on { 2 } else { 1 },
        data: vec![
            if on { 0x90 | channel } else { 0x80 | channel },
            note,
            velocity,
        ],
    }
}
fn end_of_track_event(tick: u32) -> MidiEvent {
    MidiEvent {
        tick,
        order: 3,
        data: vec![0xFF, 0x2F, 0x00],
    }
}
fn encode_midi_track(mut events: Vec<MidiEvent>) -> Vec<u8> {
    events.sort_by(|left, right| {
        left.tick
            .cmp(&right.tick)
            .then_with(|| left.order.cmp(&right.order))
    });
    let mut bytes = Vec::new();
    let mut last_tick = 0;
    for event in events {
        write_var_len(event.tick.saturating_sub(last_tick), &mut bytes);
        bytes.extend_from_slice(&event.data);
        last_tick = event.tick;
    }
    bytes
}
fn write_track_chunk(file: &mut Vec<u8>, track_bytes: &[u8]) {
    file.extend_from_slice(b"MTrk");
    file.extend_from_slice(&(track_bytes.len() as u32).to_be_bytes());
    file.extend_from_slice(track_bytes);
}
fn note_name_to_midi(name: &str) -> u8 {
    let (prefix, octave_str) = name.split_at(name.len() - 1);
    let octave: i32 = octave_str.parse().expect("invalid octave");
    let semitone = match prefix {
        "C" => 0,
        "C#" | "Db" => 1,
        "D" => 2,
        "D#" | "Eb" => 3,
        "E" => 4,
        "F" => 5,
        "F#" | "Gb" => 6,
        "G" => 7,
        "G#" | "Ab" => 8,
        "A" => 9,
        "A#" | "Bb" => 10,
        "B" => 11,
        _ => panic!("unsupported note name: {name}"),
    };
    let midi = 12 * (octave + 1) + semitone;
    midi.clamp(0, 127) as u8
}
fn seconds_to_ticks(seconds: f64, seconds_per_beat: f64, ticks_per_beat: u16) -> u32 {
    (seconds / seconds_per_beat * f64::from(ticks_per_beat)).round() as u32
}
#[derive(Clone, Debug)]
struct ScoreRng(u64);
impl ScoreRng {
    fn new(seed: u64) -> Self {
        let seed = if seed == 0 { 0x000D_ECAF_CAFE } else { seed };
        Self(seed)
    }
    fn next_u32(&mut self) -> u32 {
        // Simple splitmix64 variant; sufficient for deterministic humanisation.
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        (z >> 32) as u32
    }
    fn next_f32(&mut self) -> f32 {
        let bits = 0x3F80_0000 | (self.next_u32() >> 9);
        f32::from_bits(bits) - 1.0
    }
    fn next_gaussian(&mut self) -> f32 {
        let u1 = self.next_f32().abs().max(1.0e-6);
        let u2 = self.next_f32();
        (-2.0 * u1.ln()).sqrt() * (2.0 * PI * u2).cos()
    }
}
fn write_var_len(mut value: u32, out: &mut Vec<u8>) {
    let mut buffer = [0u8; 4];
    let mut index = 3;
    buffer[index] = (value & 0x7F) as u8;
    while {
        value >>= 7;
        value > 0
    } {
        index -= 1;
        buffer[index] = ((value & 0x7F) as u8) | 0x80;
    }
    out.extend_from_slice(&buffer[index..]);
}
#[cfg(test)]
mod tests {
    use super::*;

    fn attacks(events: &[SequenceEvent], layer: SequenceLayer) -> Vec<SequenceEvent> {
        events
            .iter()
            .filter(|event| event.on && event.layer == layer)
            .copied()
            .collect()
    }

    #[test]
    fn note_name_conversion() {
        assert_eq!(note_name_to_midi("C4"), 60);
        assert_eq!(note_name_to_midi("A4"), 69);
        assert_eq!(note_name_to_midi("C#5"), 73);
        assert_eq!(note_name_to_midi("Bb5"), 82);
    }

    #[test]
    fn timeline_quickens_through_the_form_and_relaxes_in_the_coda() {
        let timeline = ScoreTimeline::new();
        let cycle = |index: f32| {
            let start = index * HYOSHI_BEATS;
            timeline.seconds_at(start + HYOSHI_BEATS) - timeline.seconds_at(start)
        };
        let cycles = TOMEDE_BEAT / HYOSHI_BEATS;
        for index in 1..cycles as usize {
            assert!(cycle(index as f32) < cycle(index as f32 - 1.0));
        }
        assert!(cycle(cycles - 1.0) < cycle(0.0) * 0.75);
        assert!(cycle(cycles) > cycle(cycles - 1.0));
        // The real performance takes a little over nine minutes.
        assert!((520.0..600.0).contains(&timeline.total_seconds()));
        for beat in [0.0, 7.3, 8.0, 100.25, TOMEDE_BEAT, TOTAL_BEATS] {
            assert!((timeline.beat_at(timeline.seconds_at(beat)) - beat).abs() < 0.001);
        }
    }

    #[test]
    fn synth_events_are_ordered_and_paired_within_one_pass() {
        let (events, timeline) = synth_events();
        assert!(events.is_sorted_by(|a, b| a.t <= b.t));
        assert!(events[0].t >= 0.0);
        assert!(events.last().unwrap().t <= timeline.total_seconds());
        assert_eq!(
            events.iter().filter(|event| event.on).count() * 2,
            events.len()
        );
        assert!(events.iter().all(|event| (1..=127).contains(&event.vel)));
    }

    #[test]
    fn flute_and_drums_open_and_the_ensemble_joins_at_the_strong_stroke() {
        let (events, timeline) = synth_events();
        for (layer, beat) in [
            (SequenceLayer::Ryuteki, 0.0),
            (SequenceLayer::Kakko, 0.0),
            (SequenceLayer::Shoko, 0.0),
            (SequenceLayer::Hichiriki, 8.0),
            (SequenceLayer::Sho, 8.0),
            (SequenceLayer::Biwa, 8.0),
            (SequenceLayer::Koto, 12.0),
        ] {
            let entry = timeline.beat_at(attacks(&events, layer)[0].t);
            assert!((entry - beat).abs() < 0.12, "{layer:?} enters at {entry}");
        }
    }

    #[test]
    fn drums_meet_on_every_strong_stroke_and_double_when_a_returns() {
        let (events, timeline) = synth_events();
        let struck = |layer, beat: f32| {
            let at = timeline.seconds_at(beat);
            attacks(&events, layer)
                .iter()
                .any(|event| (event.t - at).abs() < 0.05)
        };
        let taiko = attacks(&events, SequenceLayer::Taiko);
        let strong: Vec<_> = taiko.iter().filter(|event| event.vel > 90).collect();
        for event in &strong {
            let beat = timeline.beat_at(event.t);
            assert!(struck(SequenceLayer::Shoko, beat), "no shōkō at {beat}");
            assert!(struck(SequenceLayer::Kakko, beat), "no kakko at {beat}");
        }
        let count = |from: f32, to: f32| {
            strong
                .iter()
                .filter(|event| (from..to).contains(&timeline.beat_at(event.t)))
                .count()
        };
        assert_eq!(count(1.0, 5.0 * SECTION_BEATS), 10);
        assert_eq!(count(KUWAE_BEAT + 1.0, KUWAE_BEAT + SECTION_BEATS + 1.0), 4);
        // The closing roll of an ordinary cycle, and the denser doubled pattern.
        let kakko = attacks(&events, SequenceLayer::Kakko);
        let hits = |from: f32| {
            kakko
                .iter()
                .filter(|event| (from..from + HYOSHI_BEATS).contains(&timeline.beat_at(event.t)))
                .count()
        };
        assert_eq!(hits(32.5), 30);
        assert!(hits(KUWAE_BEAT + 32.5) > 40);
    }

    #[test]
    fn winds_play_every_written_note_on_connected_breaths() {
        let (events, timeline) = synth_events();
        for layer in [SequenceLayer::Hichiriki, SequenceLayer::Ryuteki] {
            let written = wind_specs(layer);
            let part: Vec<_> = events.iter().filter(|event| event.layer == layer).collect();
            assert_eq!(part.len(), written.len() * 2);
            let mut slurs = 0;
            for (idx, (pair, spec)) in part.chunks_exact(2).zip(&written).enumerate() {
                let [attack, release] = pair else {
                    unreachable!()
                };
                // Attack and release alternate, so one breath plays one pitch.
                assert!(attack.on && !release.on, "overlapping {layer:?}");
                assert_eq!((attack.note, release.note), (spec.note, spec.note));
                assert!((timeline.beat_at(attack.t) - spec.start_beats).abs() < 0.04);
                assert!(release.t - attack.t > 0.2, "clipped {layer:?} note {idx}");
                if let Some(next) = part.get(idx * 2 + 2) {
                    let gap = next.t - release.t;
                    assert!(gap > 0.0);
                    slurs += usize::from(gap < 0.02);
                }
            }
            assert!(slurs > written.len() / 2);
        }
    }

    #[test]
    fn repeated_sections_carry_the_same_melody() {
        let melody = |section: f32| {
            let start = section * SECTION_BEATS;
            wind_specs(SequenceLayer::Ryuteki)
                .into_iter()
                .filter(|note| (start..start + SECTION_BEATS).contains(&note.start_beats))
                .map(|note| (note.note, ((note.start_beats - start) * 1_000.0).round()))
                .collect::<Vec<_>>()
        };
        // A A B B C C A A B B.
        for (first, second) in [(0, 1), (2, 3), (4, 5), (0, 6), (6, 7), (2, 8), (8, 9)] {
            assert_eq!(melody(first as f32), melody(second as f32));
        }
        assert_ne!(melody(0.0), melody(2.0));
        assert_ne!(melody(2.0), melody(4.0));
        // Both leads keep to their written measures and never overlap.
        for section in [&SECTION_A, &SECTION_B, &SECTION_C] {
            for part in [section.hichiriki, section.ryuteki] {
                assert!(part.is_sorted_by(|a, b| a.0 + a.1 <= b.0 + 0.001));
                assert!(part.iter().all(|note| note.0 + note.1 <= SECTION_BEATS));
            }
        }
    }

    #[test]
    fn hand_changes_hold_shared_pipes_and_stagger_the_rest() {
        let pipes = sho_specs();
        // Bō to ichi in the second A section: E6 closes, B4 opens, D5 sounds through.
        let change = SECTION_BEATS + 4.0;
        let sounding = |name: &str| {
            let note = note_name_to_midi(name);
            pipes
                .iter()
                .filter(|pipe| pipe.note == note)
                .find(|pipe| (pipe.start_beats..pipe.end_beats()).contains(&(change - 0.18)))
        };
        assert!(sounding("D5").unwrap().end_beats() > change + 1.0);
        let closing = sounding("E6").unwrap().end_beats();
        let opening = sounding("B4").unwrap().start_beats;
        assert!(opening < closing && closing < change);
        for (idx, pipe) in pipes.iter().enumerate() {
            assert!(pipe.duration_beats > 1.0);
            assert!(pipes[idx + 1..].iter().all(|other| {
                other.note != pipe.note || other.start_beats >= pipe.end_beats() - 0.001
            }));
        }
        for string in [SequenceLayer::Biwa, SequenceLayer::Koto] {
            assert!(
                (layer_intonation_cents(string, 69)
                    - layer_intonation_cents(SequenceLayer::Sho, 69))
                .abs()
                    < 0.01
            );
        }
    }

    #[test]
    fn coda_closes_with_the_winds_then_the_biwa_then_the_koto() {
        let (events, _) = synth_events();
        let last = |layer| {
            events
                .iter()
                .rfind(|event| event.layer == layer && event.on)
                .unwrap()
                .t
        };
        assert!(last(SequenceLayer::Ryuteki) < last(SequenceLayer::Taiko));
        assert!(last(SequenceLayer::Taiko) < last(SequenceLayer::Biwa));
        assert!(last(SequenceLayer::Biwa) < last(SequenceLayer::Koto));
        let resting = events
            .iter()
            .filter(|event| event.t > last(SequenceLayer::Koto) && event.on);
        assert_eq!(resting.count(), 0);
    }

    #[test]
    fn midi_file_is_written() {
        let score = write_demo_midi_file().expect("midi generation");
        let bytes = std::fs::read(score.path()).expect("read generated midi");
        assert!(bytes.starts_with(b"MThd"), "midi header must be present");
        assert_eq!(u16::from_be_bytes([bytes[8], bytes[9]]), 1);
        assert_eq!(u16::from_be_bytes([bytes[10], bytes[11]]), 7);
        assert!(
            bytes
                .windows("Hichiriki".len())
                .any(|window| window == b"Hichiriki"),
            "multitrack export should name melodic tracks"
        );
        let path = score.path().to_owned();
        drop(score);
        assert!(!path.exists(), "the file leaves with its owner");
    }

    #[test]
    fn midi_export_never_opens_an_existing_name() {
        let first = write_demo_midi_file().expect("first export");
        let second = write_demo_midi_file().expect("second export");
        assert_ne!(first.path(), second.path());
        let before = std::fs::read(first.path()).expect("read the first export");
        let refused = DemoMidiFile::create_at(first.path().to_owned(), b"replacement")
            .err()
            .expect("an existing name is refused");
        assert_eq!(refused.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(
            std::fs::read(first.path()).expect("the refusal keeps the file"),
            before
        );
    }

    #[test]
    fn breath_scalar_stays_in_range() {
        for step in 0..64 {
            let beat = step as f32 * (HYOSHI_BEATS / 64.0);
            assert!((0.45..=1.001).contains(&hyoshi_breath_scalar(beat)));
        }
    }
}
