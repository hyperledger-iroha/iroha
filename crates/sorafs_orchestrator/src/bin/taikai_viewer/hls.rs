//! HLS playlists over verified CMAF fragments.
//!
//! Every rendition lists the same slots. A slot is one media sequence number of the
//! stream, so media sequence and discontinuity numbers agree across renditions. A
//! rendition without a fragment in a slot lists a gap, which lets a player switch to
//! another rendition instead of losing its place.

use iroha_data_model::taikai::{TaikaiAudioLayout, TaikaiTrackKind, TaikaiTrackMetadata};
use norito::{NoritoDeserialize, NoritoSchema, NoritoSerialize};
use sorafs_car::taikai_cmaf::{CmafFragment, CmafInit};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    fs,
    path::Path,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// A jump of the encoder's clock against the signed timeline that restarts decoding.
const CLOCK_JUMP_MICROS: u64 = 100_000;

/// One rendition of a presentation.
#[derive(Clone, Debug, PartialEq, Eq, NoritoSerialize, NoritoDeserialize, NoritoSchema)]
#[norito_schema(name = "taikai_viewer::hls::Rendition")]
pub(super) struct Rendition {
    pub(super) track: TaikaiTrackMetadata,
    /// RFC 6381 name from the initialization segment.
    pub(super) codec: Option<String>,
}

/// One verified fragment in the output directory.
#[derive(Clone, Debug, PartialEq, Eq, NoritoSerialize, NoritoDeserialize, NoritoSchema)]
#[norito_schema(name = "taikai_viewer::hls::Media")]
pub(super) struct Media {
    pub(super) uri: String,
    /// File name of the initialization segment.
    pub(super) init: String,
    pub(super) bytes: u64,
    /// Signed presentation time minus the encoder's decode time.
    pub(super) clock_micros: Option<i64>,
    /// A player can start at this fragment.
    pub(super) independent: bool,
}

/// One media sequence number across all renditions.
#[derive(Clone, Debug, PartialEq, Eq, NoritoSerialize, NoritoDeserialize, NoritoSchema)]
#[norito_schema(name = "taikai_viewer::hls::Slot")]
pub(super) struct Slot {
    pub(super) sequence: u64,
    pub(super) start: u64,
    pub(super) end: u64,
    /// The encoder restarted before this slot.
    pub(super) discontinuity: bool,
    pub(super) media: BTreeMap<String, Media>,
}

impl Slot {
    /// Largest difference between the encoder clocks of two renditions.
    pub(super) fn skew_micros(&self) -> Option<u64> {
        let mut clocks = self.media.values().filter_map(|media| media.clock_micros);
        let first = clocks.next()?;
        let (low, high) = clocks.fold((first, first), |(low, high), clock| {
            (low.min(clock), high.max(clock))
        });
        Some(high.abs_diff(low))
    }
}

/// The most slots of one recording, about 19 days of 1.6 seconds each.
const MAX_SLOTS: u64 = 1 << 20;

/// A publisher can sign any jump, and every missing number costs memory.
pub(super) fn require_range(first: u64, last: u64) -> Result<()> {
    if last - first >= MAX_SLOTS {
        return Err("the Taikai sequence numbers are too far apart for one recording".into());
    }
    Ok(())
}

/// Slots for all signed spans. Sequence numbers that no rendition has share the time between
/// their neighbors.
pub(super) fn contiguous_slots(spans: &BTreeMap<u64, (u64, u64)>) -> Result<Vec<Slot>> {
    if let (Some((first, _)), Some((last, _))) = (spans.first_key_value(), spans.last_key_value()) {
        require_range(*first, *last)?;
    }
    let mut slots: Vec<Slot> = Vec::with_capacity(spans.len());
    let mut push = |sequence, start, end| {
        slots.push(Slot {
            sequence,
            start,
            end,
            discontinuity: false,
            media: BTreeMap::new(),
        });
    };
    let mut previous: Option<(u64, u64)> = None;
    for (&sequence, &(start, end)) in spans {
        if let Some((last, mut cut)) = previous {
            let missing = sequence - last - 1;
            let hole = start.checked_sub(cut).filter(|hole| *hole >= missing);
            let hole = hole.filter(|hole| missing != 0 || *hole == 0);
            let mut hole = hole.ok_or("Taikai presentation intervals overlap or regress")?;
            for left in (1..=missing).rev() {
                let length = hole / left;
                push(sequence - left, cut, cut + length);
                cut += length;
                hole -= length;
            }
        }
        push(sequence, start, end);
        previous = Some((sequence, end));
    }
    Ok(slots)
}

/// Whether decoding must restart between two fragments of a rendition.
pub(super) fn restarts(previous: &Media, next: &Media) -> bool {
    previous.init != next.init
        || matches!(
            (previous.clock_micros, next.clock_micros),
            (Some(before), Some(after)) if before.abs_diff(after) > CLOCK_JUMP_MICROS
        )
}

fn label(rendition: &str) -> blake3::Hash {
    blake3::hash(rendition.as_bytes())
}

pub(super) fn track_uri(rendition: &str) -> String {
    format!("track-{}.m3u8", label(rendition))
}

pub(super) fn init_uri(rendition: &str, init: &[u8]) -> String {
    format!("init-{}-{}.mp4", label(rendition), blake3::hash(init))
}

/// Whether a file still has the content that its name commits to.
pub(super) fn authentic_file(path: &Path) -> bool {
    let named = path
        .file_stem()
        .and_then(|name| name.to_str()?.rsplit('-').next())
        .and_then(|digest| blake3::Hash::from_hex(digest).ok());
    let actual = fs::File::open(path).and_then(|file| {
        let mut digest = blake3::Hasher::new();
        digest.update_reader(file)?;
        Ok(digest.finalize())
    });
    matches!((named, actual), (Some(named), Ok(actual)) if named == actual)
}

/// Describe a verified fragment. Media that this reader cannot parse is still listed,
/// because its bytes are authentic and a player may know the format.
pub(super) fn describe(
    rendition: &str,
    sequence: u64,
    start: u64,
    init: &[u8],
    payload: &[u8],
    digest: blake3::Hash,
) -> (Media, Option<String>) {
    let parsed = CmafInit::parse(init).ok();
    let fragment: Option<CmafFragment> =
        parsed.as_ref().and_then(|init| init.fragment(payload).ok());
    let media = Media {
        uri: format!("media-{}-{sequence}-{digest}.m4s", label(rendition)),
        init: init_uri(rendition, init),
        bytes: payload.len() as u64,
        clock_micros: fragment.and_then(|fragment| {
            i64::try_from(i128::from(start) - i128::from(fragment.start_micros)).ok()
        }),
        independent: fragment.is_some_and(|fragment| fragment.independent),
    };
    (media, parsed.and_then(|init| init.codec))
}

/// A complete recording or the advertised window of a live stream.
pub(super) struct Presentation<'a> {
    pub(super) renditions: &'a BTreeMap<String, Rendition>,
    /// Slots with contiguous sequence numbers.
    pub(super) slots: &'a [Slot],
    /// Discontinuities before the first listed slot.
    pub(super) discontinuities: u64,
    pub(super) target_secs: u64,
    /// A complete recording that never changes.
    pub(super) recording: bool,
    /// No slot follows the last one.
    pub(super) ended: bool,
}

impl Presentation<'_> {
    /// Media playlists followed by the multivariant playlist, as file names and text.
    pub(super) fn playlists(&self) -> Result<Vec<(String, String)>> {
        if self
            .slots
            .windows(2)
            .any(|pair| pair[0].sequence + 1 != pair[1].sequence)
        {
            return Err("HLS slots must have contiguous sequence numbers".into());
        }
        // A rendition that left the stream has nothing to offer a new player. A player that
        // already uses its playlist sees the gaps there.
        let listed: Vec<_> = self
            .renditions
            .iter()
            .filter(|(id, _)| self.slots.iter().any(|slot| slot.media.contains_key(*id)))
            .collect();
        let independent = self
            .slots
            .iter()
            .flat_map(|slot| slot.media.values())
            .all(|media| media.independent);
        let mut lists = Vec::with_capacity(self.renditions.len() + 1);
        for id in self.renditions.keys() {
            lists.push((track_uri(id), self.media(id, independent)?));
        }
        lists.push((
            "master.m3u8".to_owned(),
            self.multivariant(&listed, independent)?,
        ));
        Ok(lists)
    }

    fn media(&self, id: &str, independent: bool) -> Result<String> {
        let first = self.slots.first().ok_or("empty Taikai presentation")?;
        let gaps = self.slots.iter().any(|slot| !slot.media.contains_key(id));
        let mut list = format!(
            "#EXTM3U\n#EXT-X-VERSION:{}\n#EXT-X-TARGETDURATION:{}\n#EXT-X-MEDIA-SEQUENCE:{}\n",
            if gaps { 8 } else { 7 },
            self.target_secs,
            first.sequence,
        );
        if self.discontinuities != 0 {
            writeln!(
                list,
                "#EXT-X-DISCONTINUITY-SEQUENCE:{}",
                self.discontinuities
            )?;
        }
        if self.recording {
            list.push_str("#EXT-X-PLAYLIST-TYPE:VOD\n");
        }
        if independent {
            list.push_str("#EXT-X-INDEPENDENT-SEGMENTS\n");
        }
        let mut map = "";
        for slot in self.slots {
            if slot.discontinuity {
                list.push_str("#EXT-X-DISCONTINUITY\n");
            }
            let duration = slot.end - slot.start;
            let info = format!(
                "#EXTINF:{}.{:06},",
                duration / 1_000_000,
                duration % 1_000_000
            );
            if let Some(media) = slot.media.get(id) {
                if map != media.init {
                    map = &media.init;
                    writeln!(list, "#EXT-X-MAP:URI=\"{map}\"")?;
                }
                writeln!(list, "{info}\n{}", media.uri)?;
            } else {
                writeln!(list, "#EXT-X-GAP\n{info}\ngap-{}.m4s", slot.sequence)?;
            }
        }
        if self.ended {
            list.push_str("#EXT-X-ENDLIST\n");
        }
        Ok(list)
    }

    /// Peak bits per second of the listed fragments, at least the declared average.
    fn peak(&self, id: &str, rendition: &Rendition) -> u64 {
        self.slots
            .iter()
            .filter_map(|slot| {
                let duration = (slot.end - slot.start).max(1);
                slot.media
                    .get(id)
                    .map(|media| media.bytes.saturating_mul(8_000_000).div_ceil(duration))
            })
            .fold(
                u64::from(rendition.track.average_bitrate_kbps) * 1000,
                u64::max,
            )
    }

    fn multivariant(&self, listed: &[(&String, &Rendition)], independent: bool) -> Result<String> {
        let mut master = "#EXTM3U\n#EXT-X-VERSION:7\n".to_owned();
        if independent {
            master.push_str("#EXT-X-INDEPENDENT-SEGMENTS\n");
        }
        // HLS has no way to announce a data track.
        let (video, audio): (Vec<_>, Vec<_>) = listed
            .iter()
            .filter(|(_, rendition)| rendition.track.kind != TaikaiTrackKind::Data)
            .partition(|(_, rendition)| rendition.track.kind == TaikaiTrackKind::Video);
        if video.is_empty() {
            for (id, rendition) in &audio {
                writeln!(
                    master,
                    "#EXT-X-STREAM-INF:BANDWIDTH={}{}\n{}",
                    self.peak(id, rendition),
                    codecs(std::iter::once(*rendition)),
                    track_uri(id)
                )?;
            }
            return Ok(master);
        }
        let mut audio_peak = 0;
        for (index, (id, rendition)) in audio.iter().enumerate() {
            let default = if index == 0 { "YES" } else { "NO" };
            // The name stays with its track when others come and go. HLS has no escapes.
            let name = id.replace(['"', '\n', '\r'], "'");
            let channels = rendition
                .track
                .audio_layout
                .map_or_else(String::new, |layout| {
                    let count = match layout {
                        TaikaiAudioLayout::Mono => 1,
                        TaikaiAudioLayout::Stereo => 2,
                        TaikaiAudioLayout::FiveOne => 6,
                        TaikaiAudioLayout::SevenOne => 8,
                        TaikaiAudioLayout::Custom(count) => count,
                    };
                    format!(",CHANNELS=\"{count}\"")
                });
            writeln!(
                master,
                "#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio\",NAME=\"{name}\",DEFAULT={default},AUTOSELECT=YES{channels},URI=\"{}\"",
                track_uri(id)
            )?;
            audio_peak = audio_peak.max(self.peak(id, rendition));
        }
        let group = if audio.is_empty() {
            ""
        } else {
            ",AUDIO=\"audio\""
        };
        for (id, rendition) in video {
            let size = rendition
                .track
                .resolution
                .ok_or("a video rendition has no resolution")?;
            let tracks =
                std::iter::once(rendition).chain(audio.iter().map(|(_, rendition)| *rendition));
            writeln!(
                master,
                "#EXT-X-STREAM-INF:BANDWIDTH={},RESOLUTION={}x{}{}{group}\n{}",
                self.peak(id, rendition) + audio_peak,
                size.width,
                size.height,
                codecs(tracks),
                track_uri(id)
            )?;
        }
        Ok(master)
    }
}

/// The `CODECS` attribute of tracks that play together. A partial list misleads a player
/// more than none.
fn codecs<'a>(tracks: impl Iterator<Item = &'a Rendition>) -> String {
    tracks
        .map(|rendition| rendition.codec.as_deref())
        .collect::<Option<BTreeSet<_>>>()
        .map(|names| {
            let names: Vec<_> = names.into_iter().collect();
            format!(",CODECS=\"{}\"", names.join(","))
        })
        .unwrap_or_default()
}

/// The target duration that covers a slot.
pub(super) fn target_secs(slot: &Slot) -> u64 {
    (slot.end - slot.start).div_ceil(1_000_000).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::taikai::{TaikaiAudioLayout, TaikaiCodec, TaikaiResolution};

    fn media(id: &str, sequence: u64, init: &str) -> Media {
        Media {
            uri: format!("{id}-{sequence}.m4s"),
            init: init.to_owned(),
            bytes: 200_000,
            clock_micros: Some(0),
            independent: true,
        }
    }

    fn slot(sequence: u64, entries: &[(&str, &str)]) -> Slot {
        Slot {
            sequence,
            start: sequence * 1_600_000,
            end: (sequence + 1) * 1_600_000,
            discontinuity: false,
            media: entries
                .iter()
                .map(|(id, init)| ((*id).to_owned(), media(id, sequence, init)))
                .collect(),
        }
    }

    fn renditions() -> BTreeMap<String, Rendition> {
        let video = |kbps, width, height| {
            TaikaiTrackMetadata::video(
                TaikaiCodec::AvcHigh,
                kbps,
                TaikaiResolution::new(width, height),
            )
        };
        [
            ("720p", video(3000, 1280, 720), "avc1.64001f"),
            ("480p", video(1200, 854, 480), "avc1.64001e"),
            (
                "audio",
                TaikaiTrackMetadata::audio(TaikaiCodec::AacLc, 128, TaikaiAudioLayout::Stereo),
                "mp4a.40.2",
            ),
        ]
        .into_iter()
        .map(|(id, track, codec)| {
            let codec = Some(codec.to_owned());
            (id.to_owned(), Rendition { track, codec })
        })
        .collect()
    }

    fn text<'a>(lists: &'a [(String, String)], id: &str) -> &'a str {
        let uri = track_uri(id);
        &lists.iter().find(|(name, _)| *name == uri).unwrap().1
    }

    #[test]
    fn a_missing_fragment_is_a_gap_in_one_rendition_only() {
        let renditions = renditions();
        let mut slots = vec![
            slot(7, &[("720p", "a"), ("480p", "b"), ("audio", "c")]),
            slot(8, &[("480p", "b"), ("audio", "c")]),
            slot(9, &[("720p", "a2"), ("480p", "b2"), ("audio", "c2")]),
        ];
        slots[2].discontinuity = true;
        let live = Presentation {
            renditions: &renditions,
            slots: &slots,
            discontinuities: 4,
            target_secs: 2,
            recording: false,
            ended: false,
        };
        let lists = live.playlists().unwrap();
        assert_eq!(lists.last().unwrap().0, "master.m3u8");
        assert_eq!(
            text(&lists, "720p"),
            "#EXTM3U\n#EXT-X-VERSION:8\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:7\n\
             #EXT-X-DISCONTINUITY-SEQUENCE:4\n#EXT-X-INDEPENDENT-SEGMENTS\n\
             #EXT-X-MAP:URI=\"a\"\n#EXTINF:1.600000,\n720p-7.m4s\n\
             #EXT-X-GAP\n#EXTINF:1.600000,\ngap-8.m4s\n\
             #EXT-X-DISCONTINUITY\n#EXT-X-MAP:URI=\"a2\"\n#EXTINF:1.600000,\n720p-9.m4s\n"
        );
        let other = text(&lists, "480p");
        assert!(other.contains("#EXT-X-VERSION:7\n") && !other.contains("#EXT-X-GAP"));
        assert_eq!(other.matches("#EXTINF:").count(), 3);
        let master = &lists.last().unwrap().1;
        assert!(master.contains(
            "BANDWIDTH=4000000,RESOLUTION=1280x720,CODECS=\"avc1.64001f,mp4a.40.2\",AUDIO=\"audio\"\n"
        ));
        assert!(master.contains(
            "TYPE=AUDIO,GROUP-ID=\"audio\",NAME=\"audio\",DEFAULT=YES,AUTOSELECT=YES,CHANNELS=\"2\",URI="
        ));

        // A departed rendition lists gaps and is no longer offered. Numbers may not jump.
        let rest = [slot(10, &[("480p", "b"), ("audio", "c")])];
        let live = Presentation {
            slots: &rest,
            ..live
        };
        let lists = live.playlists().unwrap();
        assert!(text(&lists, "720p").ends_with("#EXT-X-GAP\n#EXTINF:1.600000,\ngap-10.m4s\n"));
        assert!(!lists.last().unwrap().1.contains("1280x720"));
        let torn = [slots[0].clone(), slots[2].clone()];
        assert!(
            Presentation {
                slots: &torn,
                ..live
            }
            .playlists()
            .is_err()
        );
    }

    #[test]
    fn missing_numbers_share_the_time_between_their_neighbors() {
        let spans = BTreeMap::from([(4, (0, 10)), (5, (10, 20)), (8, (41, 50))]);
        let slots = contiguous_slots(&spans).unwrap();
        let list: Vec<_> = slots
            .iter()
            .map(|slot| (slot.sequence, slot.start, slot.end))
            .collect();
        assert_eq!(
            list,
            [
                (4, 0, 10),
                (5, 10, 20),
                (6, 20, 30),
                (7, 30, 41),
                (8, 41, 50)
            ]
        );
        for wrong in [(5, (9, 20)), (5, (11, 20)), (9, (12, 20))] {
            assert!(contiguous_slots(&BTreeMap::from([(4, (0, 10)), wrong])).is_err());
        }
        let far = |last: u64| BTreeMap::from([(0, (0, 10)), (last, (1 << 40, 1 << 41))]);
        assert_eq!(
            contiguous_slots(&far(MAX_SLOTS - 1)).unwrap().len() as u64,
            MAX_SLOTS
        );
        assert!(contiguous_slots(&far(MAX_SLOTS)).is_err());
    }

    #[test]
    fn data_tracks_are_not_offered_as_sound() {
        let mut renditions = renditions();
        renditions.get_mut("audio").unwrap().track.kind = TaikaiTrackKind::Data;
        let slots = [slot(0, &[("720p", "a"), ("audio", "c")])];
        let lists = Presentation {
            renditions: &renditions,
            slots: &slots,
            discontinuities: 0,
            target_secs: 2,
            recording: false,
            ended: false,
        }
        .playlists()
        .unwrap();
        let master = &lists.last().unwrap().1;
        assert!(!master.contains("TYPE=AUDIO") && !master.contains("mp4a"));
    }

    #[test]
    fn a_recording_ends_and_an_unknown_codec_is_not_guessed() {
        let mut renditions = renditions();
        renditions.get_mut("audio").unwrap().codec = None;
        let slots = [slot(0, &[("720p", "a"), ("audio", "c")])];
        let lists = Presentation {
            renditions: &renditions,
            slots: &slots,
            discontinuities: 0,
            target_secs: target_secs(&slots[0]),
            recording: true,
            ended: true,
        }
        .playlists()
        .unwrap();
        let track = text(&lists, "720p");
        assert!(track.contains("#EXT-X-TARGETDURATION:2\n"));
        assert!(
            track.contains("#EXT-X-PLAYLIST-TYPE:VOD\n") && track.ends_with("#EXT-X-ENDLIST\n")
        );
        assert!(!track.contains("DISCONTINUITY"));
        assert!(!lists.last().unwrap().1.contains("CODECS"));
    }

    #[test]
    fn encoder_restarts_are_told_from_ordinary_jitter() {
        let steady = media("v", 1, "a");
        let mut next = media("v", 2, "a");
        next.clock_micros = Some(21_334);
        assert!(!restarts(&steady, &next));
        next.clock_micros = Some(3_200_000);
        assert!(restarts(&steady, &next));
        next = media("v", 2, "other");
        assert!(restarts(&steady, &next));
        let mut pair = slot(3, &[("v", "a"), ("a", "b")]);
        pair.media.get_mut("a").unwrap().clock_micros = Some(-40_000);
        assert_eq!(pair.skew_micros(), Some(40_000));
        // Unparsed media is listed without a clock.
        let (raw, codec) = describe("v", 4, 0, b"init", b"payload", blake3::hash(b"payload"));
        assert!(raw.clock_micros.is_none() && !raw.independent && codec.is_none());
        assert!(!restarts(&raw, &raw));
    }
}
