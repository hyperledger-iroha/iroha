#![doc = "Deterministic audio helpers used by the Norito streaming pipeline."]
#[cfg(feature = "libopus")]
use opus_backend as opus;
use std::sync::Arc;
/// Maximum number of channels supported by the deterministic encoder/decoder.
pub const MAX_CHANNELS: u8 = 4;
/// Audio layout (mono, stereo, or first-order ambisonics).
///
/// The helper keeps channel handling generic so higher layers can map these
/// layouts to their protocol-specific enums.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "schema-structural", derive(::iroha_schema::IntoSchema))]
pub enum ChannelLayout {
    Mono,
    Stereo,
    FirstOrderAmbisonics,
}
impl ChannelLayout {
    /// Returns the number of channels associated with the layout.
    #[must_use]
    pub const fn channel_count(self) -> usize {
        match self {
            Self::Mono => 1,
            Self::Stereo => 2,
            Self::FirstOrderAmbisonics => 4,
        }
    }
}
/// Preferred backend when constructing encoders/decoders.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[cfg_attr(feature = "schema-structural", derive(::iroha_schema::IntoSchema))]
pub enum BackendPreference {
    /// Select the native Norito codec, which supports every current layout.
    #[default]
    Auto,
    /// Force the deterministic ADPCM backend regardless of libopus availability.
    Adpcm,
    /// Use the native Norito audio codec.
    Native,
    /// Require the libopus backend; construction fails if libopus is unavailable.
    Libopus,
}
/// Encoder configuration shared across the deterministic helpers.
#[derive(Clone, Copy, Debug)]
pub struct EncoderConfig {
    /// Number of samples per channel per second.
    pub sample_rate: u32,
    /// Number of samples per channel in each frame. Must be non-zero.
    pub frame_samples: u16,
    pub layout: ChannelLayout,
    /// In-band FEC aggressiveness requested by the caller (`0 = disabled`).
    pub fec_level: u8,
    /// Target bitrate in bits per second. `None` applies the backend default.
    pub target_bitrate: Option<u32>,
    /// Backend preference for this encoder/decoder.
    pub backend: BackendPreference,
}
impl Default for EncoderConfig {
    fn default() -> Self {
        Self {
            sample_rate: 48_000,
            frame_samples: 240,
            layout: ChannelLayout::Stereo,
            fec_level: 0,
            target_bitrate: None,
            backend: BackendPreference::Auto,
        }
    }
}
/// Errors emitted by the deterministic audio helpers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodecError {
    /// The PCM buffer does not contain a complete frame.
    InvalidPcmLength { expected: usize, found: usize },
    /// The packet advertises an unsupported payload version.
    UnsupportedVersion(u8),
    /// The packet is shorter than its required header or frame data.
    PacketTooShort,
    /// The packet channel count does not match the expected layout.
    InvalidChannelCount { expected: Option<u8>, found: u8 },
    /// The frame sample count is invalid for the configuration.
    InvalidSampleCount { expected: u16, found: u16 },
    /// The requested backend is unavailable for the channel layout.
    BackendUnavailable { layout: ChannelLayout },
    /// The requested backend does not support the channel layout.
    UnsupportedLayout { layout: ChannelLayout },
    /// The libopus backend reported an error.
    LibopusError { message: Arc<str> },
}

impl std::fmt::Display for CodecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidPcmLength { expected, found } => {
                write!(f, "expected {expected} PCM samples, got {found}")
            }
            Self::UnsupportedVersion(version) => {
                write!(f, "unsupported audio payload version {version}")
            }
            Self::PacketTooShort => f.write_str("audio packet too short"),
            Self::InvalidChannelCount { expected, found } => {
                write!(
                    f,
                    "invalid channel count: expected {expected:?}, found {found}"
                )
            }
            Self::InvalidSampleCount { expected, found } => {
                write!(
                    f,
                    "invalid frame sample count: expected {expected}, found {found}"
                )
            }
            Self::BackendUnavailable { layout } => {
                write!(f, "audio backend unavailable for layout {layout:?}")
            }
            Self::UnsupportedLayout { layout } => {
                write!(f, "audio backend does not support layout {layout:?}")
            }
            Self::LibopusError { message } => write!(f, "libopus backend error: {message}"),
        }
    }
}

impl std::error::Error for CodecError {}

#[cfg(test)]
mod error_tests;

enum EncoderBackend {
    Adpcm(adpcm::Encoder),
    Native(Frame),
    #[cfg(feature = "libopus")]
    Libopus(opus::Encoder),
}
enum DecoderBackend {
    Adpcm(Frame),
    Native(Frame),
    #[cfg(feature = "libopus")]
    Libopus(opus::Decoder),
}
/// Deterministic audio encoder facade.
pub struct Encoder {
    config: EncoderConfig,
    backend: EncoderBackend,
}
impl Encoder {
    /// Construct a new encoder using the preferred backend.
    pub fn new(config: EncoderConfig) -> Result<Self, CodecError> {
        let frame = Frame::new(&config)?;
        let backend = match config.backend {
            BackendPreference::Auto | BackendPreference::Native => EncoderBackend::Native(frame),
            BackendPreference::Adpcm => EncoderBackend::Adpcm(adpcm::Encoder::new(frame)),
            #[cfg(feature = "libopus")]
            BackendPreference::Libopus => EncoderBackend::Libopus(opus::Encoder::new(&config)?),
            #[cfg(not(feature = "libopus"))]
            BackendPreference::Libopus => {
                return Err(CodecError::BackendUnavailable {
                    layout: config.layout,
                });
            }
        };
        Ok(Self { config, backend })
    }
    /// Returns a reference to the configuration used by this encoder.
    #[must_use]
    pub fn config(&self) -> &EncoderConfig {
        &self.config
    }
    /// Encode raw PCM samples into the selected backend payload.
    ///
    /// The caller is responsible for attaching sequence numbers, timestamps,
    /// and higher-level metadata.
    pub fn encode(&mut self, pcm: &[i16]) -> Result<Vec<u8>, CodecError> {
        let expected = usize::from(self.config.frame_samples) * self.config.layout.channel_count();
        if pcm.len() != expected {
            return Err(CodecError::InvalidPcmLength {
                expected,
                found: pcm.len(),
            });
        }
        match &mut self.backend {
            EncoderBackend::Adpcm(inner) => Ok(inner.encode(pcm)),
            EncoderBackend::Native(frame) => Ok(native::encode(*frame, pcm)),
            #[cfg(feature = "libopus")]
            EncoderBackend::Libopus(inner) => inner.encode(pcm),
        }
    }
}
/// Deterministic audio decoder facade.
pub struct Decoder {
    backend: DecoderBackend,
}
impl Decoder {
    /// Construct a new decoder mirroring the encoder configuration.
    pub fn new(config: EncoderConfig) -> Result<Self, CodecError> {
        let frame = Frame::new(&config)?;
        let backend = match config.backend {
            BackendPreference::Auto | BackendPreference::Native => DecoderBackend::Native(frame),
            BackendPreference::Adpcm => DecoderBackend::Adpcm(frame),
            #[cfg(feature = "libopus")]
            BackendPreference::Libopus => DecoderBackend::Libopus(opus::Decoder::new(&config)?),
            #[cfg(not(feature = "libopus"))]
            BackendPreference::Libopus => {
                return Err(CodecError::BackendUnavailable {
                    layout: config.layout,
                });
            }
        };
        Ok(Self { backend })
    }
    /// Decode an encoded payload back into signed 16-bit PCM samples.
    pub fn decode(&mut self, payload: &[u8]) -> Result<Vec<i16>, CodecError> {
        match &mut self.backend {
            DecoderBackend::Adpcm(frame) => adpcm::decode(*frame, payload),
            DecoderBackend::Native(frame) => native::decode(*frame, payload),
            #[cfg(feature = "libopus")]
            DecoderBackend::Libopus(inner) => inner.decode(payload),
        }
    }
}
/// Frame dimensions shared by the two packed audio formats.
#[derive(Clone, Copy)]
struct Frame {
    samples: u16,
    channels: usize,
}

impl Frame {
    fn new(config: &EncoderConfig) -> Result<Self, CodecError> {
        if config.frame_samples == 0 {
            return Err(CodecError::InvalidSampleCount {
                expected: 1,
                found: 0,
            });
        }
        let channels = config.layout.channel_count();
        if channels > usize::from(MAX_CHANNELS) {
            return Err(CodecError::InvalidChannelCount {
                expected: Some(MAX_CHANNELS),
                found: channels as u8,
            });
        }
        Ok(Self {
            samples: config.frame_samples,
            channels,
        })
    }

    fn sample_count(self) -> usize {
        usize::from(self.samples) * self.channels
    }

    fn start_packet(self, header_len: usize, nibbles: usize) -> Vec<u8> {
        let mut payload = Vec::with_capacity(header_len + nibbles.div_ceil(2));
        payload.push(0); // format version
        payload.push(self.channels as u8);
        payload.extend_from_slice(&self.samples.to_le_bytes());
        payload
    }

    // Check the entire fixed header (including native's flags byte) before its fields.
    fn read_packet(
        self,
        payload: &[u8],
        prefix_len: usize,
        bytes_per_channel: usize,
        code_count: usize,
    ) -> Result<(&[u8], impl Iterator<Item = (usize, u8)>), CodecError> {
        let (header, body) = payload
            .split_at_checked(prefix_len)
            .ok_or(CodecError::PacketTooShort)?;
        if header[0] != 0 {
            return Err(CodecError::UnsupportedVersion(header[0]));
        }
        if usize::from(header[1]) != self.channels {
            return Err(CodecError::InvalidChannelCount {
                expected: Some(self.channels as u8),
                found: header[1],
            });
        }
        let samples = u16::from_le_bytes([header[2], header[3]]);
        if samples != self.samples {
            return Err(CodecError::InvalidSampleCount {
                expected: self.samples,
                found: samples,
            });
        }
        let (states, data) = body
            .split_at_checked(self.channels * bytes_per_channel)
            .ok_or(CodecError::PacketTooShort)?;
        // Check the full frame before allocating PCM. Ignore any trailing bytes
        // and the unused high nibble of an odd-length frame.
        let packed = data
            .get(..code_count.div_ceil(2))
            .ok_or(CodecError::PacketTooShort)?;
        let codes = packed
            .iter()
            .flat_map(|&byte| [byte & 0x0f, byte >> 4])
            .take(code_count);
        Ok((states, (0..self.channels).cycle().zip(codes)))
    }
}

// Both formats interleave channels and put the first code in the low nibble.
fn pack_samples<S>(
    payload: &mut Vec<u8>,
    pcm: &[i16],
    states: &mut [S],
    encode: impl Fn(i16, &mut S) -> u8,
) {
    let mut codes = (0..states.len())
        .cycle()
        .zip(pcm)
        .map(|(channel, &sample)| encode(sample, &mut states[channel]));
    while let Some(low) = codes.next() {
        payload.push(low | (codes.next().unwrap_or(0) << 4));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sine_pcm(frame_samples: usize, channels: usize) -> Vec<i16> {
        let mut pcm = Vec::with_capacity(channels * frame_samples);
        for i in 0..frame_samples {
            let angle = (i as f32) * std::f32::consts::PI * 2.0 / 32.0;
            let sample = (angle.sin() * 12_000.0) as i16;
            for ch in 0..channels {
                if ch % 2 == 0 {
                    pcm.push(sample);
                } else {
                    pcm.push(sample.wrapping_neg());
                }
            }
        }
        pcm
    }
    #[test]
    fn auto_matches_native_for_every_layout() {
        for layout in [
            ChannelLayout::Mono,
            ChannelLayout::Stereo,
            ChannelLayout::FirstOrderAmbisonics,
        ] {
            let auto = EncoderConfig {
                layout,
                frame_samples: 6,
                ..EncoderConfig::default()
            };
            let native = EncoderConfig {
                backend: BackendPreference::Native,
                ..auto
            };
            let pcm = sine_pcm(usize::from(auto.frame_samples), layout.channel_count());
            let mut encoder = Encoder::new(auto).unwrap();
            assert_eq!(encoder.config().backend, BackendPreference::Auto);
            let packet = encoder.encode(&pcm).unwrap();
            assert_eq!(packet, Encoder::new(native).unwrap().encode(&pcm).unwrap());
            assert_eq!(
                Decoder::new(auto).unwrap().decode(&packet).unwrap(),
                Decoder::new(native).unwrap().decode(&packet).unwrap()
            );
        }
    }
    #[test]
    fn packed_mono_frames_use_low_nibble_first_and_ignore_padding() {
        for (backend, input, packet, output) in [
            (
                BackendPreference::Adpcm,
                &[1, -1, 3][..],
                &[0, 1, 3, 0, 0, 0, 0, 0x91, 0x02][..],
                &[1, 0, 3][..],
            ),
            (
                BackendPreference::Native,
                &[100, 101, 99, 102][..],
                &[0, 1, 4, 0, 0, 100, 0, 1, 0, 0xe1, 0x03][..],
                &[100, 101, 99, 102][..],
            ),
        ] {
            let config = EncoderConfig {
                backend,
                layout: ChannelLayout::Mono,
                frame_samples: input.len() as u16,
                ..EncoderConfig::default()
            };
            let mut encoder = Encoder::new(config).unwrap();
            assert_eq!(encoder.encode(input).unwrap(), packet);
            let mut padded = packet.to_vec();
            *padded.last_mut().unwrap() |= 0xf0;
            padded.push(0xff);
            assert_eq!(
                Decoder::new(config).unwrap().decode(&padded).unwrap(),
                output
            );
        }
    }

    #[test]
    fn packed_frames_reject_truncation_and_report_header_errors_in_order() {
        for (backend, prefix_len) in [
            (BackendPreference::Native, 5),
            (BackendPreference::Adpcm, 4),
        ] {
            let config = EncoderConfig {
                backend,
                frame_samples: 3,
                layout: ChannelLayout::FirstOrderAmbisonics,
                ..EncoderConfig::default()
            };
            let mut encoder = Encoder::new(config).unwrap();
            let mut decoder = Decoder::new(config).unwrap();
            let packet = encoder
                .encode(&[100, -200, 0, 300, 101, -199, 5, 299, 98, -202, 4, 310])
                .unwrap();
            for end in 0..packet.len() {
                assert_eq!(
                    decoder.decode(&packet[..end]),
                    Err(CodecError::PacketTooShort)
                );
            }
            let mut header = vec![9; prefix_len];
            assert_eq!(
                decoder.decode(&header[..prefix_len - 1]),
                Err(CodecError::PacketTooShort)
            );
            assert_eq!(
                decoder.decode(&header),
                Err(CodecError::UnsupportedVersion(9))
            );
            header[0] = 0;
            assert_eq!(
                decoder.decode(&header),
                Err(CodecError::InvalidChannelCount {
                    expected: Some(4),
                    found: 9,
                })
            );
            header[1] = 4;
            assert_eq!(
                decoder.decode(&header),
                Err(CodecError::InvalidSampleCount {
                    expected: 3,
                    found: 0x0909,
                })
            );
            assert_eq!(
                decoder.decode(&packet).unwrap(),
                Decoder::new(config).unwrap().decode(&packet).unwrap()
            );
        }
    }

    #[test]
    fn adpcm_packet_carries_the_encoders_previous_state() {
        let config = EncoderConfig {
            layout: ChannelLayout::Mono,
            frame_samples: 3,
            backend: BackendPreference::Adpcm,
            ..EncoderConfig::default()
        };
        let mut encoder = Encoder::new(config).unwrap();
        let pcm = [500, 900, 1500];
        let first = encoder.encode(&pcm).unwrap();
        let second = encoder.encode(&pcm).unwrap();
        assert_eq!(first, Encoder::new(config).unwrap().encode(&pcm).unwrap());
        let mut decoder = Decoder::new(config).unwrap();
        let previous = decoder.decode(&first).unwrap();
        assert_eq!(&second[4..6], &previous[2].to_le_bytes());
        assert_ne!(first, second);
        assert_eq!(
            decoder.decode(&second).unwrap(),
            Decoder::new(config).unwrap().decode(&second).unwrap()
        );
    }
    #[test]
    fn adpcm_roundtrip_stereo() {
        let config = EncoderConfig {
            frame_samples: 64,
            layout: ChannelLayout::Stereo,
            backend: BackendPreference::Adpcm,
            ..EncoderConfig::default()
        };
        let mut encoder = Encoder::new(config).expect("encoder");
        let mut decoder = Decoder::new(config).expect("decoder");
        let pcm = sine_pcm(64, 2);
        let encoded = encoder.encode(&pcm).expect("encode");
        let decoded = decoder.decode(&encoded).expect("decode");
        assert_eq!(decoded.len(), pcm.len());
        let max_err = decoded
            .iter()
            .zip(pcm.iter())
            .map(|(a, b)| (i32::from(*a) - i32::from(*b)).abs())
            .max()
            .unwrap();
        assert!(max_err <= 11_000);
    }
    #[test]
    fn adpcm_encoder_rejects_invalid_length() {
        let config = EncoderConfig {
            frame_samples: 32,
            layout: ChannelLayout::Stereo,
            backend: BackendPreference::Adpcm,
            ..EncoderConfig::default()
        };
        let mut encoder = Encoder::new(config).expect("encoder");
        let err = encoder.encode(&[0i16; 10]).expect_err("length mismatch");
        assert!(matches!(err, CodecError::InvalidPcmLength { .. }));
    }
    #[test]
    fn encoder_and_decoder_reject_zero_length_frames_for_every_backend() {
        for backend in [
            BackendPreference::Auto,
            BackendPreference::Adpcm,
            BackendPreference::Native,
            BackendPreference::Libopus,
        ] {
            let config = EncoderConfig {
                frame_samples: 0,
                backend,
                ..EncoderConfig::default()
            };
            let encoder_err = match Encoder::new(config) {
                Ok(_) => panic!("{backend:?} encoder accepted a zero-length frame"),
                Err(err) => err,
            };
            let decoder_err = match Decoder::new(config) {
                Ok(_) => panic!("{backend:?} decoder accepted a zero-length frame"),
                Err(err) => err,
            };
            assert!(matches!(
                encoder_err,
                CodecError::InvalidSampleCount {
                    expected: 1,
                    found: 0
                }
            ));
            assert!(matches!(
                decoder_err,
                CodecError::InvalidSampleCount {
                    expected: 1,
                    found: 0
                }
            ));
        }
    }
    #[test]
    fn adpcm_decoder_rejects_bad_header() {
        let config = EncoderConfig {
            backend: BackendPreference::Adpcm,
            ..EncoderConfig::default()
        };
        let mut decoder = Decoder::new(config).expect("decoder");
        let err = decoder.decode(&[1, 0, 0, 0]).expect_err("version mismatch");
        assert!(matches!(err, CodecError::UnsupportedVersion(1)));
    }
    #[test]
    fn adpcm_golden_payload_is_stable() {
        let config = EncoderConfig {
            frame_samples: 48,
            backend: BackendPreference::Adpcm,
            ..EncoderConfig::default()
        };
        let mut encoder = Encoder::new(config).expect("encoder");
        let pcm = sine_pcm(config.frame_samples as usize, config.layout.channel_count());
        let encoded = encoder.encode(&pcm).expect("encode");
        let golden: &[u8] = &[
            0, 2, 48, 0, 0, 0, 0, 0, 0, 0, 0, 247, 247, 247, 247, 247, 247, 247, 247, 247, 8, 8,
            25, 8, 42, 25, 42, 42, 42, 42, 59, 25, 42, 25, 8, 128, 162, 162, 213, 179, 196, 196,
            179, 196, 179, 179, 162, 179, 162, 145, 128, 25, 25, 59, 110, 59, 93, 59,
        ];
        assert_eq!(encoded, golden);
    }
    #[test]
    fn native_roundtrip_stereo() {
        let config = EncoderConfig {
            frame_samples: 96,
            layout: ChannelLayout::Stereo,
            backend: BackendPreference::Native,
            ..EncoderConfig::default()
        };
        let mut encoder = Encoder::new(config).expect("native encoder");
        let mut decoder = Decoder::new(config).expect("native decoder");
        let pcm = sine_pcm(96, 2);
        let encoded = encoder.encode(&pcm).expect("encode");
        assert!(!encoded.is_empty(), "native codec must produce payload");
        let decoded = decoder.decode(&encoded).expect("decode");
        assert_eq!(decoded.len(), pcm.len());
        let max_err = decoded
            .iter()
            .zip(pcm.iter())
            .map(|(a, b)| (i32::from(*a) - i32::from(*b)).abs())
            .max()
            .unwrap();
        assert!(
            max_err <= 6_000,
            "max reconstruction error too high: {max_err}"
        );
    }
    #[test]
    fn native_step_search_reduces_decoded_error_at_fixed_packet_size() {
        let config = EncoderConfig {
            frame_samples: 64,
            layout: ChannelLayout::FirstOrderAmbisonics,
            ..Default::default()
        };
        let mut pcm = Vec::new();
        for i in 0..config.frame_samples {
            let pulse = match i {
                0 => 0,
                1 => 800,
                _ => 100,
            };
            let square = if i % 2 == 0 { i16::MIN } else { i16::MAX };
            pcm.extend_from_slice(&[pulse, -pulse, square, 73]);
        }
        let mut encoder = Encoder::new(config).unwrap();
        let packet = encoder.encode(&pcm).unwrap();
        assert_eq!(packet.len(), 5 + 4 * 4 + 63 * 4 / 2);
        let (states, _) = packet[5..21].as_chunks::<4>();
        let steps: Vec<_> = states
            .iter()
            .map(|state| u16::from_le_bytes([state[2], state[3]]))
            .collect();
        assert_eq!(steps, [101, 101, 9363, 1]);

        let decoded = Decoder::new(config).unwrap().decode(&packet).unwrap();
        let mut error = [0i64; 4];
        for (i, (&sample, reconstructed)) in pcm.iter().zip(decoded).enumerate() {
            error[i % 4] += (i64::from(sample) - i64::from(reconstructed)).pow(2);
        }
        // The peak-only step of 115 reconstructs the pulse magnitudes as 805 then
        // 115, giving 5² + 62 × 15² = 13,975 squared error on each pulse channel.
        assert_eq!(error, [8711, 126, 0, 0]);
    }
    #[test]
    fn native_step_search_keeps_peak_step_for_ties_and_single_samples() {
        for samples in [&[0i16, -8][..], &[i16::MAX]] {
            let config = EncoderConfig {
                frame_samples: samples.len() as u16,
                layout: ChannelLayout::Mono,
                backend: BackendPreference::Native,
                ..Default::default()
            };
            let packet = Encoder::new(config).unwrap().encode(samples).unwrap();
            // Both steps 1 and 2 represent -8 exactly.
            let expected_step = if samples.len() == 2 { 2 } else { 1 };
            assert_eq!(u16::from_le_bytes([packet[7], packet[8]]), expected_step);
            assert_eq!(
                Decoder::new(config).unwrap().decode(&packet).unwrap(),
                samples
            );
        }
    }
    #[test]
    fn native_decoder_rejects_bad_version() {
        let config = EncoderConfig {
            backend: BackendPreference::Native,
            ..EncoderConfig::default()
        };
        let mut decoder = Decoder::new(config).expect("decoder");
        let payload = [1, 2, 0, 0, 0];
        let err = decoder.decode(&payload).expect_err("version mismatch");
        assert!(matches!(err, CodecError::UnsupportedVersion(1)));
    }
    #[test]
    fn native_golden_payload_is_stable() {
        let config = EncoderConfig {
            frame_samples: 48,
            backend: BackendPreference::Native,
            ..EncoderConfig::default()
        };
        let mut encoder = Encoder::new(config).expect("encoder");
        let pcm = sine_pcm(config.frame_samples as usize, config.layout.channel_count());
        let encoded = encoder.encode(&pcm).expect("encode");
        let golden: &[u8] = &[
            0, 2, 48, 0, 0, 0, 0, 79, 1, 0, 0, 79, 1, 151, 151, 166, 181, 181, 211, 226, 241, 31,
            46, 61, 91, 91, 106, 121, 121, 121, 121, 106, 91, 91, 61, 46, 31, 241, 226, 211, 181,
            181, 166, 151, 151, 151, 151, 166, 181, 181, 211, 226, 241, 31, 46, 61, 91, 91, 106,
            121,
        ];
        assert_eq!(encoded, golden);
    }
    #[cfg(feature = "libopus")]
    #[test]
    fn opus_roundtrip_stereo() {
        let config = EncoderConfig {
            frame_samples: 240,
            layout: ChannelLayout::Stereo,
            backend: BackendPreference::Libopus,
            ..EncoderConfig::default()
        };
        let mut encoder = Encoder::new(config).expect("libopus encoder");
        let mut decoder = Decoder::new(config).expect("libopus decoder");
        let pcm = sine_pcm(240, 2);
        assert_eq!(
            encoder.encode(&pcm[..479]),
            Err(CodecError::InvalidPcmLength {
                expected: 480,
                found: 479
            })
        );
        let encoded = encoder.encode(&pcm).expect("encode");
        assert!(
            !encoded.is_empty(),
            "encoded opus payload must not be empty"
        );
        let decoded = decoder.decode(&encoded).expect("decode");
        assert_eq!(decoded.len(), pcm.len());
    }
    #[cfg(not(feature = "libopus"))]
    #[test]
    fn libopus_preference_requires_feature() {
        let config = EncoderConfig {
            backend: BackendPreference::Libopus,
            ..EncoderConfig::default()
        };
        let expected = CodecError::BackendUnavailable {
            layout: config.layout,
        };
        assert_eq!(Encoder::new(config).err(), Some(expected.clone()));
        assert_eq!(Decoder::new(config).err(), Some(expected));
    }
    #[cfg(feature = "libopus")]
    #[test]
    fn explicit_libopus_never_falls_back_for_ambisonics() {
        let layout = ChannelLayout::FirstOrderAmbisonics;
        let config = EncoderConfig {
            layout,
            backend: BackendPreference::Libopus,
            ..EncoderConfig::default()
        };
        let expected = CodecError::UnsupportedLayout { layout };
        assert_eq!(Encoder::new(config).err(), Some(expected.clone()));
        assert_eq!(Decoder::new(config).err(), Some(expected));
    }
}
mod adpcm {
    use super::{CodecError, Frame, MAX_CHANNELS, pack_samples};
    #[derive(Clone, Copy, Debug, Default)]
    struct AdpcmState {
        predictor: i32,
        index: u8,
    }
    const STEP_TABLE: [i16; 89] = [
        7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60,
        66, 73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371,
        408, 449, 494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878,
        2066, 2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845,
        8630, 9493, 10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086,
        29794, 32767,
    ];
    const INDEX_TABLE: [i8; 16] = [-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8];
    const PREFIX_LEN: usize = 4;
    const STATE_LEN: usize = 3;

    pub(super) struct Encoder {
        frame: Frame,
        states: [AdpcmState; MAX_CHANNELS as usize],
    }

    impl Encoder {
        pub(super) fn new(frame: Frame) -> Self {
            Self {
                frame,
                states: Default::default(),
            }
        }

        pub(super) fn encode(&mut self, pcm: &[i16]) -> Vec<u8> {
            let states = &mut self.states[..self.frame.channels];
            let mut payload = self
                .frame
                .start_packet(PREFIX_LEN + STATE_LEN * states.len(), pcm.len());
            for state in states.iter() {
                payload.extend_from_slice(&(state.predictor as i16).to_le_bytes());
                payload.push(state.index);
            }
            pack_samples(&mut payload, pcm, states, encode_ima_sample);
            payload
        }
    }

    pub(super) fn decode(frame: Frame, payload: &[u8]) -> Result<Vec<i16>, CodecError> {
        let (header, codes) =
            frame.read_packet(payload, PREFIX_LEN, STATE_LEN, frame.sample_count())?;
        // The packet carries the starting predictor and index for every channel.
        let mut states = [AdpcmState::default(); MAX_CHANNELS as usize];
        let states = &mut states[..frame.channels];
        let (headers, _) = header.as_chunks::<STATE_LEN>();
        for (state, &[lo, hi, index]) in states.iter_mut().zip(headers) {
            state.predictor = i32::from(i16::from_le_bytes([lo, hi]));
            state.index = index.min((STEP_TABLE.len() - 1) as u8);
        }
        Ok(codes
            .map(|(channel, code)| decode_ima_nibble(code, &mut states[channel]))
            .collect())
    }

    fn encode_ima_sample(sample: i16, state: &mut AdpcmState) -> u8 {
        let mut step = STEP_TABLE[state.index as usize] as i32;
        let mut diff = sample as i32 - state.predictor;
        let mut nibble = 0u8;
        if diff < 0 {
            nibble |= 0x8;
            diff = -diff;
        }
        let mut delta = step >> 3;
        if diff >= step {
            nibble |= 0x4;
            diff -= step;
            delta += step;
        }
        step >>= 1;
        if diff >= step {
            nibble |= 0x2;
            diff -= step;
            delta += step;
        }
        step >>= 1;
        if diff >= step {
            nibble |= 0x1;
            delta += step;
        }
        update_state(state, nibble, delta);
        nibble
    }
    fn decode_ima_nibble(nibble: u8, state: &mut AdpcmState) -> i16 {
        let mut step = STEP_TABLE[state.index as usize] as i32;
        let mut diff = step >> 3;
        if (nibble & 0x4) != 0 {
            diff += step;
        }
        step >>= 1;
        if (nibble & 0x2) != 0 {
            diff += step;
        }
        step >>= 1;
        if (nibble & 0x1) != 0 {
            diff += step;
        }
        update_state(state, nibble, diff);
        state.predictor as i16
    }

    fn update_state(state: &mut AdpcmState, nibble: u8, delta: i32) {
        let signed = if nibble & 0x8 != 0 { -delta } else { delta };
        state.predictor =
            (state.predictor + signed).clamp(i32::from(i16::MIN), i32::from(i16::MAX));
        let index = i32::from(state.index) + i32::from(INDEX_TABLE[nibble as usize]);
        state.index = index.clamp(0, (STEP_TABLE.len() - 1) as i32) as u8;
    }
}
mod native {
    use super::{CodecError, Frame, MAX_CHANNELS, pack_samples};
    const PREFIX_LEN: usize = 5;
    const STATE_LEN: usize = 4;

    #[derive(Clone, Copy, Default)]
    struct Channel {
        previous: i32,
        step: i32,
    }

    pub(super) fn encode(frame: Frame, pcm: &[i16]) -> Vec<u8> {
        let (baselines, samples) = pcm.split_at(frame.channels);
        let mut payload =
            frame.start_packet(PREFIX_LEN + STATE_LEN * frame.channels, samples.len());
        payload.push(0); // reserved flags
        let mut states = [Channel::default(); MAX_CHANNELS as usize];
        let states = &mut states[..frame.channels];
        for (channel, &baseline) in baselines.iter().enumerate() {
            let step = select_step(pcm, channel, frame.channels);
            states[channel] = Channel {
                previous: i32::from(baseline),
                step: i32::from(step),
            };
            payload.extend_from_slice(&baseline.to_le_bytes());
            payload.extend_from_slice(&step.to_le_bytes());
        }
        pack_samples(&mut payload, samples, states, |sample, state| {
            let delta = quantize(i32::from(sample) - state.previous, state.step);
            state.previous = reconstruct(state.previous, delta, state.step);
            encode_nibble(delta)
        });
        payload
    }

    pub(super) fn decode(frame: Frame, payload: &[u8]) -> Result<Vec<i16>, CodecError> {
        let (header, codes) = frame.read_packet(
            payload,
            PREFIX_LEN,
            STATE_LEN,
            frame.sample_count() - frame.channels,
        )?;
        let mut states = [Channel::default(); MAX_CHANNELS as usize];
        let states = &mut states[..frame.channels];
        let mut pcm = Vec::with_capacity(frame.sample_count());
        let (headers, _) = header.as_chunks::<STATE_LEN>();
        for (state, &[lo, hi, step_lo, step_hi]) in states.iter_mut().zip(headers) {
            let baseline = i16::from_le_bytes([lo, hi]);
            state.previous = i32::from(baseline);
            state.step = i32::from(u16::from_le_bytes([step_lo, step_hi]).max(1));
            pcm.push(baseline);
        }
        pcm.extend(codes.map(|(channel, code)| {
            let state = &mut states[channel];
            state.previous = reconstruct(state.previous, decode_nibble(code), state.step);
            state.previous as i16
        }));
        Ok(pcm)
    }

    fn select_step(pcm: &[i16], channel: usize, channels: usize) -> u16 {
        let baseline = i32::from(pcm[channel]);
        let samples = pcm[channel..]
            .iter()
            .step_by(channels)
            .skip(1)
            .map(|&sample| i32::from(sample));
        let mut previous = baseline;
        let mut peak = 0;
        for sample in samples.clone() {
            peak = peak.max((sample - previous).abs());
            previous = sample;
        }
        let peak_step = compute_step(peak);
        if peak_step == 1 {
            return 1;
        }

        // Test the peak step first so tied scores preserve its packet. Finer grids
        // can afford brief overload in exchange for less noise in the rest of a frame.
        let mut best_step = peak_step;
        let mut best_error = u64::MAX;
        let mut last_step = 0;
        for eighths in [8, 7, 6, 4] {
            let step = ((u32::from(peak_step) * eighths + 4) / 8).max(1) as u16;
            if step == last_step {
                continue;
            }
            last_step = step;
            let mut reconstructed = baseline;
            let mut error = 0u64;
            for sample in samples.clone() {
                let delta = quantize(sample - reconstructed, i32::from(step));
                reconstructed = reconstruct(reconstructed, delta, i32::from(step));
                let residual = i64::from(sample - reconstructed);
                error += (residual * residual) as u64;
                if error >= best_error {
                    break;
                }
            }
            if error < best_error {
                best_step = step;
                best_error = error;
                if error == 0 {
                    break;
                }
            }
        }
        best_step
    }
    fn compute_step(max_abs_diff: i32) -> u16 {
        if max_abs_diff <= 7 {
            1
        } else {
            let value = ((max_abs_diff as u32 + 7) / 7).min(u16::MAX as u32);
            value as u16
        }
    }
    fn quantize(diff: i32, step: i32) -> i8 {
        if step <= 0 {
            return 0;
        }
        let half = step / 2;
        let mut q = if diff >= 0 {
            (diff + half) / step
        } else {
            (diff - half) / step
        };
        q = q.clamp(-8, 7);
        q as i8
    }
    fn reconstruct(previous: i32, delta: i8, step: i32) -> i32 {
        (previous + i32::from(delta) * step).clamp(i32::from(i16::MIN), i32::from(i16::MAX))
    }
    fn encode_nibble(value: i8) -> u8 {
        (value as u8) & 0x0F
    }
    fn decode_nibble(nibble: u8) -> i8 {
        ((nibble << 4) as i8) >> 4
    }
}
#[cfg(feature = "libopus")]
mod opus_backend {
    use super::{ChannelLayout, CodecError, EncoderConfig};
    use opus::{Application, Channels, Decoder as LibOpusDecoder, Encoder as LibOpusEncoder};
    use std::sync::Arc;
    const DEFAULT_OPUS_PACKET: usize = 1276;
    pub(crate) struct Encoder {
        inner: LibOpusEncoder,
    }
    impl Encoder {
        pub(crate) fn new(config: &EncoderConfig) -> Result<Self, CodecError> {
            let opus_channels = opus_layout(config.layout)?;
            let mut inner =
                LibOpusEncoder::new(config.sample_rate, opus_channels, Application::Audio)
                    .map_err(libopus_error)?;
            let bitrate = config
                .target_bitrate
                .unwrap_or_else(|| default_bitrate(config.layout));
            let bitrate_bits = bitrate.min(i32::MAX as u32) as i32;
            inner
                .set_bitrate(opus::Bitrate::Bits(bitrate_bits))
                .map_err(libopus_error)?;
            inner
                .set_inband_fec(config.fec_level > 0)
                .map_err(libopus_error)?;
            let packet_loss = packet_loss_from_level(config.fec_level).min(i32::MAX as u32) as i32;
            inner
                .set_packet_loss_perc(packet_loss)
                .map_err(libopus_error)?;
            inner.set_vbr(false).map_err(libopus_error)?;
            inner.set_vbr_constraint(true).map_err(libopus_error)?;
            Ok(Self { inner })
        }
        pub(crate) fn encode(&mut self, pcm: &[i16]) -> Result<Vec<u8>, CodecError> {
            let mut buffer = vec![0u8; DEFAULT_OPUS_PACKET];
            let len = self.inner.encode(pcm, &mut buffer).map_err(libopus_error)?;
            buffer.truncate(len);
            Ok(buffer)
        }
    }
    pub(crate) struct Decoder {
        inner: LibOpusDecoder,
        channels: usize,
        frame_samples: u16,
    }
    impl Decoder {
        pub(crate) fn new(config: &EncoderConfig) -> Result<Self, CodecError> {
            let opus_channels = opus_layout(config.layout)?;
            let inner =
                LibOpusDecoder::new(config.sample_rate, opus_channels).map_err(libopus_error)?;
            Ok(Self {
                inner,
                channels: config.layout.channel_count(),
                frame_samples: config.frame_samples,
            })
        }
        pub(crate) fn decode(&mut self, payload: &[u8]) -> Result<Vec<i16>, CodecError> {
            if payload.is_empty() {
                return Err(CodecError::PacketTooShort);
            }
            let mut pcm = vec![0i16; usize::from(self.frame_samples) * self.channels];
            let decoded_samples = self
                .inner
                .decode(payload, &mut pcm, false)
                .map_err(libopus_error)?;
            pcm.truncate(decoded_samples * self.channels);
            Ok(pcm)
        }
    }
    fn opus_layout(layout: ChannelLayout) -> Result<Channels, CodecError> {
        match layout {
            ChannelLayout::Mono => Ok(Channels::Mono),
            ChannelLayout::Stereo => Ok(Channels::Stereo),
            ChannelLayout::FirstOrderAmbisonics => Err(CodecError::UnsupportedLayout { layout }),
        }
    }
    fn packet_loss_from_level(level: u8) -> u32 {
        match level {
            0 => 0,
            1 => 5,
            2 => 10,
            _ => 20,
        }
    }
    fn default_bitrate(layout: ChannelLayout) -> u32 {
        match layout {
            ChannelLayout::Mono => 64_000,
            ChannelLayout::Stereo => 96_000,
            ChannelLayout::FirstOrderAmbisonics => 192_000,
        }
    }
    fn libopus_error(err: opus::Error) -> CodecError {
        CodecError::LibopusError {
            message: Arc::from(err.to_string()),
        }
    }
}
