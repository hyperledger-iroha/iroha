//! Live stereo rendering of the monitor's Etenraku score on period synthesizers.
//!
//! Each gagaku part has an early-1980s electronic counterpart. The shō is a
//! detuned pulse-wave pad that breathes through a filter, the hichiriki a
//! sliding saw lead, the ryūteki a chip square lead, the biwa and shōkō are
//! two-operator FM, the koto a filtered blip into a ping-pong echo, the kakko
//! terminal beeps and the taiko an analog drum. Score scheduling, voice storage
//! and the delay lines are prepared before the device starts. Oscillators and
//! filters advance once per frame. Pitch, breath and filter curves advance on a
//! slower control clock, which keeps unoptimized builds in real time.
#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
use crate::etenraku::{self, OrnamentMark, SequenceEvent, SequenceLayer, layer_intonation_cents};
use maudio::{
    audio::sample_rate::SampleRate,
    context::Context,
    device::{
        Device,
        device_builder::{DeviceBuilder, DeviceBuilderOps as _},
    },
};
use std::f32::consts::{PI, TAU};

const MASTER_GAIN: f32 = 0.36;
/// Frames between two updates of the control curves.
const CONTROL_FRAMES: u32 = 32;

pub fn start_output(context: Option<&Context>) -> maudio::MaResult<Device<f32>> {
    let rate = SampleRate::Sr48000;
    let mut state = prepare(rate.into(), 2);
    let mut builder = DeviceBuilder::playback().f32();
    if let Some(context) = context {
        builder.context(context);
    }
    let mut device = builder
        .playback_channels(2)
        .sample_rate(rate)
        .period_size_frames(1024)
        .with_callback(move |_, samples| state.render_chunk(samples))?;
    device.device_start()?;
    Ok(device)
}

/// Only the event cursor and beat position wrap. Releases and room sound continue.
pub struct SynthState {
    events: Vec<(u64, SequenceEvent)>,
    event_idx: usize,
    channels: usize,
    current_sample: u64,
    total_samples: u64,
    sample_rate: u32,
    timeline: etenraku::ScoreTimeline,
    voices: Ensemble,
    echo: Echo,
    room: Room,
}
impl SynthState {
    pub fn render_chunk(&mut self, dest: &mut [f32]) {
        assert!(
            dest.len().is_multiple_of(self.channels),
            "dest buffer must be a multiple of the channel count"
        );
        for frame in dest.chunks_exact_mut(self.channels) {
            while let Some(&(sample, event)) = self.events.get(self.event_idx)
                && sample <= self.current_sample
            {
                self.voices.play(event);
                self.event_idx += 1;
            }
            if self
                .current_sample
                .is_multiple_of(u64::from(CONTROL_FRAMES))
            {
                let seconds = self.current_sample as f64 / f64::from(self.sample_rate);
                self.voices.control(self.timeline.beat_at(seconds));
            }
            let mix = self.voices.next_frame();
            let echo = self.echo.process(mix.echo);
            let (left, right) = self.room.process(mix.left + echo.0, mix.right + echo.1);
            let (left, right) = (soft_limit(left), soft_limit(right));
            match frame {
                [mono] => *mono = f32::midpoint(left, right),
                [first, second, rest @ ..] => {
                    (*first, *second) = (left, right);
                    rest.fill(f32::midpoint(left, right));
                }
                [] => {}
            }
            self.current_sample += 1;
            if self.current_sample == self.total_samples {
                self.current_sample = 0;
                self.event_idx = 0;
            }
        }
    }
}

/// Schedule the note events once, rounding times to frames at the output rate.
fn prepare(sample_rate: u32, channels: usize) -> SynthState {
    let (events, timeline) = etenraku::synth_events();
    let sample_rate = sample_rate.max(1);
    let frame_at = |seconds: f64| (seconds * f64::from(sample_rate)).round() as u64;
    let rate = sample_rate as f32;
    SynthState {
        // The last frame of a pass must dispatch note-offs at the end of the score.
        total_samples: frame_at(timeline.total_seconds()) + 1,
        events: events
            .into_iter()
            .map(|event| (frame_at(event.t), event))
            .collect(),
        event_idx: 0,
        channels: channels.max(1),
        current_sample: 0,
        sample_rate,
        timeline,
        voices: Ensemble::new(rate),
        echo: Echo::new(rate),
        room: Room::new(rate),
    }
}

/// One frame of the ensemble: the panned mix and the mono feed for the echo.
#[derive(Clone, Copy, Default)]
struct Mix {
    left: f32,
    right: f32,
    echo: f32,
}
impl Mix {
    fn add(&mut self, sample: f32, pan: f32, echo: f32) {
        self.left = sample.mul_add(0.5 * (1.0 - pan), self.left);
        self.right = sample.mul_add(0.5 * (1.0 + pan), self.right);
        self.echo = sample.mul_add(echo, self.echo);
    }
}
struct Ensemble {
    sho: ShoPad,
    hichiriki: HichirikiLead,
    ryuteki: RyutekiLead,
    koto: [KotoBlip; 4],
    biwa: [FmVoice; 5],
    shoko: [FmVoice; 2],
    taiko: Taiko,
    kakko: [KakkoBeep; 2],
}
impl Ensemble {
    fn new(rate: f32) -> Self {
        Self {
            sho: ShoPad::new(rate),
            hichiriki: HichirikiLead::new(rate),
            ryuteki: RyutekiLead::new(rate),
            koto: std::array::from_fn(|_| KotoBlip::new(rate)),
            biwa: std::array::from_fn(|_| FmVoice::new(rate, &BIWA_PATCH)),
            shoko: std::array::from_fn(|_| FmVoice::new(rate, &SHOKO_PATCH)),
            taiko: Taiko::new(rate),
            kakko: [KakkoBeep::new(rate, 560.0), KakkoBeep::new(rate, 740.0)],
        }
    }
    fn play(&mut self, event: SequenceEvent) {
        let SequenceEvent {
            note, vel, layer, ..
        } = event;
        match (layer, event.on) {
            (SequenceLayer::Sho, true) => self.sho.note_on(note, vel),
            (SequenceLayer::Sho, false) => self.sho.note_off(note),
            (SequenceLayer::Hichiriki, true) => {
                self.hichiriki
                    .line
                    .note_on(layer, note, vel, event.ornament);
            }
            (SequenceLayer::Hichiriki, false) => self.hichiriki.line.note_off(),
            (SequenceLayer::Ryuteki, true) => {
                self.ryuteki.line.note_on(layer, note, vel, event.ornament);
            }
            (SequenceLayer::Ryuteki, false) => self.ryuteki.line.note_off(),
            // Every plucked string rings on its own until it is needed again.
            (SequenceLayer::Koto, true) => {
                if let Some(string) = self
                    .koto
                    .iter_mut()
                    .min_by(|a, b| a.amplitude.total_cmp(&b.amplitude))
                {
                    string.note_on(note, vel);
                }
            }
            (SequenceLayer::Biwa, true) => strike(&mut self.biwa, layer, note, vel),
            (SequenceLayer::Shoko, true) => strike(&mut self.shoko, layer, note, vel),
            (SequenceLayer::Taiko, true) => self.taiko.note_on(vel),
            (SequenceLayer::Kakko, true) => {
                self.kakko[usize::from(note == etenraku::KAKKO_HIGH_NOTE)].note_on(vel);
            }
            // Struck and plucked sounds decay by themselves.
            (
                SequenceLayer::Koto
                | SequenceLayer::Biwa
                | SequenceLayer::Taiko
                | SequenceLayer::Shoko
                | SequenceLayer::Kakko,
                false,
            ) => {}
        }
    }
    fn control(&mut self, beat: f32) {
        self.sho.control(beat);
        self.hichiriki.control();
        self.ryuteki.control();
        self.koto.iter_mut().for_each(KotoBlip::control);
    }
    fn next_frame(&mut self) -> Mix {
        let mut mix = Mix::default();
        let (left, right) = self.sho.next_frame();
        mix.left += left;
        mix.right += right;
        mix.add(self.hichiriki.next_sample(), 0.08, 0.0);
        mix.add(self.ryuteki.next_sample(), -0.34, 0.08);
        for (string, pan) in self.koto.iter_mut().zip([-0.62, -0.34, -0.5, -0.2]) {
            mix.add(string.next_sample(), pan, 0.42);
        }
        for string in &mut self.biwa {
            mix.add(string.next_sample(), 0.36, 0.06);
        }
        for gong in &mut self.shoko {
            mix.add(gong.next_sample(), -0.46, 0.3);
        }
        mix.add(self.taiko.next_sample(), 0.0, 0.0);
        for (head, pan) in self.kakko.iter_mut().zip([0.3, 0.52]) {
            mix.add(head.next_sample(), pan, 0.16);
        }
        mix
    }
}
fn strike(voices: &mut [FmVoice], layer: SequenceLayer, note: u8, vel: u8) {
    if let Some(voice) = voices
        .iter_mut()
        .min_by(|a, b| a.amplitude.total_cmp(&b.amplitude))
    {
        voice.note_on(note_frequency(layer, note), vel);
    }
}

/// Two crossed delay lines throw the blips from side to side.
struct Echo {
    lines: [Vec<f32>; 2],
    head: usize,
    damped: [f32; 2],
    damping: f32,
}
impl Echo {
    fn new(rate: f32) -> Self {
        let frames = (rate * 0.337).round().max(1.0) as usize;
        Self {
            lines: [vec![0.0; frames], vec![0.0; frames]],
            head: 0,
            damped: [0.0; 2],
            damping: one_pole(rate, 3_200.0),
        }
    }
    fn process(&mut self, input: f32) -> (f32, f32) {
        let head = self.head;
        for (damped, line) in self.damped.iter_mut().zip(&self.lines) {
            *damped = (line[head] - *damped).mul_add(self.damping, *damped);
        }
        let [left, right] = self.damped;
        self.lines[0][head] = right.mul_add(0.46, input);
        self.lines[1][head] = left * 0.62;
        self.head = (head + 1) % self.lines[0].len();
        (left, right)
    }
}

/// Four unequal reflection paths, with a low pass in the feedback loop so
/// the reed and the gong lose brightness as the room dies away.
struct Room {
    lines: [Vec<f32>; 4],
    heads: [usize; 4],
    damped: [f32; 4],
    damping: f32,
}
impl Room {
    fn new(rate: f32) -> Self {
        Self {
            lines: [0.0297, 0.0371, 0.0411, 0.0533]
                .map(|delay| vec![0.0; (rate * delay).round().max(1.0) as usize]),
            heads: [0; 4],
            damped: [0.0; 4],
            damping: one_pole(rate, 4_600.0),
        }
    }
    fn process(&mut self, left: f32, right: f32) -> (f32, f32) {
        // Householder reflection mixes the four paths without increasing energy.
        let half_sum = self.damped.iter().sum::<f32>() * 0.5;
        let input = [left, right, -right, left];
        for (idx, &dry) in input.iter().enumerate() {
            let line = &mut self.lines[idx];
            let head = &mut self.heads[idx];
            let tap = line[*head];
            let low = &mut self.damped[idx];
            line[*head] = 0.862f32.mul_add(*low - half_sum, dry);
            *low = (tap - *low).mul_add(self.damping, *low);
            *head += 1;
            if *head == line.len() {
                *head = 0;
            }
        }
        let [a, b, c, d] = self.damped;
        (0.25f32.mul_add(a + c, left), 0.25f32.mul_add(b + d, right))
    }
}

/// A phase accumulator measured in cycles, with band-limited edges.
#[derive(Clone, Copy, Default)]
struct Oscillator {
    phase: f32,
    step: f32,
}
impl Oscillator {
    fn tune(&mut self, frequency: f32, rate: f32) {
        self.step = (frequency / rate).clamp(0.0, 0.45);
    }
    fn advance(&mut self) -> f32 {
        self.phase += self.step;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }
        self.phase
    }
    fn saw(&mut self) -> f32 {
        let phase = self.advance();
        2.0f32.mul_add(phase, -1.0) - self.edge(phase)
    }
    fn pulse(&mut self, width: f32) -> f32 {
        let phase = self.advance();
        let (level, falling) = if phase < width {
            (1.0, phase - width + 1.0)
        } else {
            (-1.0, phase - width)
        };
        level + self.edge(phase) - self.edge(falling) - 2.0f32.mul_add(width, -1.0)
    }
    /// Round off a unit step within one sample of the wrap (polyBLEP).
    fn edge(&self, phase: f32) -> f32 {
        if phase < self.step {
            let t = phase / self.step - 1.0;
            -t * t
        } else if phase > 1.0 - self.step {
            let t = (phase - 1.0) / self.step + 1.0;
            t * t
        } else {
            0.0
        }
    }
}
/// State-variable filter with separate low and band outputs.
#[derive(Clone, Copy, Default)]
struct Filter {
    gain: f32,
    damping: f32,
    scale: f32,
    band: f32,
    low: f32,
}
impl Filter {
    fn tune(&mut self, cutoff: f32, resonance: f32, rate: f32) {
        self.gain = (PI * (cutoff / rate).min(0.45)).tan();
        self.damping = 1.0 / resonance;
        self.scale = 1.0 / self.gain.mul_add(self.gain + self.damping, 1.0);
    }
    fn process(&mut self, input: f32) -> (f32, f32) {
        let high = (self.gain + self.damping).mul_add(-self.band, input - self.low) * self.scale;
        let band = self.gain.mul_add(high, self.band);
        let low = self.gain.mul_add(band, self.low);
        self.band = self.gain.mul_add(high, band);
        self.low = self.gain.mul_add(band, low);
        (low, band)
    }
}

/// Seconds of a control curve per control tick.
fn control_seconds(rate: f32) -> f32 {
    CONTROL_FRAMES as f32 / rate
}
/// The breath shared by both wind leads: pitch slides, ornaments and pressure.
struct WindLine {
    tick: f32,
    character: WindCharacter,
    from_cents: f32,
    to_cents: f32,
    cents: f32,
    slide_seconds: f32,
    age: f32,
    ornament: Option<OrnamentMark>,
    fresh: bool,
    held: bool,
    gain: f32,
    pressure: f32,
    level: f32,
    level_step: f32,
    lfo: f32,
}
struct WindCharacter {
    scoop_cents: f32,
    scoop_seconds: f32,
    slur_seconds: f32,
    enbai_seconds: f32,
    release_seconds: f32,
    vibrato_hertz: f32,
}
impl WindLine {
    fn new(rate: f32, character: WindCharacter) -> Self {
        Self {
            tick: control_seconds(rate),
            character,
            from_cents: 0.0,
            to_cents: 0.0,
            cents: 0.0,
            slide_seconds: 0.0,
            age: 0.0,
            ornament: None,
            fresh: true,
            held: false,
            gain: 0.0,
            pressure: 0.0,
            level: 0.0,
            level_step: 0.0,
            lfo: 0.0,
        }
    }
    fn note_on(
        &mut self,
        layer: SequenceLayer,
        note: u8,
        velocity: u8,
        ornament: Option<OrnamentMark>,
    ) {
        self.to_cents = note_cents(layer, note);
        // A slur continues from the sounding pitch. A new breath starts below it.
        self.fresh = self.pressure < 0.12;
        self.from_cents = if self.fresh {
            self.to_cents - self.character.scoop_cents
        } else {
            self.cents
        };
        self.slide_seconds = match (ornament, self.fresh) {
            (Some(OrnamentMark::Enbai), _) => self.character.enbai_seconds,
            (_, true) => self.character.scoop_seconds,
            (_, false) => self.character.slur_seconds,
        };
        self.ornament = ornament;
        self.age = 0.0;
        self.held = true;
        self.gain = velocity_to_gain(velocity);
    }
    fn note_off(&mut self) {
        self.held = false;
    }
    fn is_idle(&self) -> bool {
        !self.held && self.pressure < 1.0e-4
    }
    /// Advance the breath and return the current pitch as a frequency.
    fn control(&mut self) -> f32 {
        self.age += self.tick;
        self.lfo = self
            .character
            .vibrato_hertz
            .mul_add(self.tick, self.lfo)
            .fract();
        let position = (self.age / self.slide_seconds.max(self.tick)).min(1.0);
        let slide = position * position * 2.0f32.mul_add(-position, 3.0);
        self.cents = (self.to_cents - self.from_cents).mul_add(slide, self.from_cents);
        let depth = match self.ornament {
            Some(OrnamentMark::Yuri) => ((self.age - 0.5) * 22.0).clamp(0.0, 30.0),
            _ => ((self.age - 0.6) * 9.0).clamp(0.0, 9.0),
        };
        let vibrato = (TAU * self.lfo).sin();
        let tap = if self.ornament == Some(OrnamentMark::Tataku) && self.age < 0.085 {
            -200.0
        } else {
            0.0
        };
        // Tones bloom slowly. Osu lets the breath sink before pressing again.
        let bloom = (self.age / 1.6).min(1.0).mul_add(0.24, 0.76);
        let sink = match self.ornament {
            Some(OrnamentMark::Osu) => 0.78 * (-self.age / 0.19).exp(),
            Some(OrnamentMark::Tataku) => 0.45 * (-self.age / 0.05).exp(),
            _ => 0.0,
        };
        let (target, seconds) = if self.held {
            (bloom * (1.0 - sink), 0.028)
        } else {
            (0.0, self.character.release_seconds)
        };
        let step = 1.0 - (-self.tick / seconds).exp();
        self.pressure = (target - self.pressure).mul_add(step, self.pressure);
        // Ramp to the new level across the next control period.
        let level = self.gain * self.pressure * depth.mul_add(0.0035 * vibrato, 1.0);
        self.level_step = (level - self.level) / CONTROL_FRAMES as f32;
        cents_to_frequency(depth.mul_add(vibrato, self.cents + tap))
    }
    fn next_level(&mut self) -> f32 {
        self.level += self.level_step;
        self.level
    }
}

/// Double-reed lead: a narrow pulse and two detuned saws through a filter
/// that opens with the breath.
struct HichirikiLead {
    rate: f32,
    line: WindLine,
    reed: Oscillator,
    unison: [Oscillator; 2],
    filter: Filter,
    drift: f32,
}
impl HichirikiLead {
    fn new(rate: f32) -> Self {
        Self {
            rate,
            line: WindLine::new(
                rate,
                WindCharacter {
                    scoop_cents: 210.0,
                    scoop_seconds: 0.24,
                    slur_seconds: 0.17,
                    enbai_seconds: 0.62,
                    release_seconds: 0.075,
                    vibrato_hertz: 4.4,
                },
            ),
            reed: Oscillator::default(),
            unison: [Oscillator::default(); 2],
            filter: Filter::default(),
            drift: 0.0,
        }
    }
    fn control(&mut self) {
        let frequency = self.line.control();
        self.drift = 0.37f32.mul_add(self.line.tick, self.drift).fract();
        let spread = 2.0f32.mul_add((TAU * self.drift).sin(), 8.0);
        self.reed.tune(frequency, self.rate);
        self.unison[0].tune(frequency * cents_to_ratio(spread), self.rate);
        self.unison[1].tune(frequency * cents_to_ratio(-spread - 2.0), self.rate);
        let pressure = self.line.pressure;
        let cutoff = (pressure * pressure).mul_add(2_900.0, 1.4f32.mul_add(frequency, 350.0));
        self.filter.tune(cutoff, 1.9, self.rate);
    }
    fn next_sample(&mut self) -> f32 {
        if self.line.is_idle() {
            return 0.0;
        }
        let pair = self.unison[0].saw() + self.unison[1].saw();
        let reed = self.reed.pulse(0.22).mul_add(0.62, pair * 0.34);
        let (low, band) = self.filter.process(reed);
        band.mul_add(0.55, low) * self.line.next_level() * 0.46
    }
}

/// Transverse-flute lead: a chip square with a triangle under it. A fresh
/// breath flips up from the lower octave behind a burst of digital noise.
struct RyutekiLead {
    rate: f32,
    line: WindLine,
    square: Oscillator,
    shadow: Oscillator,
    filter: Filter,
    noise: Lcg32,
    grain: f32,
    grain_clock: Oscillator,
    chiff: f32,
}
impl RyutekiLead {
    fn new(rate: f32) -> Self {
        Self {
            rate,
            line: WindLine::new(
                rate,
                WindCharacter {
                    scoop_cents: 60.0,
                    scoop_seconds: 0.12,
                    slur_seconds: 0.07,
                    enbai_seconds: 0.3,
                    release_seconds: 0.11,
                    vibrato_hertz: 5.1,
                },
            ),
            square: Oscillator::default(),
            shadow: Oscillator::default(),
            filter: Filter::default(),
            noise: Lcg32::new(0x2468_ACED),
            grain: 0.0,
            grain_clock: Oscillator::default(),
            chiff: 0.0,
        }
    }
    fn control(&mut self) {
        let mut frequency = self.line.control();
        if self.line.fresh && self.line.age < 0.045 {
            frequency *= 0.5;
        }
        self.square.tune(frequency, self.rate);
        self.shadow.tune(frequency * cents_to_ratio(6.0), self.rate);
        self.grain_clock.tune(frequency * 5.0, self.rate);
        self.filter.tune(
            frequency.mul_add(2.6, self.line.pressure * 1_300.0),
            0.8,
            self.rate,
        );
        let attack: f32 = if self.line.fresh { 0.5 } else { 0.16 };
        self.chiff = attack.mul_add((-self.line.age / 0.06).exp(), 0.022);
    }
    fn next_sample(&mut self) -> f32 {
        if self.line.is_idle() {
            return 0.0;
        }
        // Hold each random value for a few frames, like a shift-register chip.
        let previous = self.grain_clock.phase;
        if self.grain_clock.advance() < previous {
            self.grain = self.noise.next();
        }
        let square = self.square.pulse(0.5);
        let triangle = 4.0f32.mul_add((self.shadow.advance() - 0.5).abs(), -1.0);
        let tone = square.mul_add(0.36, triangle * 0.72);
        let (low, _) = self.filter.process(self.grain.mul_add(self.chiff, tone));
        low * self.line.next_level() * 0.45
    }
}

/// One shō pipe: two pulse oscillators, one for each side.
struct Pipe {
    note: u8,
    sides: [Oscillator; 2],
    gain: f32,
    level: f32,
    held: bool,
}
/// The pipe clusters, breathing through a pair of slowly swept filters.
struct ShoPad {
    rate: f32,
    pipes: Vec<Pipe>,
    filters: [Filter; 2],
    attack: f32,
    release: f32,
    sweep: f32,
    width: f32,
    breath: f32,
    breath_step: f32,
}
impl ShoPad {
    fn new(rate: f32) -> Self {
        Self {
            rate,
            pipes: Vec::with_capacity(17),
            filters: [Filter::default(); 2],
            attack: 1.0 / (rate * 0.46),
            release: 1.0 / (rate * 0.34),
            sweep: 0.0,
            width: 0.3,
            breath: 0.0,
            breath_step: 0.0,
        }
    }
    fn note_on(&mut self, note: u8, velocity: u8) {
        let gain = velocity_to_gain(velocity);
        if let Some(pipe) = self.pipes.iter_mut().find(|pipe| pipe.note == note) {
            (pipe.gain, pipe.held) = (gain, true);
            return;
        }
        let frequency = note_frequency(SequenceLayer::Sho, note);
        let sides = [4.5_f32, -4.5].map(|cents| {
            let mut side = Oscillator {
                // Spread the starting phases so that a cluster opens softly.
                phase: (f32::from(note) * 0.381).fract(),
                step: 0.0,
            };
            side.tune(frequency * cents_to_ratio(cents), self.rate);
            side
        });
        self.pipes.push(Pipe {
            note,
            sides,
            gain,
            level: 0.0,
            held: true,
        });
    }
    fn note_off(&mut self, note: u8) {
        if let Some(pipe) = self.pipes.iter_mut().find(|pipe| pipe.note == note) {
            pipe.held = false;
        }
    }
    fn control(&mut self, beat: f32) {
        self.sweep = 0.11f32
            .mul_add(control_seconds(self.rate), self.sweep)
            .fract();
        let sweep = (TAU * self.sweep).sin();
        self.width = 0.07f32.mul_add(sweep, 0.31);
        let breath = sho_breath(beat);
        self.breath_step = (breath - self.breath) / CONTROL_FRAMES as f32;
        for (filter, side) in self.filters.iter_mut().zip([1.0, -1.0]) {
            let cutoff = (breath * breath).mul_add(3_400.0, (side * sweep).mul_add(180.0, 950.0));
            filter.tune(cutoff, 0.95, self.rate);
        }
    }
    fn next_frame(&mut self) -> (f32, f32) {
        self.breath += self.breath_step;
        let (width, attack, release) = (self.width, self.attack, self.release);
        let (mut left, mut right) = (0.0, 0.0);
        self.pipes.retain_mut(|pipe| {
            pipe.level = if pipe.held {
                (pipe.level + attack).min(1.0)
            } else {
                pipe.level - release
            };
            if pipe.level <= 0.0 {
                return false;
            }
            let level = pipe.level * pipe.level * pipe.gain;
            left = pipe.sides[0].pulse(width).mul_add(level, left);
            right = pipe.sides[1].pulse(1.0 - width).mul_add(level, right);
            true
        });
        let gain = self.breath * 0.082;
        (
            self.filters[0].process(left).0 * gain,
            self.filters[1].process(right).0 * gain,
        )
    }
}
/// Both directions of the breath sound. The tone swells toward each hand
/// change and turns there.
fn sho_breath(beat: f32) -> f32 {
    let phase = beat.rem_euclid(4.0) / 4.0;
    let swell = if phase < 0.9 {
        phase / 0.9
    } else {
        (1.0 - phase) / 0.1
    };
    (swell * swell * 2.0f32.mul_add(-swell, 3.0)).mul_add(0.46, 0.54)
}

/// A square blip whose filter closes as the string dies away.
struct KotoBlip {
    rate: f32,
    string: Oscillator,
    overtone: Oscillator,
    amplitude: f32,
    decay: f32,
    brightness: f32,
    cut: f32,
    low: f32,
}
impl KotoBlip {
    fn new(rate: f32) -> Self {
        Self {
            rate,
            string: Oscillator::default(),
            overtone: Oscillator::default(),
            amplitude: 0.0,
            decay: exp_decay(rate, 0.62),
            brightness: 0.0,
            cut: 0.0,
            low: 0.0,
        }
    }
    fn note_on(&mut self, note: u8, velocity: u8) {
        let frequency = note_frequency(SequenceLayer::Koto, note);
        self.string.tune(frequency, self.rate);
        self.overtone.tune(frequency * 3.0, self.rate);
        self.amplitude = velocity_to_gain(velocity) * 0.42;
        self.brightness = 1.0;
    }
    fn control(&mut self) {
        self.brightness *= (-control_seconds(self.rate) / 0.11).exp();
        self.cut = one_pole(self.rate, self.brightness.mul_add(6_800.0, 1_050.0));
    }
    fn next_sample(&mut self) -> f32 {
        if self.amplitude < 5.0e-4 {
            self.amplitude = 0.0;
            return 0.0;
        }
        self.amplitude *= self.decay;
        let blip = self.overtone.pulse(0.5) * self.brightness * 0.4;
        let drive = self.string.pulse(0.38) + blip - self.low;
        self.low = drive.mul_add(self.cut, self.low);
        self.low * self.amplitude
    }
}

/// A two-operator FM sound: tone, decay and the bite at the attack.
struct FmPatch {
    ratio: f32,
    index: f32,
    index_seconds: f32,
    index_floor: f32,
    decay_seconds: f32,
    click: f32,
    sag: f32,
    gain: f32,
}
static BIWA_PATCH: FmPatch = FmPatch {
    ratio: 1.003,
    index: 0.62,
    index_seconds: 0.34,
    index_floor: 0.13,
    decay_seconds: 0.86,
    click: 0.5,
    sag: 0.018,
    gain: 0.31,
};
static SHOKO_PATCH: FmPatch = FmPatch {
    ratio: 1.732,
    index: 0.42,
    index_seconds: 0.42,
    index_floor: 0.05,
    decay_seconds: 0.92,
    click: 0.12,
    sag: 0.0,
    gain: 0.21,
};
struct FmVoice {
    rate: f32,
    patch: &'static FmPatch,
    carrier: Oscillator,
    modulator: Oscillator,
    frequency: f32,
    amplitude: f32,
    decay: f32,
    bite: f32,
    bite_decay: f32,
    noise: Lcg32,
}
impl FmVoice {
    fn new(rate: f32, patch: &'static FmPatch) -> Self {
        Self {
            rate,
            patch,
            carrier: Oscillator::default(),
            modulator: Oscillator::default(),
            frequency: 0.0,
            amplitude: 0.0,
            decay: exp_decay(rate, patch.decay_seconds),
            bite: 0.0,
            bite_decay: exp_decay(rate, patch.index_seconds),
            noise: Lcg32::new(0x0B1A_0B1A),
        }
    }
    fn note_on(&mut self, frequency: f32, velocity: u8) {
        self.frequency = frequency;
        self.carrier = Oscillator::default();
        self.modulator = Oscillator::default();
        self.amplitude = velocity_to_gain(velocity) * self.patch.gain;
        self.bite = 1.0;
    }
    fn next_sample(&mut self) -> f32 {
        if self.amplitude < 5.0e-4 {
            self.amplitude = 0.0;
            return 0.0;
        }
        let patch = self.patch;
        // The struck string starts sharp and settles.
        let frequency = self.frequency * (patch.sag * self.bite).mul_add(self.bite, 1.0);
        self.carrier.tune(frequency, self.rate);
        self.modulator.tune(frequency * patch.ratio, self.rate);
        let index = patch.index.mul_add(self.bite, patch.index_floor);
        let bend = (TAU * self.modulator.advance()).sin() * index;
        let tone = (TAU * (self.carrier.advance() + bend)).sin();
        let edge = self.bite.powi(32) * patch.click * self.noise.next();
        self.amplitude *= self.decay;
        self.bite *= self.bite_decay;
        (tone + edge) * self.amplitude
    }
}

/// Analog drum: a sine that falls onto its pitch. The strong stroke adds a
/// noise burst that a gate cuts short.
struct Taiko {
    rate: f32,
    body: Oscillator,
    pitch: f32,
    amplitude: f32,
    decay: f32,
    sweep: f32,
    sweep_decay: f32,
    gate_frames: u32,
    burst: f32,
    burst_low: f32,
    burst_cut: f32,
    noise: Lcg32,
}
impl Taiko {
    fn new(rate: f32) -> Self {
        Self {
            rate,
            body: Oscillator::default(),
            pitch: 0.0,
            amplitude: 0.0,
            decay: 0.0,
            sweep: 0.0,
            sweep_decay: exp_decay(rate, 0.032),
            gate_frames: 0,
            burst: 0.0,
            burst_low: 0.0,
            burst_cut: one_pole(rate, 1_500.0),
            noise: Lcg32::new(0xDA10_0001),
        }
    }
    fn note_on(&mut self, velocity: u8) {
        let strong = velocity > 85;
        let gain = velocity_to_gain(velocity);
        self.body.phase = 0.0;
        self.pitch = if strong { 53.0 } else { 66.0 };
        self.amplitude = gain * 1.5;
        self.decay = exp_decay(self.rate, if strong { 0.62 } else { 0.3 });
        self.sweep = 1.0;
        self.burst = if strong { gain * 0.8 } else { gain * 0.14 };
        self.gate_frames = (self.rate * 0.15) as u32;
    }
    fn next_sample(&mut self) -> f32 {
        if self.amplitude < 5.0e-4 {
            self.amplitude = 0.0;
            return 0.0;
        }
        self.body
            .tune(self.sweep.mul_add(118.0, self.pitch), self.rate);
        let tone = (TAU * self.body.advance()).sin() * self.amplitude;
        self.amplitude *= self.decay;
        self.sweep *= self.sweep_decay;
        // Closing the gate stops the burst but lets the low pass settle.
        let gate = if self.gate_frames > 0 {
            self.gate_frames -= 1;
            self.burst
        } else {
            0.0
        };
        let burst = self.noise.next().mul_add(gate, -self.burst_low);
        self.burst_low = burst.mul_add(self.burst_cut, self.burst_low);
        tone + self.burst_low
    }
}

/// Terminal beep: a square that drops onto its pitch within a few milliseconds.
struct KakkoBeep {
    rate: f32,
    beep: Oscillator,
    pitch: f32,
    amplitude: f32,
    decay: f32,
    sweep: f32,
    sweep_decay: f32,
    low: f32,
    cut: f32,
}
impl KakkoBeep {
    fn new(rate: f32, pitch: f32) -> Self {
        Self {
            rate,
            beep: Oscillator::default(),
            pitch,
            amplitude: 0.0,
            decay: exp_decay(rate, 0.042),
            sweep: 0.0,
            sweep_decay: exp_decay(rate, 0.007),
            low: 0.0,
            cut: one_pole(rate, 3_800.0),
        }
    }
    fn note_on(&mut self, velocity: u8) {
        self.beep.phase = 0.0;
        self.amplitude = velocity_to_gain(velocity) * 0.58;
        self.sweep = 1.0;
    }
    fn next_sample(&mut self) -> f32 {
        if self.amplitude < 5.0e-4 {
            self.amplitude = 0.0;
            return 0.0;
        }
        self.beep
            .tune(self.pitch * self.sweep.mul_add(1.8, 1.0), self.rate);
        self.amplitude *= self.decay;
        self.sweep *= self.sweep_decay;
        let drive = self.beep.pulse(0.5) - self.low;
        self.low = drive.mul_add(self.cut, self.low);
        self.low * self.amplitude
    }
}

struct Lcg32(u32);
impl Lcg32 {
    const fn new(seed: u32) -> Self {
        Self(seed)
    }
    /// The next value in `-1.0..1.0`.
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let bits = (self.0 >> 9) | 0x4000_0000;
        f32::from_bits(bits) - 3.0
    }
}
/// Pitch in cents above MIDI note 0, with the ensemble's tuning applied.
fn note_cents(layer: SequenceLayer, note: u8) -> f32 {
    f32::from(note).mul_add(100.0, layer_intonation_cents(layer, note))
}
fn cents_to_frequency(cents: f32) -> f32 {
    440.0 * cents_to_ratio(cents - 6_900.0)
}
fn note_frequency(layer: SequenceLayer, note: u8) -> f32 {
    cents_to_frequency(note_cents(layer, note))
}
fn cents_to_ratio(cents: f32) -> f32 {
    (cents / 1200.0).exp2()
}
fn velocity_to_gain(velocity: u8) -> f32 {
    (f32::from(velocity) / 127.0).powf(1.35)
}
/// Per-frame factor of an exponential decay with this time constant.
fn exp_decay(rate: f32, seconds: f32) -> f32 {
    (-1.0 / (rate * seconds)).exp()
}
/// Smoothing coefficient of a one-pole low pass.
fn one_pole(rate: f32, cutoff: f32) -> f32 {
    1.0 - (-TAU * cutoff / rate).exp()
}
/// Unity gain for quiet signals, bending smoothly to stay below full scale.
fn soft_limit(sample: f32) -> f32 {
    let x = (sample * MASTER_GAIN).clamp(-3.0, 3.0);
    x * x.mul_add(x, 27.0) / (9.0 * x).mul_add(x, 27.0)
}
#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    fn peak(samples: impl Iterator<Item = f32>) -> f32 {
        samples.fold(0.0, |peak, sample| peak.max(sample.abs()))
    }
    /// Run a lead for a while, updating its curves on the control clock.
    macro_rules! play {
        ($voice:expr, $seconds:expr) => {
            peak((0..(RATE * $seconds) as u32).map(|frame| {
                if frame % CONTROL_FRAMES == 0 {
                    $voice.control();
                }
                $voice.next_sample()
            }))
        };
    }

    #[test]
    fn oscillators_are_centered_and_band_limited() {
        for width in [0.22, 0.5, 0.69] {
            let mut pulse = Oscillator::default();
            pulse.tune(480.0, RATE);
            let sum: f32 = (0..48_000).map(|_| pulse.pulse(width)).sum();
            assert!((sum / RATE).abs() < 0.01, "offset at width {width}");
        }
        let mut saw = Oscillator::default();
        saw.tune(480.0, RATE);
        let mut last = saw.saw();
        let step = peak((0..4_800).map(|_| {
            let next = saw.saw();
            let step = next - last;
            last = next;
            step
        }));
        assert!(step < 1.6, "the wrap should be spread over two frames");
    }

    #[test]
    fn filter_passes_low_tones_and_removes_high_ones() {
        let response = |frequency: f32| {
            let mut filter = Filter::default();
            filter.tune(1_000.0, 0.8, RATE);
            let mut tone = Oscillator::default();
            tone.tune(frequency, RATE);
            peak(
                (0..9_600)
                    .map(|_| filter.process((TAU * tone.advance()).sin()).0)
                    .skip(4_800),
            )
        };
        assert!(response(100.0) > 0.9);
        assert!(response(10_000.0) < 0.05);
    }

    #[test]
    fn slurred_reed_slides_on_one_breath() {
        let layer = SequenceLayer::Hichiriki;
        let mut lead = HichirikiLead::new(RATE);
        lead.line.note_on(layer, 71, 106, None);
        assert!(play!(lead, 1.0) > 0.01);
        let start = lead.line.cents;
        lead.line.note_off();
        lead.line.note_on(layer, 69, 106, Some(OrnamentMark::Enbai));
        play!(lead, 0.05);
        assert!((lead.line.cents - start).abs() < 20.0);
        assert!(lead.line.pressure > 0.5);
        play!(lead, 0.25);
        assert!(lead.line.cents < start - 60.0 && lead.line.cents > start - 160.0);
        play!(lead, 0.6);
        assert!((lead.line.cents - note_cents(layer, 69)).abs() < 1.0);
        lead.line.note_off();
        play!(lead, 1.0);
        assert!(lead.line.is_idle());
        assert_eq!(play!(lead, 0.1), 0.0);
    }

    #[test]
    fn osu_lets_the_tone_sink_and_press_out_again() {
        let mut lead = HichirikiLead::new(RATE);
        lead.line.note_on(SequenceLayer::Hichiriki, 76, 106, None);
        play!(lead, 1.5);
        let held = lead.line.pressure;
        lead.line
            .note_on(SequenceLayer::Hichiriki, 76, 106, Some(OrnamentMark::Osu));
        play!(lead, 0.08);
        assert!(lead.line.pressure < held * 0.65);
        play!(lead, 1.0);
        assert!(lead.line.pressure > held * 0.85);
    }

    #[test]
    fn fresh_flute_breath_flips_up_an_octave() {
        let mut lead = RyutekiLead::new(RATE);
        lead.line.note_on(SequenceLayer::Ryuteki, 86, 100, None);
        assert!(play!(lead, 0.03) > 0.0);
        let low = lead.square.step;
        play!(lead, 0.5);
        let sounding = lead.square.step / low;
        assert!((1.95..2.15).contains(&sounding), "ratio {sounding}");
    }

    #[test]
    fn sho_pipes_swell_with_the_breath_and_release() {
        let mut sho = ShoPad::new(RATE);
        sho.note_on(76, 92);
        sho.note_on(81, 92);
        let run = |sho: &mut ShoPad, beat: f32, seconds: f32| {
            (0..(RATE * seconds) as u32).fold((0.0_f32, 0.0_f32), |peaks, frame| {
                if frame % CONTROL_FRAMES == 0 {
                    sho.control(beat);
                }
                let (left, right) = sho.next_frame();
                (peaks.0.max(left.abs()), peaks.1.max(right.abs()))
            })
        };
        run(&mut sho, 0.0, 1.0);
        let closed = run(&mut sho, 0.0, 0.5);
        run(&mut sho, 3.6, 0.2);
        let open = run(&mut sho, 3.6, 0.5);
        assert!(closed.0 > 0.005 && closed.1 > 0.005);
        assert!(open.0 > closed.0 * 1.5 && open.1 > closed.1 * 1.5);
        sho.note_off(76);
        sho.note_off(81);
        run(&mut sho, 0.0, 0.5);
        assert!(sho.pipes.is_empty(), "pipes should release to silence");
    }

    #[test]
    fn struck_and_plucked_voices_sound_and_decay() {
        let seconds = |count: f32| 0..(RATE * count) as u32;
        let mut koto = KotoBlip::new(RATE);
        koto.note_on(76, 104);
        assert!(play!(koto, 0.2) > 0.05);
        play!(koto, 6.0);
        assert_eq!(koto.amplitude, 0.0);
        for (patch, frequency) in [(&BIWA_PATCH, 82.0), (&SHOKO_PATCH, 860.0)] {
            let mut voice = FmVoice::new(RATE, patch);
            voice.note_on(frequency, 112);
            assert!(peak(seconds(0.2).map(|_| voice.next_sample())) > 0.05);
            seconds(8.0).for_each(|_| {
                voice.next_sample();
            });
            assert_eq!(voice.amplitude, 0.0);
        }
        let mut kakko = KakkoBeep::new(RATE, 740.0);
        kakko.note_on(90);
        assert!(peak(seconds(0.05).map(|_| kakko.next_sample())) > 0.05);
        seconds(1.0).for_each(|_| {
            kakko.next_sample();
        });
        assert_eq!(kakko.amplitude, 0.0);
        let strokes = [74, 122].map(|velocity| {
            let mut taiko = Taiko::new(RATE);
            taiko.note_on(velocity);
            let attack = peak(seconds(0.3).map(|_| taiko.next_sample()));
            seconds(6.0).for_each(|_| {
                taiko.next_sample();
            });
            assert_eq!(taiko.amplitude, 0.0);
            attack
        });
        assert!(strokes[1] > strokes[0] * 1.5 && strokes[0] > 0.1);
    }

    #[test]
    fn both_kakko_heads_and_every_string_ring_separately() {
        let mut ensemble = Ensemble::new(RATE);
        let (events, _) = etenraku::synth_events();
        for event in events
            .into_iter()
            .filter(|event| event.on)
            .filter(|event| matches!(event.layer, SequenceLayer::Kakko | SequenceLayer::Koto))
        {
            ensemble.play(event);
        }
        assert!(ensemble.koto.iter().all(|string| string.amplitude > 0.0));
        assert!(ensemble.kakko.iter().all(|head| head.amplitude > 0.0));
        assert!(ensemble.kakko[1].pitch > ensemble.kakko[0].pitch);
    }

    #[test]
    fn score_loops_inside_a_buffer_without_cutting_the_tail() {
        // A low rate and a late start exercise the whole boundary cheaply.
        let rate = 8_000;
        let mut state = prepare(rate, 2);
        let lead_in = u64::from(rate) * 12;
        state.current_sample = state.total_samples - lead_in;
        state.event_idx = state
            .events
            .partition_point(|&(sample, _)| sample < state.current_sample);
        let mut rendered = vec![f32::NAN; (lead_in as usize + 2 * rate as usize) * 2];
        for chunk in rendered.chunks_mut(514) {
            state.render_chunk(chunk);
        }
        assert_eq!(state.current_sample, 2 * u64::from(rate));
        assert!(state.event_idx > 0);
        assert!(rendered.iter().all(|v| v.is_finite() && v.abs() < 1.0));
        let (tail, opening) = rendered.split_at(lead_in as usize * 2);
        // The last koto tone fades before the flute starts the next pass.
        assert!(peak(tail[..16_000].iter().copied()) > 0.02);
        assert!(peak(tail[tail.len() - 1_600..].iter().copied()) < 0.01);
        assert!(peak(opening.iter().copied()) > 0.02);
        assert!(state.voices.sho.pipes.is_empty());
    }

    #[test]
    fn chunk_boundaries_do_not_change_the_stereo_mix() {
        let mut whole = prepare(48_000, 2);
        let mut split = prepare(48_000, 2);
        let mut expected = vec![0.0; 48_000];
        let mut actual = vec![0.0; expected.len()];
        whole.render_chunk(&mut expected);
        for chunk in actual.chunks_mut(318) {
            split.render_chunk(chunk);
        }
        assert!(expected == actual);
        assert!(
            actual
                .chunks_exact(2)
                .any(|pair| (pair[0] - pair[1]).abs() > 0.005)
        );
    }

    #[test]
    fn every_channel_layout_receives_the_mix() {
        let frame = |channels: usize| {
            let mut state = prepare(8_000, channels);
            let mut samples = vec![0.0; 4_000 * channels];
            state.render_chunk(&mut samples);
            samples[samples.len() - channels..].to_vec()
        };
        let stereo = frame(2);
        assert_eq!(frame(1), [f32::midpoint(stereo[0], stereo[1])]);
        let surround = frame(4);
        assert_eq!(surround[..2], stereo[..]);
        assert_eq!(surround[2], f32::midpoint(stereo[0], stereo[1]));
        assert_eq!(surround[2], surround[3]);
    }

    #[test]
    fn echo_bounces_between_the_sides_and_dies_away() {
        let mut echo = Echo::new(RATE);
        let frames = echo.lines[0].len();
        echo.process(1.0);
        // Center each window on one bounce so its tail stays inside.
        for _ in 0..frames / 2 {
            echo.process(0.0);
        }
        let mut bounce = || {
            (0..frames).fold((0.0_f32, 0.0_f32), |sides, _| {
                let (left, right) = echo.process(0.0);
                (sides.0.max(left.abs()), sides.1.max(right.abs()))
            })
        };
        let (left, right) = bounce();
        assert!(left > 0.1 && right < left * 0.1);
        let (left, right) = bounce();
        assert!(right > 0.05 && left < right);
        for _ in 0..12 {
            bounce();
        }
        let (left, right) = bounce();
        assert!(left.max(right) < 0.001);
    }

    #[test]
    fn room_returns_a_damped_tail_in_both_channels() {
        let mut room = Room::new(RATE);
        room.process(1.0, 0.0);
        let mut peaks = [0.0_f32; 2];
        for _ in 0..96_000 {
            let (left, right) = room.process(0.0, 0.0);
            peaks[0] = peaks[0].max(left.abs());
            peaks[1] = peaks[1].max(right.abs());
        }
        assert!(peaks[0] > 0.02 && peaks[1] > 0.005);
        assert!(peak((0..4_096).map(|_| room.process(0.0, 0.0).0)) < 0.001);
    }

    #[test]
    fn soft_limit_stays_below_full_scale() {
        assert!((soft_limit(0.01) / MASTER_GAIN - 0.01).abs() < 1.0e-5);
        assert!(soft_limit(1.0e3) <= 1.0 && soft_limit(-1.0e3) >= -1.0);
        assert!(soft_limit(2.0) > soft_limit(1.0));
    }
}
