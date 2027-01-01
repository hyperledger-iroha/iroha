//! Bounded reader for the few CMAF boxes that a Taikai presentation depends on.
//!
//! A publisher uses it to compare its declared timeline with the media. A viewer uses
//! it to name codecs, to find encoder restarts and to check that tracks stay in step.
//! It never repairs or rewrites media.

use thiserror::Error;

/// The media is not a CMAF initialization segment or fragment that Taikai can describe.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
#[error("invalid CMAF media: {0}")]
pub struct CmafError(&'static str);

type Result<T> = std::result::Result<T, CmafError>;

/// Facts of one single-track CMAF initialization segment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CmafInit {
    /// Ticks per second of the media timeline.
    pub timescale: u32,
    /// RFC 6381 codec string, when the sample entry determines one.
    pub codec: Option<String>,
    default_duration: u32,
    default_flags: u32,
}

/// Facts of one CMAF fragment, read with the initialization segment of its track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CmafFragment {
    /// Decode time of the first sample in microseconds.
    pub start_micros: u64,
    /// Duration of all samples in microseconds.
    pub duration_micros: u64,
    /// A player can start decoding at the first sample.
    pub independent: bool,
}

/// ISO/IEC 14496-12 `sample_is_non_sync_sample`.
const NON_SYNC: u32 = 0x0001_0000;

struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let (head, tail) = self
            .0
            .split_at_checked(len)
            .ok_or(CmafError("a box is shorter than its fields"))?;
        self.0 = tail;
        Ok(head)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32> {
        let mut bytes = [0; 4];
        bytes.copy_from_slice(self.take(4)?);
        Ok(u32::from_be_bytes(bytes))
    }

    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from(self.u32()?) << 32 | u64::from(self.u32()?))
    }

    /// The version and flags of a full box.
    fn full(&mut self) -> Result<(u8, u32)> {
        let word = self.u32()?;
        Ok(((word >> 24) as u8, word & 0x00ff_ffff))
    }

    fn next_box(&mut self) -> Result<Option<([u8; 4], Cursor<'a>)>> {
        if self.0.is_empty() {
            return Ok(None);
        }
        let mut reader = Cursor(self.0);
        let size = reader.u32()?;
        let mut kind = [0; 4];
        kind.copy_from_slice(reader.take(4)?);
        let size = match size {
            0 => self.0.len(),
            1 => usize::try_from(reader.u64()?).map_err(|_| CmafError("a box is too large"))?,
            size => size as usize,
        };
        let header = self.0.len() - reader.0.len();
        let body = size
            .checked_sub(header)
            .ok_or(CmafError("a box is shorter than its header"))?;
        self.take(header)?;
        Ok(Some((kind, Cursor(self.take(body)?))))
    }

    fn find(&self, kind: &[u8; 4]) -> Result<Option<Cursor<'a>>> {
        let mut rest = Cursor(self.0);
        while let Some((found, body)) = rest.next_box()? {
            if &found == kind {
                return Ok(Some(body));
            }
        }
        Ok(None)
    }

    fn require(&self, kind: &[u8; 4]) -> Result<Cursor<'a>> {
        self.find(kind)?
            .ok_or(CmafError("a required box is missing"))
    }
}

fn micros(ticks: u64, timescale: u32) -> Result<u64> {
    u64::try_from(u128::from(ticks) * 1_000_000 / u128::from(timescale))
        .map_err(|_| CmafError("the media time is too large"))
}

impl CmafInit {
    /// Read a single-track initialization segment.
    ///
    /// # Errors
    /// Rejects truncated boxes, several tracks and a missing or zero timescale.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let file = Cursor(bytes);
        file.require(b"ftyp")?;
        let movie = file.require(b"moov")?;
        let mut tracks = Cursor(movie.0);
        let mut track = None;
        while let Some((kind, body)) = tracks.next_box()? {
            if &kind == b"trak" && track.replace(body).is_some() {
                return Err(CmafError("a CMAF track file must hold one track"));
            }
        }
        let media = track
            .ok_or(CmafError("the track box is missing"))?
            .require(b"mdia")?;
        let mut header = media.require(b"mdhd")?;
        let (version, _) = header.full()?;
        header.take(if version == 1 { 16 } else { 8 })?;
        let timescale = header.u32()?;
        if timescale == 0 {
            return Err(CmafError("the media timescale is zero"));
        }
        let mut entries = media.require(b"minf")?.require(b"stbl")?.require(b"stsd")?;
        entries.take(8)?;
        let (kind, entry) = entries
            .next_box()?
            .ok_or(CmafError("the sample entry is missing"))?;
        let mut defaults = movie.require(b"mvex")?.require(b"trex")?;
        defaults.take(12)?;
        let default_duration = defaults.u32()?;
        defaults.take(4)?;
        Ok(Self {
            timescale,
            codec: codec(kind, entry)?,
            default_duration,
            default_flags: defaults.u32()?,
        })
    }

    /// Read the timing of a fragment that belongs to this track.
    ///
    /// # Errors
    /// Rejects truncated boxes and a fragment without samples or decode time.
    pub fn fragment(&self, bytes: &[u8]) -> Result<CmafFragment> {
        let mut file = Cursor(bytes);
        let mut start = None;
        let mut independent = None;
        let mut duration = 0_u64;
        // A low-latency encoder writes several chunks into one fragment.
        while let Some((kind, movie)) = file.next_box()? {
            if &kind != b"moof" {
                continue;
            }
            let track = movie.require(b"traf")?;
            let mut header = track.require(b"tfhd")?;
            let (_, flags) = header.full()?;
            header.take(4)?;
            for (flag, len) in [(0x01, 8), (0x02, 4)] {
                if flags & flag != 0 {
                    header.take(len)?;
                }
            }
            let mut sample_duration = self.default_duration;
            let mut sample_flags = self.default_flags;
            if flags & 0x08 != 0 {
                sample_duration = header.u32()?;
            }
            if flags & 0x10 != 0 {
                header.take(4)?;
            }
            if flags & 0x20 != 0 {
                sample_flags = header.u32()?;
            }
            if start.is_none() {
                let mut time = track.require(b"tfdt")?;
                let (version, _) = time.full()?;
                start = Some(if version == 1 {
                    time.u64()?
                } else {
                    u64::from(time.u32()?)
                });
            }
            let mut runs = Cursor(track.0);
            while let Some((kind, mut run)) = runs.next_box()? {
                if &kind != b"trun" {
                    continue;
                }
                let (_, flags) = run.full()?;
                let samples = run.u32()?;
                if flags & 0x01 != 0 {
                    run.take(4)?;
                }
                let mut first = if flags & 0x04 != 0 {
                    Some(run.u32()?)
                } else {
                    None
                };
                if flags & 0xf00 == 0 {
                    // Every sample uses the defaults, so the count alone is enough.
                    if samples > 0 {
                        independent.get_or_insert(first.unwrap_or(sample_flags) & NON_SYNC == 0);
                    }
                    duration = u64::from(samples)
                        .checked_mul(u64::from(sample_duration))
                        .and_then(|run| duration.checked_add(run))
                        .ok_or(CmafError("the fragment duration is too large"))?;
                    continue;
                }
                for _ in 0..samples {
                    let length = if flags & 0x100 != 0 {
                        run.u32()?
                    } else {
                        sample_duration
                    };
                    if flags & 0x200 != 0 {
                        run.take(4)?;
                    }
                    let own = if flags & 0x400 != 0 {
                        run.u32()?
                    } else {
                        sample_flags
                    };
                    if flags & 0x800 != 0 {
                        run.take(4)?;
                    }
                    independent.get_or_insert(first.take().unwrap_or(own) & NON_SYNC == 0);
                    duration = duration
                        .checked_add(u64::from(length))
                        .ok_or(CmafError("the fragment duration is too large"))?;
                }
            }
        }
        let (Some(start), Some(independent)) = (start, independent) else {
            return Err(CmafError("the fragment has no samples"));
        };
        Ok(CmafFragment {
            start_micros: micros(start, self.timescale)?,
            duration_micros: micros(duration, self.timescale)?,
            independent,
        })
    }
}

/// Name the codec of a sample entry. Unknown entries have no name, which is not an error.
fn codec(kind: [u8; 4], mut entry: Cursor<'_>) -> Result<Option<String>> {
    let name = std::str::from_utf8(&kind).map_err(|_| CmafError("invalid sample entry"))?;
    // Fixed fields of a visual and an audio sample entry (ISO/IEC 14496-12).
    entry.take(match &kind {
        b"avc1" | b"avc3" | b"hvc1" | b"hev1" | b"av01" => 78,
        b"mp4a" | b"Opus" => 28,
        _ => return Ok(None),
    })?;
    Ok(Some(match &kind {
        b"avc1" | b"avc3" => {
            let mut config = entry.require(b"avcC")?;
            config.take(1)?;
            let [profile, compatibility, level] = [config.u8()?, config.u8()?, config.u8()?];
            format!("{name}.{profile:02x}{compatibility:02x}{level:02x}")
        }
        b"hvc1" | b"hev1" => {
            let mut config = entry.require(b"hvcC")?;
            config.take(1)?;
            let profile = config.u8()?;
            let compatibility = config.u32()?.reverse_bits();
            let constraints = config.take(6)?;
            let level = config.u8()?;
            let space = ["", "A", "B", "C"][usize::from(profile >> 6)];
            let tier = if profile & 0x20 == 0 { 'L' } else { 'H' };
            let mut text = format!(
                "{name}.{space}{}.{compatibility:X}.{tier}{level}",
                profile & 0x1f
            );
            let used = constraints.iter().rposition(|byte| *byte != 0);
            for byte in &constraints[..used.map_or(0, |last| last + 1)] {
                text.push_str(&format!(".{byte:X}"));
            }
            text
        }
        b"av01" => {
            let mut config = entry.require(b"av1C")?;
            config.take(1)?;
            let [first, second] = [config.u8()?, config.u8()?];
            let tier = if second & 0x80 == 0 { 'M' } else { 'H' };
            let depth = match (second & 0x40 != 0, second & 0x20 != 0) {
                (true, true) => 12,
                (true, false) => 10,
                (false, _) => 8,
            };
            format!("av01.{}.{:02}{tier}.{depth:02}", first >> 5, first & 0x1f)
        }
        b"Opus" => "opus".to_owned(),
        _ => {
            let mut stream = entry.require(b"esds")?;
            stream.full()?;
            let mut stream = descriptor(&mut stream, 3)?;
            stream.take(2)?;
            let flags = stream.u8()?;
            if flags & 0x80 != 0 {
                stream.take(2)?;
            }
            if flags & 0x40 != 0 {
                let len = stream.u8()?;
                stream.take(usize::from(len))?;
            }
            if flags & 0x20 != 0 {
                stream.take(2)?;
            }
            let mut decoder = descriptor(&mut stream, 4)?;
            let object = decoder.u8()?;
            if object != 0x40 {
                return Ok(Some(format!("mp4a.{object:02x}")));
            }
            decoder.take(12)?;
            let mut config = descriptor(&mut decoder, 5)?;
            let [first, second] = [config.u8()?, config.u8()?];
            let audio = match first >> 3 {
                31 => 32 + ((first & 7) << 3 | second >> 5),
                audio => audio,
            };
            format!("mp4a.40.{audio}")
        }
    }))
}

/// Enter an MPEG-4 descriptor with the expected tag.
fn descriptor<'a>(reader: &mut Cursor<'a>, tag: u8) -> Result<Cursor<'a>> {
    if reader.u8()? != tag {
        return Err(CmafError("unexpected MPEG-4 descriptor"));
    }
    let mut len = 0_usize;
    for _ in 0..4 {
        let byte = reader.u8()?;
        len = len << 7 | usize::from(byte & 0x7f);
        if byte & 0x80 == 0 {
            return Ok(Cursor(reader.take(len)?));
        }
    }
    Err(CmafError("invalid MPEG-4 descriptor length"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atom(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let len = u32::try_from(body.len() + 8).unwrap();
        [&len.to_be_bytes(), kind.as_slice(), body].concat()
    }

    fn words(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_be_bytes()).collect()
    }

    fn init(entry: &[u8], timescale: u32) -> Vec<u8> {
        let stsd = atom(b"stsd", &[words(&[0, 1]), entry.to_vec()].concat());
        let media = [
            atom(b"mdhd", &words(&[0, 0, 0, timescale, 0])),
            atom(b"minf", &atom(b"stbl", &stsd)),
        ]
        .concat();
        let trex = atom(b"trex", &words(&[0, 1, 1, 512, 0, NON_SYNC]));
        let movie = [atom(b"trak", &atom(b"mdia", &media)), atom(b"mvex", &trex)].concat();
        [atom(b"ftyp", b"cmfc\0\0\0\0"), atom(b"moov", &movie)].concat()
    }

    fn video(kind: &[u8; 4], config: &[u8; 4], body: &[u8]) -> Vec<u8> {
        atom(kind, &[vec![0; 78], atom(config, body)].concat())
    }

    #[test]
    fn codec_names_follow_the_decoder_configuration() {
        let name = |entry: &[u8]| CmafInit::parse(&init(entry, 90_000)).unwrap().codec;
        assert_eq!(
            name(&video(b"avc1", b"avcC", &[1, 0x64, 0, 0x1f])).as_deref(),
            Some("avc1.64001f")
        );
        let main10 = [1, 0x02, 0x20, 0, 0, 0, 0x90, 0, 0, 0, 0, 0, 120];
        assert_eq!(
            name(&video(b"hvc1", b"hvcC", &main10)).as_deref(),
            Some("hvc1.2.4.L120.90")
        );
        assert_eq!(
            name(&video(b"av01", b"av1C", &[0x81, 0x08, 0x40, 0])).as_deref(),
            Some("av01.0.08M.10")
        );
        // ES descriptor, decoder configuration and the AAC-LC AudioSpecificConfig,
        // with the padded lengths that FFmpeg writes.
        let esds = [
            vec![0, 0, 0, 0, 3, 0x80, 0x80, 0x80, 27, 0, 1, 0],
            vec![4, 0x80, 0x80, 0x80, 19, 0x40],
            vec![0; 12],
            vec![5, 2, 0x11, 0x90],
        ]
        .concat();
        let mut sized = esds.clone();
        sized[8] = u8::try_from(esds.len() - 9).unwrap();
        let config = esds.len() - 17;
        sized[16] = u8::try_from(config).unwrap();
        let audio = atom(b"mp4a", &[vec![0; 28], atom(b"esds", &sized)].concat());
        assert_eq!(name(&audio).as_deref(), Some("mp4a.40.2"));
        assert_eq!(name(&atom(b"wvtt", &[])), None);
    }

    #[test]
    fn fragment_timing_uses_sample_defaults_and_overrides() {
        let track = CmafInit::parse(&init(&video(b"avc1", b"avcC", &[1, 100, 0, 31]), 15_360));
        let track = track.unwrap();
        let fragment = |header: Vec<u8>, time: Vec<u8>, run: Vec<u8>| {
            let body = [
                atom(b"tfhd", &header),
                atom(b"tfdt", &time),
                atom(b"trun", &run),
            ]
            .concat();
            [
                atom(b"styp", b"msdh\0\0\0\0"),
                atom(b"moof", &atom(b"traf", &body)),
                atom(b"mdat", b"media"),
            ]
            .concat()
        };
        // Thirty default samples of 512 ticks. The first one is marked as a sync sample.
        let defaults = fragment(
            words(&[0, 1]),
            words(&[0x0100_0000, 0, 30_720]),
            words(&[0x04, 30, 0]),
        );
        assert_eq!(
            track.fragment(&defaults).unwrap(),
            CmafFragment {
                start_micros: 2_000_000,
                duration_micros: 1_000_000,
                independent: true,
            }
        );
        // Explicit durations, and a first sample that depends on an earlier one.
        let explicit = fragment(
            words(&[0x20, 1, NON_SYNC]),
            words(&[0, 15_360]),
            words(&[0x100, 2, 15_360, 7_680]),
        );
        assert_eq!(
            track.fragment(&explicit).unwrap(),
            CmafFragment {
                start_micros: 1_000_000,
                duration_micros: 1_500_000,
                independent: false,
            }
        );
        // Two chunks form one fragment.
        let chunked = [defaults.clone(), defaults.clone()].concat();
        assert_eq!(track.fragment(&chunked).unwrap().duration_micros, 2_000_000);
        assert!(track.fragment(&defaults[..60]).is_err());
        assert!(track.fragment(&atom(b"mdat", b"media")).is_err());
        // A huge declared sample count must not cost time or memory.
        let huge = fragment(words(&[0, 1]), words(&[0, 0]), words(&[0x100, u32::MAX]));
        assert!(track.fragment(&huge).is_err());
    }

    #[test]
    fn malformed_initialization_is_rejected_without_a_panic() {
        let valid = init(&video(b"avc1", b"avcC", &[1, 100, 0, 31]), 1_000);
        for len in 0..valid.len() {
            assert!(CmafInit::parse(&valid[..len]).is_err());
        }
        assert!(CmafInit::parse(&init(&atom(b"wvtt", &[]), 0)).is_err());
    }
}
