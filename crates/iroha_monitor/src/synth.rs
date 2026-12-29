//! Live stereo rendering of the monitor's Etenraku score.
//!
//! Score scheduling, voice storage and the room delay lines are prepared before
//! the device starts. The callback only advances the ensemble's sample clock.
#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
use crate::etenraku::{
    self, OrnamentMark, Ornaments, SequenceEvent, SequenceLayer, layer_intonation_cents,
};
use maudio::{
    audio::sample_rate::SampleRate,
    context::Context,
    device::{
        Device,
        device_builder::{DeviceBuilder, DeviceBuilderOps as _},
    },
};
use std::f32::consts::{PI, TAU};

const MASTER_GAIN: f32 = 0.32;
const PAN_SHO: f32 = 0.24;
const PAN_HICHIRIKI: f32 = 0.0;
const PAN_RYUTEKI: f32 = -0.32;
const PAN_KOTO: f32 = -0.38;
const PAN_BIWA: f32 = 0.32;
const PAN_TAIKO: f32 = 0.0;
const PAN_SHOKO: f32 = -0.42;
const PAN_KAKKO: f32 = 0.38;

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
    events: Vec<TimedEvent>,
    event_idx: usize,
    channels: usize,
    current_sample: u64,
    total_samples: u64,
    voices: Ensemble,
    sample_rate: f32,
    timeline: etenraku::ScoreTimeline,
    room: Room,
}
#[derive(Clone)]
struct TimedEvent {
    sample: u64,
    beat: f32,
    event: SequenceEvent,
}
#[derive(Clone, Copy)]
struct RenderContext {
    section_index: usize,
    hyoshi_phase: f32,
    bar_phase: f32,
    dist_to_obachi: f32,
}
impl RenderContext {
    fn new(beat: f32) -> Self {
        let hyoshi = (beat / etenraku::HYOSHI_BEATS).floor();
        let section_index = hyoshi.max(0.0) as usize;
        let hyoshi_phase = hyoshi.mul_add(-etenraku::HYOSHI_BEATS, beat);
        let bar_phase = beat.rem_euclid(4.0);
        let obachi = hyoshi.mul_add(etenraku::HYOSHI_BEATS, etenraku::OBACHI_OFFSET_BEATS);
        let dist_to_obachi = beat - obachi;
        Self {
            section_index,
            hyoshi_phase,
            bar_phase,
            dist_to_obachi,
        }
    }
    fn section_index(&self) -> usize {
        self.section_index.min(2)
    }
    fn dist_to_obachi(&self) -> f32 {
        self.dist_to_obachi
    }
}
impl SynthState {
    pub fn render_chunk(&mut self, dest: &mut [f32]) {
        let channels = self.channels.max(1);
        assert!(
            dest.len().is_multiple_of(channels),
            "dest buffer must be a multiple of the channel count"
        );
        let frames = dest.len() / channels;
        for frame_idx in 0..frames {
            // Dispatch due events.
            while self.event_idx < self.events.len()
                && self.events[self.event_idx].sample <= self.current_sample
            {
                let timed = &self.events[self.event_idx];
                let event = timed.event;
                if event.on {
                    self.voices.note_on(event, timed.beat);
                } else {
                    self.voices.note_off(event);
                }
                self.event_idx += 1;
            }
            let time_seconds = self.current_sample as f32 / self.sample_rate;
            let beat = self.timeline.beat_at(time_seconds);
            let context = RenderContext::new(beat);
            let (mut left, mut right) = self.voices.next_stereo_sample(context);
            (left, right) = self.room.process(left, right);
            left = (left * MASTER_GAIN).clamp(-1.0, 1.0);
            right = (right * MASTER_GAIN).clamp(-1.0, 1.0);
            let offset = frame_idx * channels;
            match channels {
                1 => dest[offset] = f32::midpoint(left, right),
                2 => {
                    dest[offset] = left;
                    dest[offset + 1] = right;
                }
                _ => {
                    dest[offset] = left;
                    dest[offset + 1] = right;
                    let fold = f32::midpoint(left, right);
                    for ch in 2..channels {
                        dest[offset + ch] = fold;
                    }
                }
            }
            self.current_sample += 1;
            if self.current_sample == self.total_samples {
                self.current_sample = 0;
                self.event_idx = 0;
            }
        }
    }
}

/// Schedule MIDI note events once, rounding timestamps to frames at the output rate.
fn prepare(sample_rate: u32, channels: usize) -> SynthState {
    let (raw_events, timeline) = etenraku::synth_events();
    let sample_rate = sample_rate.max(1) as f32;
    let frame_at = |seconds: f32| (seconds * sample_rate).round() as u64;
    // The last frame of a pass must dispatch note-offs at the end of the score.
    let total_samples = frame_at(timeline.total_seconds()) + 1;
    let events = raw_events
        .into_iter()
        .map(|event| TimedEvent {
            sample: frame_at(event.t),
            beat: timeline.beat_at(event.t),
            event,
        })
        .collect();
    SynthState {
        events,
        event_idx: 0,
        channels: channels.max(1),
        current_sample: 0,
        total_samples,
        voices: Ensemble::new(sample_rate),
        sample_rate,
        timeline,
        room: Room::new(sample_rate),
    }
}

struct Ensemble {
    sho: ShoVoice,
    hichiriki: HichirikiVoice,
    ryuteki: RyutekiVoice,
    koto: [KotoVoice; 3],
    biwa: BiwaVoice,
    taiko: PercussionVoice,
    shoko: PercussionVoice,
    kakko: [PercussionVoice; 2],
}
impl Ensemble {
    fn new(sample_rate: f32) -> Self {
        Self {
            sho: ShoVoice::new(sample_rate),
            hichiriki: HichirikiVoice::new(sample_rate),
            ryuteki: RyutekiVoice::new(sample_rate),
            koto: std::array::from_fn(|_| KotoVoice::new(sample_rate)),
            biwa: BiwaVoice::new(sample_rate),
            taiko: PercussionVoice::new(sample_rate, PercussionInstrument::Taiko),
            shoko: PercussionVoice::new(sample_rate, PercussionInstrument::Shoko),
            kakko: std::array::from_fn(|_| {
                PercussionVoice::new(sample_rate, PercussionInstrument::Kakko)
            }),
        }
    }
    fn note_on(&mut self, event: SequenceEvent, beat: f32) {
        match event.layer {
            SequenceLayer::Sho => self.sho.note_on(event.note, event.vel, beat),
            SequenceLayer::Hichiriki => {
                self.hichiriki
                    .note_on(event.note, event.vel, event.ornaments, beat)
            }
            SequenceLayer::Ryuteki => {
                self.ryuteki
                    .note_on(event.note, event.vel, event.ornaments, beat)
            }
            SequenceLayer::Koto => {
                // Each string in the three-note rake rings independently.
                if let Some(string) = self
                    .koto
                    .iter_mut()
                    .min_by(|a, b| a.amplitude.total_cmp(&b.amplitude))
                {
                    string.note_on(event.note, event.vel, event.ornaments);
                }
            }
            SequenceLayer::Biwa => self.biwa.note_on(event.note, event.vel, event.ornaments),
            SequenceLayer::Taiko => self.taiko.note_on(event.note, event.vel),
            SequenceLayer::Shoko => self.shoko.note_on(event.note, event.vel),
            SequenceLayer::Kakko => {
                let head = usize::from(event.note == etenraku::KAKKO_HIGH_NOTE);
                self.kakko[head].note_on(event.note, event.vel);
            }
        }
    }
    fn note_off(&mut self, event: SequenceEvent) {
        match event.layer {
            SequenceLayer::Sho => self.sho.note_off(event.note),
            SequenceLayer::Hichiriki => self.hichiriki.note_off(),
            SequenceLayer::Ryuteki => self.ryuteki.note_off(),
            // Plucked strings, drum skins and the gong decay from the strike.
            SequenceLayer::Koto
            | SequenceLayer::Biwa
            | SequenceLayer::Taiko
            | SequenceLayer::Shoko
            | SequenceLayer::Kakko => {}
        }
    }
    fn next_stereo_sample(&mut self, ctx: RenderContext) -> (f32, f32) {
        let sho = self.sho.next_sample(ctx);
        let hichiriki = self.hichiriki.next_sample(ctx);
        let ryuteki = self.ryuteki.next_sample(ctx);
        let koto = self.koto.iter_mut().map(KotoVoice::next_sample).sum();
        let biwa = self.biwa.next_sample();
        let taiko = self.taiko.next_sample();
        let shoko = self.shoko.next_sample();
        let kakko = self
            .kakko
            .iter_mut()
            .map(PercussionVoice::next_sample)
            .sum();
        let (mut left, mut right) = pan_sample(sho, PAN_SHO);
        let (hl, hr) = pan_sample(hichiriki, PAN_HICHIRIKI);
        let (rl, rr) = pan_sample(ryuteki, PAN_RYUTEKI);
        let (kl, kr) = pan_sample(koto, PAN_KOTO);
        let (bl, br) = pan_sample(biwa, PAN_BIWA);
        let (tl, tr) = pan_sample(taiko, PAN_TAIKO);
        let (sl, sr) = pan_sample(shoko, PAN_SHOKO);
        let (xl, xr) = pan_sample(kakko, PAN_KAKKO);
        left += hl + rl + kl + bl + tl + sl + xl;
        right += hr + rr + kr + br + tr + sr + xr;
        (left, right)
    }
}

// Four unequal reflection paths, with a low pass in the feedback loop so
// the reed and the gong lose brightness as the room dies away.
struct Room {
    lines: [Vec<f32>; 4],
    heads: [usize; 4],
    damped: [f32; 4],
    damping: f32,
}

impl Room {
    fn new(sample_rate: f32) -> Self {
        Self {
            lines: [0.0297, 0.0371, 0.0411, 0.0533]
                .map(|delay| vec![0.0; (sample_rate * delay).round().max(1.0) as usize]),
            heads: [0; 4],
            damped: [0.0; 4],
            damping: 1.0 - (-TAU * 4_200.0 / sample_rate).exp(),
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
            line[*head] = 0.806f32.mul_add(*low - half_sum, dry);
            *low = (tap - *low).mul_add(self.damping, *low);
            *head += 1;
            if *head == line.len() {
                *head = 0;
            }
        }
        let [a, b, c, d] = self.damped;
        (0.22f32.mul_add(a + c, left), 0.22f32.mul_add(b + d, right))
    }
}
#[derive(Clone, Copy)]
enum PercussionInstrument {
    Taiko,
    Shoko,
    Kakko,
}
struct PercussionVoice {
    sample_rate: f32,
    instrument: PercussionInstrument,
    active: bool,
    phase: f32,
    overtone_phase: f32,
    resonance_phase: f32,
    base_freq: f32,
    overtone_ratio: f32,
    amplitude: f32,
    amp_decay: f32,
    pitch_env: f32,
    pitch_decay: f32,
    pitch_drop_hz: f32,
    noise_level: f32,
    noise_decay: f32,
    ring_mix: f32,
    tail_threshold: f32,
    noise: Lcg32,
}
impl PercussionVoice {
    fn new(sample_rate: f32, instrument: PercussionInstrument) -> Self {
        let seed = match instrument {
            PercussionInstrument::Taiko => 0xDA10_0001,
            PercussionInstrument::Shoko => 0x5A00_0002,
            PercussionInstrument::Kakko => 0xCACC_0003,
        };
        Self {
            sample_rate,
            instrument,
            active: false,
            phase: 0.0,
            overtone_phase: 0.0,
            resonance_phase: 0.0,
            base_freq: 110.0,
            overtone_ratio: 2.0,
            amplitude: 0.0,
            amp_decay: exp_decay(sample_rate, 0.25),
            pitch_env: 0.0,
            pitch_decay: exp_decay(sample_rate, 0.05),
            pitch_drop_hz: 0.0,
            noise_level: 0.0,
            noise_decay: exp_decay(sample_rate, 0.03),
            ring_mix: 0.2,
            tail_threshold: 1.0e-3,
            noise: Lcg32::new(seed),
        }
    }
    fn note_on(&mut self, note: u8, velocity: u8) {
        self.phase = 0.0;
        self.overtone_phase = 0.0;
        self.resonance_phase = 0.0;
        self.pitch_env = 1.0;
        self.active = true;
        let gain = velocity_to_gain(velocity);
        match self.instrument {
            PercussionInstrument::Taiko => {
                self.base_freq = self.noise.next().mul_add(6.0, 68.0);
                self.overtone_ratio = 1.56;
                self.amplitude = gain * 0.84;
                self.amp_decay = exp_decay(self.sample_rate, 0.42);
                self.pitch_decay = exp_decay(self.sample_rate, 0.09);
                self.pitch_drop_hz = 23.0;
                self.noise_level = 0.42;
                self.noise_decay = exp_decay(self.sample_rate, 0.07);
                self.ring_mix = 0.54;
                self.tail_threshold = 1.8e-3;
            }
            PercussionInstrument::Shoko => {
                self.base_freq = self.noise.next().mul_add(45.0, 930.0);
                self.overtone_ratio = 2.63;
                self.amplitude = gain * 0.31;
                self.amp_decay = exp_decay(self.sample_rate, 0.88);
                self.pitch_decay = exp_decay(self.sample_rate, 0.04);
                self.pitch_drop_hz = 18.0;
                self.noise_level = 0.12;
                self.noise_decay = exp_decay(self.sample_rate, 0.03);
                self.ring_mix = 0.62;
                self.tail_threshold = 6.0e-4;
            }
            PercussionInstrument::Kakko => {
                let is_high = note == etenraku::KAKKO_HIGH_NOTE;
                self.base_freq = if is_high { 310.0 } else { 228.0 };
                self.overtone_ratio = if is_high { 2.32 } else { 1.86 };
                self.amplitude = gain * if is_high { 0.42 } else { 0.46 };
                self.amp_decay = exp_decay(self.sample_rate, if is_high { 0.16 } else { 0.22 });
                self.pitch_decay = exp_decay(self.sample_rate, 0.035);
                self.pitch_drop_hz = if is_high { 26.0 } else { 20.0 };
                self.noise_level = if is_high { 0.22 } else { 0.28 };
                self.noise_decay = exp_decay(self.sample_rate, 0.025);
                self.ring_mix = if is_high { 0.58 } else { 0.46 };
                self.tail_threshold = 1.1e-3;
            }
        }
        self.noise
            .reseed((u32::from(note) << 9) ^ u32::from(velocity) ^ 0x51A7_0F21);
    }
    fn next_sample(&mut self) -> f32 {
        if !self.active {
            return 0.0;
        }
        let pitch_bend = self.pitch_env * self.pitch_drop_hz;
        let body_freq = self.base_freq + pitch_bend;
        let overtone_freq = body_freq * self.overtone_ratio;
        self.phase = wrap_phase(self.phase + TAU * body_freq / self.sample_rate);
        self.overtone_phase =
            wrap_phase(self.overtone_phase + TAU * overtone_freq / self.sample_rate);
        let noise = self.noise.next() * self.noise_level;
        let sample = match self.instrument {
            PercussionInstrument::Taiko => {
                let body = self.phase.sin();
                self.resonance_phase =
                    wrap_phase(self.resonance_phase + TAU * body_freq * 2.13 / self.sample_rate);
                let rim = self.resonance_phase.sin() * 0.31;
                let skin = self.overtone_phase.sin() * self.ring_mix;
                let tone = skin.mul_add(0.87, body + rim);
                soft_clip(tone.mul_add(self.amplitude, noise * 0.31))
            }
            PercussionInstrument::Shoko => {
                let body = self.phase.sin() * 0.58;
                let ring = self.overtone_phase.sin() * self.ring_mix;
                self.resonance_phase = wrap_phase(
                    self.resonance_phase + TAU * overtone_freq * 1.91 / self.sample_rate,
                );
                let sheen = self.resonance_phase.sin() * 0.24;
                soft_clip((body + ring + sheen).mul_add(self.amplitude, noise * 0.03))
            }
            PercussionInstrument::Kakko => {
                let body = self.phase.sin() * 0.72;
                let shell = (self.overtone_phase + 0.2).sin() * self.ring_mix;
                soft_clip((body + shell).mul_add(self.amplitude, noise * 0.63))
            }
        };
        self.amplitude *= self.amp_decay;
        self.pitch_env *= self.pitch_decay;
        self.noise_level *= self.noise_decay;
        if self.amplitude < self.tail_threshold && self.noise_level < self.tail_threshold {
            self.active = false;
            return 0.0;
        }
        sample
    }
    #[cfg(test)]
    fn is_idle(&self) -> bool {
        !self.active
    }
}
struct ShoVoice {
    sample_rate: f32,
    notes: Vec<ShoOsc>,
    noise: Lcg32,
}
struct ShoOsc {
    note: u8,
    oscillator: Oscillator,
    envelope: Envelope,
    base_gain: f32,
    detune_ratio: f32,
    transition_env: f32,
}
impl ShoVoice {
    fn new(sample_rate: f32) -> Self {
        Self {
            sample_rate,
            notes: Vec::with_capacity(15), // One voice per sounding pipe.
            noise: Lcg32::new(0x5A5A_1F1F),
        }
    }
    fn note_on(&mut self, note: u8, velocity: u8, beat: f32) {
        let freq = midi_note_to_freq(note, SequenceLayer::Sho);
        let gain = velocity_to_gain(velocity) * 0.73;
        let section = (beat / etenraku::HYOSHI_BEATS).floor() as usize;
        let attack = match section {
            0 => 0.65,
            1 => 0.54,
            _ => 0.44,
        };
        let release = 0.82;
        let detune_ratio = cents_to_ratio(sho_detune_cents(note));
        if let Some(existing) = self.notes.iter_mut().find(|osc| osc.note == note) {
            existing.base_gain = gain;
            existing
                .envelope
                .reset_with(self.sample_rate, attack, release);
            existing.envelope.trigger();
            existing.oscillator.set_freq(freq * existing.detune_ratio);
            existing.transition_env = 1.0;
            return;
        }
        let mut envelope = Envelope::with_times(self.sample_rate, attack, release);
        envelope.trigger();
        self.notes.push(ShoOsc {
            note,
            oscillator: Oscillator::new(freq * detune_ratio),
            envelope,
            base_gain: gain,
            detune_ratio,
            transition_env: 1.0,
        });
    }
    fn note_off(&mut self, note: u8) {
        if let Some(existing) = self.notes.iter_mut().find(|osc| osc.note == note) {
            existing.envelope.release();
        }
    }
    fn next_sample(&mut self, ctx: RenderContext) -> f32 {
        let section = ctx.section_index();
        let breath_gain = sho_breath_gain(&ctx);
        let shaped_breath = sho_breath_shape(breath_gain);
        let mut acc = 0.0;
        self.notes.retain_mut(|osc| {
            let env = osc.envelope.advance();
            if env <= f32::EPSILON && osc.envelope.is_idle() {
                return false;
            }
            let phase = osc.oscillator.advance_phase(self.sample_rate);
            let sample = sho_wave(phase, shaped_breath);
            let mut amp = osc.base_gain * env * shaped_breath;
            let bloom = (breath_gain - 1.0).max(0.0);
            amp *= bloom.mul_add(0.22, 1.0);
            let mut value = sample * amp;
            if osc.transition_env > f32::EPSILON {
                let tic = self.noise.next() * 0.006 * osc.transition_env;
                value += tic;
                osc.transition_env *= 0.88;
            }
            acc += value;
            true
        });
        let section_halo = match section {
            0 => 0.32,
            1 => 0.34,
            _ => 0.36,
        };
        acc * section_halo
    }
    #[cfg(test)]
    fn is_idle(&self) -> bool {
        self.notes.is_empty()
    }
}
// Band-limit the air at the mouthpiece. An unfiltered random sample sounds
// like a continuous hiss, especially above the ryūteki's upper register.
struct Breath {
    noise: Lcg32,
    fast: f32,
    slow: f32,
    high_cut: f32,
    low_cut: f32,
}

impl Breath {
    fn new(sample_rate: f32, seed: u32, low_hz: f32, high_hz: f32) -> Self {
        Self {
            noise: Lcg32::new(seed),
            fast: 0.0,
            slow: 0.0,
            high_cut: 1.0 - (-TAU * high_hz / sample_rate).exp(),
            low_cut: 1.0 - (-TAU * low_hz / sample_rate).exp(),
        }
    }
    fn next(&mut self) -> f32 {
        self.fast = self
            .high_cut
            .mul_add(self.noise.next() - self.fast, self.fast);
        self.slow = self.low_cut.mul_add(self.fast - self.slow, self.slow);
        self.fast - self.slow
    }
}

struct HichirikiVoice {
    sample_rate: f32,
    oscillator: Oscillator,
    envelope: Envelope,
    air: Breath,
    unison: [Oscillator; 2],
    target_hz: f32,
    bend_cents: f32,
    bend_step: f32,
    bend_position: f32,
    vibrato: Oscillator,
    swell: Oscillator,
    gain: f32,
    accent: f32,
    accent_decay: f32,
    brightness: f32,
    pressure: f32,
    edge: f32,
    response: f32,
}

impl HichirikiVoice {
    fn new(sample_rate: f32) -> Self {
        Self {
            sample_rate,
            oscillator: Oscillator::new(430.0),
            envelope: Envelope::with_times(sample_rate, 0.115, 0.26),
            air: Breath::new(sample_rate, 0x1357_2468, 950.0, 3_400.0),
            unison: [Oscillator::new(432.0), Oscillator::new(428.0)],
            target_hz: 430.0,
            bend_cents: 0.0,
            bend_step: 0.0,
            bend_position: 0.0,
            vibrato: Oscillator::new(4.6),
            swell: Oscillator::new(0.31),
            gain: 0.0,
            accent: 0.0,
            accent_decay: exp_decay(sample_rate, 0.13),
            brightness: 0.0,
            pressure: 0.0,
            edge: 0.0,
            response: 1.0 - exp_decay(sample_rate, 0.006),
        }
    }
    fn note_on(&mut self, note: u8, velocity: u8, ornaments: Ornaments, beat: f32) {
        // Enbai: pressure carries adjacent pitches into one another on
        // the same breath. A fresh entry scoops up from below the note.
        self.target_hz = midi_note_to_freq(note, SequenceLayer::Hichiriki);
        let connected = !self.envelope.is_idle();
        self.bend_cents = if connected {
            (1200.0 * (self.oscillator.freq / self.target_hz).log2()).clamp(-205.0, 205.0)
        } else {
            -85.0
        };
        let strong = ornaments.contains(OrnamentMark::Seme);
        self.bend_step = step_for(self.sample_rate, if strong { 0.36 } else { 0.22 });
        self.bend_position = 0.0;
        self.envelope.trigger();
        self.gain = velocity_to_gain(velocity) * 0.51;
        self.accent = if ornaments.contains(OrnamentMark::Tataku) {
            0.24
        } else {
            0.08
        };
        self.brightness = if ornaments.contains(OrnamentMark::Fukura) {
            0.93
        } else {
            0.75
        };
        self.vibrato.set_freq(0.35f32.mul_add(beat.sin(), 4.0));
    }
    fn note_off(&mut self) {
        self.envelope.release();
    }
    fn next_sample(&mut self, ctx: RenderContext) -> f32 {
        let env = self.envelope.advance();
        if self.envelope.is_idle() {
            return 0.0;
        }
        let swell = self.swell.advance_phase(self.sample_rate).sin();
        let vibrato = self.vibrato.advance_phase(self.sample_rate).sin();
        let position = self.bend_position;
        let slide = position * position * 2.0f32.mul_add(-position, 3.0);
        self.bend_position = (position + self.bend_step).min(1.0);
        let motion = (ctx.dist_to_obachi().abs() * 2.0).min(1.0);
        let vibrato_depth = swell.mul_add(5.0, 9.0);
        let drift = vibrato.mul_add(vibrato_depth, swell * 13.0);
        let cents = (motion * slide).mul_add(drift, self.bend_cents * (1.0 - slide));
        let air = self.air.next();
        self.oscillator
            .set_freq(self.target_hz * cents_to_ratio(30.0f32.mul_add(air, cents)));
        let phase = self.oscillator.advance_phase(self.sample_rate);
        // The other two reeds share the pitch contour, but settle into
        // the note at different rates and beat gently against the leader.
        let lag = self.bend_cents * slide * (1.0 - slide);
        let near_cents = lag.mul_add(0.48, swell.mul_add(-7.0, cents + 8.0));
        let far_cents = lag.mul_add(-0.32, vibrato.mul_add(-6.0, cents - 9.0));
        self.unison[0].set_freq(self.target_hz * cents_to_ratio(near_cents));
        self.unison[1].set_freq(self.target_hz * cents_to_ratio(far_cents));
        let near = self.unison[0].advance_phase(self.sample_rate);
        let far = self.unison[1].advance_phase(self.sample_rate);
        // Carry pressure and reed brightness smoothly across finger changes.
        let target = 0.13f32.mul_add(swell, 0.84) + self.accent;
        self.pressure = self.response.mul_add(target - self.pressure, self.pressure);
        self.edge = self
            .response
            .mul_add(self.brightness - self.edge, self.edge);
        let pressure = env * self.pressure;
        let edge = pressure * self.edge;
        let leader = reed_wave(phase, edge);
        let pair = reed_wave(near, edge * 0.80).mul_add(0.46, leader);
        let tone = reed_wave(far, edge * 0.92).mul_add(0.32, pair);
        self.accent *= self.accent_decay;
        air.mul_add(0.19, tone) * self.gain * pressure
    }
    #[cfg(test)]
    fn is_idle(&self) -> bool {
        self.envelope.is_idle()
    }
}

struct RyutekiVoice {
    sample_rate: f32,
    oscillator: Oscillator,
    envelope: Envelope,
    target_hz: f32,
    gain: f32,
    air: Breath,
    attack: f32,
    attack_decay: f32,
    vibrato: Oscillator,
    vibrato_depth: f32,
    lip: Oscillator,
}

impl RyutekiVoice {
    fn new(sample_rate: f32) -> Self {
        Self {
            sample_rate,
            oscillator: Oscillator::new(860.0),
            envelope: Envelope::with_times(sample_rate, 0.135, 0.28),
            target_hz: 860.0,
            gain: 0.0,
            air: Breath::new(sample_rate, 0x2468_ACED, 1_800.0, 5_600.0),
            attack: 0.0,
            attack_decay: exp_decay(sample_rate, 0.105),
            vibrato: Oscillator::new(4.7),
            vibrato_depth: 6.0,
            lip: Oscillator::new(0.49),
        }
    }
    fn note_on(&mut self, note: u8, velocity: u8, ornaments: Ornaments, beat: f32) {
        self.target_hz = midi_note_to_freq(note, SequenceLayer::Ryuteki);
        self.attack = if self.envelope.is_idle() { 1.0 } else { 0.32 };
        self.envelope.trigger();
        self.gain = velocity_to_gain(velocity) * if beat < 0.5 { 0.52 } else { 0.33 };
        self.vibrato_depth = if ornaments.contains(OrnamentMark::Mawashi) {
            13.0
        } else {
            7.0
        };
        self.vibrato.set_freq(0.49f32.mul_add(beat.cos(), 4.7));
    }
    fn note_off(&mut self) {
        self.envelope.release();
    }
    fn next_sample(&mut self, ctx: RenderContext) -> f32 {
        let env = self.envelope.advance();
        if self.envelope.is_idle() {
            return 0.0;
        }
        self.attack *= self.attack_decay;
        let lip = self.lip.advance_phase(self.sample_rate).sin();
        let vibrato = self.vibrato.advance_phase(self.sample_rate).sin();
        let air = self.air.next();
        let depth = self.vibrato_depth * 0.4f32.mul_add(lip, 0.6);
        let onset = lip.mul_add(11.0, -108.0 * self.attack);
        let cents = (depth * vibrato).mul_add(1.0 - self.attack, air.mul_add(34.0, onset));
        self.oscillator
            .set_freq(self.target_hz * cents_to_ratio(cents));
        let phase = self.oscillator.advance_phase(self.sample_rate);
        let tone = flute_wave(phase);
        let pressure = 0.03f32.mul_add(
            (ctx.hyoshi_phase * PI * 0.5).cos(),
            0.16f32.mul_add(lip, 0.83),
        );
        let breath = air * self.attack.mul_add(1.10, 0.38);
        tone.mul_add(pressure, breath) * self.gain * env
    }
}
struct KotoVoice {
    sample_rate: f32,
    string: Oscillator,
    overtone: Oscillator,
    amplitude: f32,
    decay: f32,
    brightness: f32,
    brightness_decay: f32,
    bend: f32,
    pick: Breath,
}
impl KotoVoice {
    fn new(sample_rate: f32) -> Self {
        Self {
            sample_rate,
            string: Oscillator::new(430.0),
            overtone: Oscillator::new(860.0),
            amplitude: 0.0,
            decay: exp_decay(sample_rate, 0.48),
            brightness: 0.0,
            brightness_decay: exp_decay(sample_rate, 0.145),
            bend: 0.0,
            pick: Breath::new(sample_rate, 0xBEEF_CAFE, 2_100.0, 6_400.0),
        }
    }
    fn note_on(&mut self, note: u8, velocity: u8, ornaments: Ornaments) {
        let freq = midi_note_to_freq(note, SequenceLayer::Koto);
        self.string = Oscillator::new(freq);
        self.overtone = Oscillator::new(freq * 2.004);
        self.amplitude = velocity_to_gain(velocity) * 0.54;
        self.brightness = 1.0;
        self.bend = if ornaments.contains(OrnamentMark::Suriage) {
            -0.024
        } else {
            0.0
        };
    }
    fn next_sample(&mut self) -> f32 {
        if self.amplitude < 0.003 {
            self.amplitude = 0.0;
            return 0.0;
        }
        let rate = self.sample_rate / self.brightness.mul_add(self.bend, 1.0);
        let phase = self.string.advance_phase(rate);
        let overtone = self.overtone.advance_phase(rate);
        let sustain = 0.31f32.mul_add(overtone.sin(), phase.sin());
        let third = 0.76 * (phase * 3.0).sin();
        let fifth = (phase * 5.0).sin().mul_add(0.44, third);
        let seventh = (phase * 7.0).sin().mul_add(0.29, fifth);
        let attack = (2.1 * self.brightness.powi(8)).mul_add(self.pick.next(), seventh);
        self.amplitude *= self.decay;
        self.brightness *= self.brightness_decay;
        self.amplitude * self.brightness.mul_add(attack, sustain)
    }
    #[cfg(test)]
    fn is_idle(&self) -> bool {
        self.amplitude == 0.0
    }
}
struct BiwaVoice {
    sample_rate: f32,
    active: bool,
    phase: f32,
    overtone_phase: f32,
    freq: f32,
    overtone_freq: f32,
    amplitude: f32,
    amp_decay: f32,
    attack_noise: f32,
    attack_decay: f32,
    tail_threshold: f32,
    noise: Lcg32,
}
impl BiwaVoice {
    fn new(sample_rate: f32) -> Self {
        Self {
            sample_rate,
            active: false,
            phase: 0.0,
            overtone_phase: 0.0,
            freq: 220.0,
            overtone_freq: 330.0,
            amplitude: 0.0,
            amp_decay: exp_decay(sample_rate, 0.62),
            attack_noise: 0.0,
            attack_decay: exp_decay(sample_rate, 0.07),
            tail_threshold: 1.0e-3,
            noise: Lcg32::new(0x0B1A_0B1A),
        }
    }
    fn note_on(&mut self, note: u8, velocity: u8, ornaments: Ornaments) {
        self.freq = midi_note_to_freq(note, SequenceLayer::Biwa);
        self.overtone_freq = self.freq * 2.005;
        self.phase = 0.0;
        self.overtone_phase = 0.0;
        self.amplitude = velocity_to_gain(velocity) * 0.62;
        self.amp_decay = exp_decay(
            self.sample_rate,
            if ornaments.contains(OrnamentMark::Oshi) {
                0.52
            } else {
                0.68
            },
        );
        self.attack_noise = if ornaments.contains(OrnamentMark::Ate) {
            1.0
        } else {
            0.7
        };
        self.attack_decay = exp_decay(self.sample_rate, 0.06);
        self.tail_threshold = 4.0e-3;
        self.active = true;
    }
    fn next_sample(&mut self) -> f32 {
        if !self.active {
            return 0.0;
        }
        self.phase = wrap_phase(self.phase + TAU * self.freq / self.sample_rate);
        self.overtone_phase =
            wrap_phase(self.overtone_phase + TAU * self.overtone_freq / self.sample_rate);
        let body = self.phase.sin();
        let overtone = self.overtone_phase.sin() * 0.28;
        let edge = (8.0 * self.phase)
            .sin()
            .mul_add(0.32, (5.0 * self.phase).sin() * 0.55);
        let twang = self
            .attack_noise
            .mul_add(edge, (3.0 * self.phase).sin() * 0.26);
        let attack = self.noise.next() * 0.20 * self.attack_noise;
        self.amplitude *= self.amp_decay;
        self.attack_noise *= self.attack_decay;
        if self.amplitude < self.tail_threshold {
            self.active = false;
            return 0.0;
        }
        soft_clip((body + overtone + twang).mul_add(self.amplitude, attack))
    }
    #[cfg(test)]
    fn is_idle(&self) -> bool {
        !self.active
    }
}
struct Oscillator {
    phase: f32,
    freq: f32,
}
impl Oscillator {
    fn new(freq: f32) -> Self {
        Self {
            phase: 0.0,
            freq: freq.max(1.0),
        }
    }
    fn set_freq(&mut self, freq: f32) {
        self.freq = freq.max(1.0);
    }
    fn advance_phase(&mut self, sample_rate: f32) -> f32 {
        self.phase = wrap_phase(self.phase + TAU * self.freq / sample_rate);
        self.phase
    }
}
struct Envelope {
    level: f32,
    attack_step: f32,
    release_step: f32,
    state: EnvelopeState,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum EnvelopeState {
    Idle,
    Attack,
    Sustain,
    Release,
}
impl Envelope {
    fn with_times(sample_rate: f32, attack_seconds: f32, release_seconds: f32) -> Self {
        let mut env = Self {
            level: 0.0,
            attack_step: step_for(sample_rate, attack_seconds),
            release_step: step_for(sample_rate, release_seconds),
            state: EnvelopeState::Idle,
        };
        if env.attack_step >= 1.0 {
            env.attack_step = 1.0;
        }
        env
    }
    fn reset_with(&mut self, sample_rate: f32, attack_seconds: f32, release_seconds: f32) {
        self.level = 0.0;
        self.attack_step = step_for(sample_rate, attack_seconds).min(1.0);
        self.release_step = step_for(sample_rate, release_seconds).min(1.0);
        self.state = EnvelopeState::Idle;
    }
    fn trigger(&mut self) {
        self.state = EnvelopeState::Attack;
    }
    fn release(&mut self) {
        if self.state != EnvelopeState::Idle {
            self.state = EnvelopeState::Release;
        }
    }
    fn advance(&mut self) -> f32 {
        match self.state {
            EnvelopeState::Idle => {
                self.level = 0.0;
            }
            EnvelopeState::Attack => {
                self.level = (self.level + self.attack_step).min(1.0);
                if self.level >= 0.999 {
                    self.level = 1.0;
                    self.state = EnvelopeState::Sustain;
                }
            }
            EnvelopeState::Sustain => {}
            EnvelopeState::Release => {
                self.level = (self.level - self.release_step).max(0.0);
                if self.level <= 1.0e-4 {
                    self.level = 0.0;
                    self.state = EnvelopeState::Idle;
                }
            }
        }
        self.level
    }
    fn is_idle(&self) -> bool {
        matches!(self.state, EnvelopeState::Idle)
    }
}
#[derive(Clone)]
struct Lcg32(u32);
impl Lcg32 {
    fn new(seed: u32) -> Self {
        let seed = if seed == 0 { 1 } else { seed };
        Self(seed)
    }
    fn reseed(&mut self, seed: u32) {
        self.0 = if seed == 0 { 1 } else { seed };
    }
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let bits = (self.0 >> 9) | 0x3F80_0000;
        f32::from_bits(bits) - 1.5
    }
}
fn midi_note_to_freq(note: u8, layer: SequenceLayer) -> f32 {
    let base = 440.0 * ((f32::from(note) - 69.0) / 12.0).exp2();
    let cents = layer_intonation_cents(layer, note);
    base * cents_to_ratio(cents)
}
fn cents_to_ratio(cents: f32) -> f32 {
    (cents / 1200.0).exp2()
}
fn velocity_to_gain(vel: u8) -> f32 {
    let norm = f32::from(vel).clamp(0.0, 127.0) / 127.0;
    norm.powf(1.35)
}
fn pan_sample(sample: f32, pan: f32) -> (f32, f32) {
    let pan = pan.clamp(-1.0, 1.0);
    let left = sample * (0.5 * (1.0 - pan));
    let right = sample * f32::midpoint(1.0, pan);
    (left, right)
}
fn step_for(sample_rate: f32, seconds: f32) -> f32 {
    if seconds <= 0.0 {
        1.0
    } else {
        1.0 / (sample_rate * seconds)
    }
}
fn exp_decay(sample_rate: f32, seconds: f32) -> f32 {
    if seconds <= 0.0 {
        0.0
    } else {
        (-1.0 / (sample_rate * seconds)).exp()
    }
}
fn wrap_phase(phase: f32) -> f32 {
    let wrapped = phase % TAU;
    if wrapped < 0.0 {
        wrapped + TAU
    } else {
        wrapped
    }
}
fn soft_clip(sample: f32) -> f32 {
    (sample * 1.2).tanh() * 0.9
}
fn reed_wave(phase: f32, pressure: f32) -> f32 {
    // Broad double-reed formant. Opening the reed brings out the upper
    // partials as well as raising the level.
    let (fundamental, cos) = phase.sin_cos();
    let twice_cos = 2.0 * cos;
    let second = fundamental * twice_cos;
    let body = second.mul_add(0.54, fundamental * 0.63);
    // sin((n + 1)x) = 2 cos(x) sin(nx) - sin((n - 1)x). This only
    // needs one trig evaluation per reed, including all eight partials.
    let mut previous = fundamental;
    let mut harmonic = second;
    let mut edge = 0.0;
    for weight in [0.52, 0.48, 0.36, 0.25, 0.14, 0.08] {
        (previous, harmonic) = (harmonic, twice_cos.mul_add(harmonic, -previous));
        edge = harmonic.mul_add(weight, edge);
    }
    edge.mul_add(pressure, body)
}
fn flute_wave(phase: f32) -> f32 {
    let fundamental = phase.sin();
    let second = phase.mul_add(2.0, 0.02).sin() * 0.18;
    let third = phase.mul_add(3.0, -0.04).sin() * 0.11;
    let shimmer = phase.mul_add(4.0, 0.1).sin() * 0.03;
    soft_clip(fundamental + second + third + shimmer)
}
fn sho_wave(phase: f32, breath_shape: f32) -> f32 {
    let principal = phase.sin();
    let upper = (phase * 2.0).sin() * 0.22;
    let hollow = phase.mul_add(3.0, 0.16).sin() * 0.12;
    let air = phase.mul_add(4.0, -0.08).sin() * 0.04 * breath_shape;
    soft_clip(principal + upper + hollow + air)
}
fn sho_detune_cents(note: u8) -> f32 {
    match note {
        69 => 1.2,  // A4
        71 => -0.9, // B4
        73 => 0.9,  // C#5 / Db5
        78 => -0.8, // F#5
        79 => 0.7,  // G5
        81 => -1.4, // A5
        83 => 0.6,  // B5
        85 => -0.6, // C#6
        86 => 0.4,  // D6
        88 => -0.2, // E6
        90 => 0.3,  // F#6 / G6 depending on aitake
        _ => 0.0,
    }
}
fn sho_breath_gain(ctx: &RenderContext) -> f32 {
    // Inhalation and exhalation both sound. Leave a smooth dip at the change.
    let swell = (ctx.bar_phase * (PI / 4.0)).sin().powi(2);
    0.48f32.mul_add(swell, 0.60)
}
fn sho_breath_shape(raw: f32) -> f32 {
    let clamped = raw.clamp(0.6, 1.4);
    let t = ((clamped - 0.6) / 0.8).clamp(0.0, 1.0);
    let cosine = 0.5f32.mul_add(-(PI * t).cos(), 0.5);
    let exp = 1.0 - (-3.0 * t).exp();
    exp.mul_add(0.15, cosine.mul_add(0.3, clamped * 0.55))
}
#[cfg(test)]
mod tests {
    use super::*;
    fn sample_context(sample_idx: usize, sample_rate: f32) -> RenderContext {
        let time = sample_idx as f32 / sample_rate;
        // Approximate beat progression around 54 BPM for testing.
        let beat = time * (54.0 / 60.0);
        RenderContext::new(beat)
    }
    #[test]
    fn sho_voice_attack_and_release() {
        let mut sho = ShoVoice::new(48_000.0);
        sho.note_on(64, 96, 0.0);
        let mut max: f32 = 0.0;
        for idx in 0..10_000 {
            let ctx = sample_context(idx, 48_000.0);
            max = max.max(sho.next_sample(ctx).abs());
        }
        assert!(max > 0.001, "sho should emit audio after attack");
        sho.note_off(64);
        for idx in 0..40_000 {
            let ctx = sample_context(10_000 + idx, 48_000.0);
            sho.next_sample(ctx);
        }
        assert!(sho.is_idle(), "sho should release to silence");
    }
    #[test]
    fn hichiriki_noise_blend() {
        let mut voice = HichirikiVoice::new(48_000.0);
        voice.note_on(69, 112, Ornaments::default(), 0.0);
        let mut sum = 0.0;
        for idx in 0..2_000 {
            let ctx = sample_context(idx, 48_000.0);
            sum += voice.next_sample(ctx).abs();
        }
        assert!(sum > 0.01, "hichiriki should generate energy");
        voice.note_off();
        for idx in 0..20_000 {
            let ctx = sample_context(2_000 + idx, 48_000.0);
            voice.next_sample(ctx);
        }
        assert!(voice.is_idle(), "hichiriki envelope should finish");
    }
    #[test]
    fn koto_decay_stops_voice() {
        let mut voice = KotoVoice::new(48_000.0);
        voice.note_on(76, 110, Ornaments::default());
        let mut max: f32 = 0.0;
        for _ in 0..10_000 {
            max = max.max(voice.next_sample().abs());
        }
        assert!(max > 0.001, "koto should emit at start");
        for _ in 0..120_000 {
            voice.next_sample();
        }
        assert!(voice.is_idle(), "koto should decay to silence");
    }
    #[test]
    fn biwa_decay_stops_voice() {
        let mut voice = BiwaVoice::new(48_000.0);
        voice.note_on(
            57,
            100,
            Ornaments::with(&[OrnamentMark::Ate, OrnamentMark::Oshi]),
        );
        let mut max: f32 = 0.0;
        for _ in 0..10_000 {
            max = max.max(voice.next_sample().abs());
        }
        assert!(max > 0.001, "biwa should emit at start");
        for _ in 0..120_000 {
            voice.next_sample();
        }
        assert!(voice.is_idle(), "biwa should decay to silence");
    }
    #[test]
    fn percussion_voice_emits_and_decays() {
        let mut voice = PercussionVoice::new(48_000.0, PercussionInstrument::Taiko);
        voice.note_on(48, 112);
        let mut max: f32 = 0.0;
        for _ in 0..8_000 {
            max = max.max(voice.next_sample().abs());
        }
        assert!(max > 0.001, "taiko should emit at attack");
        for _ in 0..180_000 {
            voice.next_sample();
        }
        assert!(voice.is_idle(), "taiko should decay to silence");
    }
    #[test]
    fn prepare_keeps_percussion_layers() {
        let state = prepare(48_000, 2);
        assert!(
            state
                .events
                .iter()
                .any(|timed| matches!(timed.event.layer, SequenceLayer::Taiko)),
            "builtin synth should keep taiko events"
        );
        assert!(
            state
                .events
                .iter()
                .any(|timed| matches!(timed.event.layer, SequenceLayer::Shoko)),
            "builtin synth should keep shoko events"
        );
        assert!(
            state
                .events
                .iter()
                .any(|timed| matches!(timed.event.layer, SequenceLayer::Kakko)),
            "builtin synth should keep kakko events"
        );
    }
    #[test]
    fn sho_detune_table_balances() {
        // Sum detune offsets for a full aitake chord and ensure the drift is near zero.
        let chord = [69, 81, 83, 85, 86, 88];
        let sum: f32 = chord.iter().map(|&n| sho_detune_cents(n)).sum();
        assert!(sum.abs() < 0.5, "detune offsets should balance, got {sum}");
    }

    #[test]
    fn score_loops_inside_a_buffer_without_a_gap_or_cut_tail() {
        // Use a low output rate to exercise every scheduling boundary cheaply.
        let rate = 8_000;
        let mut state = prepare(rate, 2);
        let frames = usize::try_from(state.total_samples).unwrap();
        let mut rendered = vec![f32::NAN; (frames + 8_000) * 2];
        for chunk in rendered.chunks_mut(514) {
            state.render_chunk(chunk);
        }
        assert_eq!(state.current_sample, 8_000);
        assert!(state.event_idx > 0);
        assert!(rendered.iter().all(|v| v.is_finite() && v.abs() < 1.0));
        for window in rendered.chunks_exact(4_000) {
            assert!(
                window.iter().any(|v| v.abs() > 0.005),
                "silent quarter second"
            );
        }
        let seam = 2 * frames;
        assert!(
            rendered[seam..seam + 160].iter().any(|v| v.abs() > 0.005),
            "tail cut on wrap"
        );
        // The shō releases over 820 ms and re-enters after the flute pickup.
        assert!(
            state.voices.sho.notes.is_empty(),
            "all held pipes must release before the next chord"
        );
    }

    #[test]
    fn chunk_boundaries_do_not_change_stereo_mix() {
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
    fn connected_reed_bends_from_previous_pitch_on_one_breath() {
        let mut voice = HichirikiVoice::new(48_000.0);
        voice.note_on(71, 108, Ornaments::empty(), 1.0);
        for idx in 0..24_000 {
            voice.next_sample(sample_context(idx, 48_000.0));
        }
        let start = voice.oscillator.freq;
        voice.note_off();
        voice.note_on(69, 108, Ornaments::empty(), 2.0);
        voice.next_sample(sample_context(24_000, 48_000.0));
        assert!((voice.oscillator.freq - start).abs() < 6.0);
        assert!(voice.envelope.level > 0.95);
        for idx in 24_001..48_000 {
            voice.next_sample(sample_context(idx, 48_000.0));
        }
        assert!((voice.oscillator.freq - voice.target_hz).abs() < 10.0);
    }

    #[test]
    fn sustained_strings_and_two_kakko_heads_are_distinct() {
        let mut ensemble = Ensemble::new(48_000.0);
        let (events, _) = etenraku::synth_events();
        for event in events
            .into_iter()
            .filter(|ev| ev.on && matches!(ev.layer, SequenceLayer::Kakko | SequenceLayer::Koto))
        {
            ensemble.note_on(event, 0.0);
        }
        assert!(ensemble.koto.iter().all(|voice| !voice.is_idle()));
        assert!(ensemble.kakko.iter().all(|head| !head.is_idle()));
        assert!(ensemble.kakko[1].base_freq > ensemble.kakko[0].base_freq);
    }

    #[test]
    fn room_returns_a_damped_tail_in_both_channels() {
        let mut room = Room::new(48_000.0);
        room.process(1.0, 0.0);
        let mut peak = [0.0_f32; 2];
        for _ in 0..48_000 {
            let (l, r) = room.process(0.0, 0.0);
            peak[0] = peak[0].max(l.abs());
            peak[1] = peak[1].max(r.abs());
        }
        assert!(peak[0] > 0.02 && peak[1] > 0.005);
        for _ in 0..4096 {
            let (l, r) = room.process(0.0, 0.0);
            assert!(l.abs().max(r.abs()) < 0.001);
        }
    }
}
