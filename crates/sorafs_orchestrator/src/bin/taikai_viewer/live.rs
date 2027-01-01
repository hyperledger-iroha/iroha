//! Rolling HLS window of a live stream.
//!
//! [`Assembler`] decides when a media sequence number is complete enough to show.
//! [`LiveDirectory`] owns the output files. It records every file it may later delete,
//! so it can resume after a crash without a leak and without touching other files.

use super::hls::{self, Presentation, Rendition, Slot};
use iroha_crypto::PublicKey;
use iroha_data_model::taikai::{TaikaiStreamBindingV1, TaikaiTrackMetadata};
use norito::{NoritoDeserialize, NoritoSchema, NoritoSerialize};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs, io,
    io::Write as _,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Media sequence and rendition of a fragment.
pub(super) type Key = (u64, String);

/// A verified fragment with the initialization segment of its rendition.
pub(super) struct Ready {
    pub(super) track: TaikaiTrackMetadata,
    pub(super) init: Vec<u8>,
    pub(super) payload: Vec<u8>,
    pub(super) digest: blake3::Hash,
    /// When the publisher signed the closed fragment.
    pub(super) signed_unix_ms: u64,
}

#[derive(Default)]
struct Pending {
    span: (u64, u64),
    /// Renditions that signed this sequence number.
    listed: BTreeSet<String>,
    ready: BTreeMap<String, Ready>,
    first_ready: Option<Instant>,
}

/// A media sequence number that leaves the assembler.
pub(super) struct Release {
    pub(super) sequence: u64,
    pub(super) start: u64,
    pub(super) end: u64,
    pub(super) parts: BTreeMap<String, Ready>,
    /// Renditions that should have been in this slot.
    pub(super) expected: Vec<String>,
    /// Renditions that the next slots go on without, because they were late too often.
    pub(super) dropped: Vec<String>,
    /// The timeline cannot be continued with gaps, so the window starts again.
    pub(super) reset: bool,
}

/// A slot also waits for each rendition whose newest signature is at most this many slots
/// older. A rendition that stops therefore delays the others only this often.
const RECENT: u64 = 2;

/// Slots in a row that wait for a listed rendition in vain. Each wait moves playback back by
/// one slot, so a rendition that is only late has caught up by then.
const MAX_MISSES: u32 = 3;
/// Slots until a dropped rendition is tried again. This doubles with every failure.
const RETRY_AFTER: u64 = 8;
const MAX_RETRY_AFTER: u64 = 64;

/// A rendition that was missing when its last slots were released.
#[derive(Default)]
struct Late {
    misses: u32,
    retry_at: u64,
}

/// Collects fragments of all renditions and releases them in sequence order.
pub(super) struct Assembler {
    window: u64,
    /// Shortest wait for a late rendition once another one is ready.
    hold: Duration,
    /// The next sequence number and the presentation time it should start at.
    next: Option<(u64, Option<u64>)>,
    /// The newest signed sequence number of each rendition, even if it came too late.
    seen: BTreeMap<String, u64>,
    late: BTreeMap<String, Late>,
    pending: BTreeMap<u64, Pending>,
    released: Option<Instant>,
}

impl Assembler {
    /// `resume` is the sequence number and end time of the last slot already on disk,
    /// and `seen` the last sequence number of each rendition there.
    pub(super) fn new(
        window: u64,
        hold: Duration,
        resume: Option<(u64, u64)>,
        seen: BTreeMap<String, u64>,
    ) -> Self {
        Self {
            window,
            hold,
            next: resume.map(|(sequence, end)| (sequence + 1, Some(end))),
            seen,
            late: BTreeMap::new(),
            pending: BTreeMap::new(),
            released: None,
        }
    }

    pub(super) fn started(&self) -> bool {
        self.next.is_some()
    }

    /// Whether a fragment can still enter the window.
    pub(super) fn wants(&self, sequence: u64) -> bool {
        self.next.is_some_and(|(next, _)| sequence >= next)
    }

    /// Record a signed fragment before its media arrives.
    ///
    /// # Errors
    /// Refuses a rendition whose timestamps differ from its siblings at this sequence.
    pub(super) fn announce(
        &mut self,
        sequence: u64,
        rendition: &str,
        span: (u64, u64),
    ) -> Result<()> {
        if !self.started() || self.wants(sequence) {
            let slot = self.pending.entry(sequence).or_insert_with(|| Pending {
                span,
                ..Pending::default()
            });
            if slot.span != span {
                return Err(format!(
                    "rendition `{rendition}` does not share the timestamps of sequence {sequence}, so players could not switch to it"
                )
                .into());
            }
            slot.listed.insert(rendition.to_owned());
        }
        let seen = self.seen.entry(rendition.to_owned()).or_default();
        *seen = sequence.max(*seen);
        Ok(())
    }

    /// Renditions that the slot at `sequence` waits for. One that is already further ahead
    /// skipped the slot, so there is nothing to wait for.
    fn expected(&self, sequence: u64) -> Vec<String> {
        let listed = self.pending.get(&sequence).map(|slot| &slot.listed);
        self.seen
            .iter()
            .filter(|(rendition, seen)| {
                listed.is_some_and(|listed| listed.contains(*rendition))
                    || (**seen < sequence && seen.saturating_add(RECENT) >= sequence)
            })
            .map(|(rendition, _)| rendition.clone())
            .collect()
    }

    /// Whether this slot goes on without a rendition that was late too often. A link that is
    /// too slow for all renditions then still plays the others at full speed.
    fn skips(&self, sequence: u64, rendition: &str) -> bool {
        self.late
            .get(rendition)
            .is_some_and(|late| late.misses >= MAX_MISSES && sequence < late.retry_at)
    }

    /// Remember which renditions were missing from a released slot. Returns the ones that the
    /// next slots do not wait for.
    fn note(
        &mut self,
        sequence: u64,
        expected: &[String],
        parts: &BTreeMap<String, Ready>,
    ) -> Vec<String> {
        if parts.is_empty() {
            // Nothing arrived, so there is no better rendition to go on with.
            self.late.clear();
            return Vec::new();
        }
        let mut dropped = Vec::new();
        for rendition in expected {
            if parts.contains_key(rendition) {
                self.late.remove(rendition);
            } else if !self.skips(sequence, rendition) {
                let late = self.late.entry(rendition.clone()).or_default();
                late.misses += 1;
                if let Some(failures) = late.misses.checked_sub(MAX_MISSES) {
                    let pause = (RETRY_AFTER << failures.min(8)).min(MAX_RETRY_AFTER);
                    late.retry_at = sequence + 1 + pause;
                    if failures == 0 {
                        dropped.push(rendition.clone());
                    }
                }
            }
        }
        dropped
    }

    /// Choose the first slot once the live edge is known. `listed` holds the renditions
    /// signed at each sequence number. The oldest slot of the window that covers every
    /// current rendition gives a player the most to buffer.
    pub(super) fn start(&mut self, listed: &BTreeMap<u64, BTreeSet<String>>) {
        let Some((&newest, _)) = self.pending.last_key_value() else {
            return;
        };
        if self.started() {
            return;
        }
        let current: BTreeSet<_> = self.expected(newest).into_iter().collect();
        let oldest = newest.saturating_sub(self.window - 1);
        let first = listed
            .range(oldest..=newest)
            .find(|(_, renditions)| current.is_subset(renditions))
            .map_or(newest, |(sequence, _)| *sequence);
        self.pending = self.pending.split_off(&first);
        self.next = Some((first, None));
    }

    pub(super) fn ready(&mut self, (sequence, rendition): Key, media: Ready, now: Instant) {
        if self.wants(sequence)
            && let Some(slot) = self.pending.get_mut(&sequence)
        {
            slot.first_ready.get_or_insert(now);
            slot.ready.insert(rendition, media);
        }
    }

    /// Whether a listed fragment is still missing from a slot that can use it.
    pub(super) fn lacks(&self, (sequence, rendition): &Key) -> bool {
        self.wants(*sequence)
            && !self.skips(*sequence, rendition)
            && self
                .pending
                .get(sequence)
                .is_some_and(|slot| !slot.ready.contains_key(rendition))
    }

    /// When the next slot is released without its late renditions.
    pub(super) fn deadline(&self) -> Option<Instant> {
        let (next, _) = self.next?;
        let ready = self
            .pending
            .range(next..)
            .find_map(|(_, slot)| slot.first_ready)?;
        // A slot that waited behind its predecessor still gets a full hold.
        Some(self.released.map_or(ready, |at| at.max(ready)) + self.patience(next))
    }

    /// How long a slot waits. This is always more than its own length. If a rendition is
    /// steadily late, every wait moves playback further back until the rendition arrives in
    /// time. A fragment that is listed is on its way and deserves more than one that may not
    /// exist, unless its rendition was late too often.
    fn patience(&self, sequence: u64) -> Duration {
        let Some((at, slot)) = self.pending.range(sequence..).next() else {
            return self.hold;
        };
        let length = Duration::from_micros(slot.span.1 - slot.span.0);
        let coming = *at == sequence
            && slot.listed.iter().any(|rendition| {
                !slot.ready.contains_key(rendition)
                    && self
                        .late
                        .get(rendition)
                        .is_none_or(|late| late.misses < MAX_MISSES)
            });
        self.hold
            .max(if coming { length * 2 } else { length * 5 / 4 })
    }

    /// Release the next slot if it is complete or its wait has ended.
    pub(super) fn release(&mut self, now: Instant) -> Option<Release> {
        let (next, cut) = self.next?;
        let expected = self.expected(next);
        let complete = self.pending.get(&next).is_some_and(|slot| {
            !slot.ready.is_empty()
                && expected.iter().all(|rendition| {
                    slot.ready.contains_key(rendition) || self.skips(next, rendition)
                })
        });
        if !complete && self.deadline().is_none_or(|deadline| now < deadline) {
            return None;
        }
        let (&sequence, known) = self.pending.range(next..).next()?;
        let (start, end) = known.span;
        let cut = cut.unwrap_or(start);
        if sequence == next && start == cut {
            let slot = self.pending.remove(&next)?;
            self.released = Some(now);
            self.next = Some((next + 1, Some(end)));
            let dropped = self.note(sequence, &expected, &slot.ready);
            return Some(Release {
                sequence,
                start,
                end,
                parts: slot.ready,
                expected,
                dropped,
                reset: false,
            });
        }
        // The publisher skipped sequence numbers, or no operator listed them in time.
        // One wait covers the whole hole.
        let missing = sequence - next;
        // Slots longer than their neighbor would raise the target duration for good.
        let fits = |hole: u64| {
            hole >= missing
                && (hole / missing).div_ceil(1_000_000) <= (end - start).div_ceil(1_000_000)
        };
        let expected = known.listed.iter().cloned().collect();
        if (1..self.window).contains(&missing)
            && let Some(hole) = start.checked_sub(cut).filter(|hole| fits(*hole))
        {
            let end = cut + hole / missing;
            self.next = Some((next + 1, Some(end)));
            return Some(Release {
                sequence: next,
                start: cut,
                end,
                parts: BTreeMap::new(),
                expected,
                dropped: Vec::new(),
                reset: false,
            });
        }
        let slot = self.pending.remove(&sequence)?;
        self.released = Some(now);
        self.next = Some((sequence + 1, Some(end)));
        let dropped = self.note(sequence, &expected, &slot.ready);
        Some(Release {
            sequence,
            start,
            end,
            parts: slot.ready,
            expected,
            dropped,
            reset: true,
        })
    }

    /// Drop a backlog that this viewer cannot work off and rejoin the live edge.
    /// Returns the number of skipped slots.
    pub(super) fn catch_up(&mut self) -> u64 {
        let (Some((next, _)), Some((&newest, _))) = (self.next, self.pending.last_key_value())
        else {
            return 0;
        };
        if newest.saturating_sub(next) < self.window * 2 {
            return 0;
        }
        let first = newest - (self.window - 1);
        self.pending = self.pending.split_off(&first);
        self.next = Some((first, None));
        first - next
    }
}

pub(super) const STATE: &str = "taikai-live.norito";
const LOCK: &str = "taikai-live.lock";
const STAGED: &str = ".taikai-live-";
/// Several times what the longest live window of all renditions needs.
const MAX_STATE_BYTES: usize = 64 * 1024 * 1024;

/// Renditions whose playlists stay even after they left the stream.
const MAX_RENDITIONS: usize = 32;

/// Everything this viewer put into the directory.
#[derive(Clone, NoritoSerialize, NoritoDeserialize, NoritoSchema)]
#[norito_schema(name = "taikai_viewer::live::State")]
struct State {
    publisher: PublicKey,
    stream: TaikaiStreamBindingV1,
    renditions: BTreeMap<String, Rendition>,
    /// Slots whose files are on disk. Players see the last `window` of them.
    slots: Vec<Slot>,
    /// Discontinuities of slots that are no longer in `slots`.
    discontinuities: u64,
    target_secs: u64,
    /// Files of removed slots. The next update deletes them.
    expired: Vec<String>,
}

impl State {
    /// Initialization segments and media playlists.
    fn names(&self) -> BTreeSet<String> {
        self.slots
            .iter()
            .flat_map(|slot| slot.media.values().map(|media| media.init.clone()))
            .chain(self.renditions.keys().map(|id| hls::track_uri(id)))
            .collect()
    }
}

/// Exclusive owner of one live output directory.
pub(super) struct LiveDirectory {
    path: PathBuf,
    window: usize,
    state: State,
    /// When each slot was added, as far as this process knows.
    added: VecDeque<Instant>,
    _lock: fs::File,
}

impl LiveDirectory {
    /// Open an empty directory, or resume the same stream in a directory written before.
    ///
    /// # Errors
    /// Refuses a directory with other content, another stream or a second viewer.
    pub(super) fn open(
        path: &Path,
        publisher: &PublicKey,
        stream: TaikaiStreamBindingV1,
        window: usize,
    ) -> Result<Self> {
        fs::create_dir_all(path)?;
        // Refuse a foreign directory before the lock file is created in it.
        Self::load(path, publisher, stream)?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path.join(LOCK))?;
        lock.try_lock()
            .map_err(|_| format!("another viewer is already writing to `{}`", path.display()))?;
        // The previous owner may have written until it released the lock.
        let state = Self::load(path, publisher, stream)?;
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            if entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(STAGED))
            {
                fs::remove_file(entry.path())?;
            }
        }
        let mut directory = Self {
            path: path.to_owned(),
            window,
            state: state.unwrap_or_else(|| State {
                publisher: publisher.clone(),
                stream,
                renditions: BTreeMap::new(),
                slots: Vec::new(),
                discontinuities: 0,
                target_secs: 1,
                expired: Vec::new(),
            }),
            added: VecDeque::new(),
            _lock: lock,
        };
        directory.recover()?;
        directory.added = vec![Instant::now(); directory.state.slots.len()].into();
        Ok(directory)
    }

    /// The state on disk, or nothing in an empty directory.
    fn load(
        path: &Path,
        publisher: &PublicKey,
        stream: TaikaiStreamBindingV1,
    ) -> Result<Option<State>> {
        match fs::symlink_metadata(path.join(STATE)) {
            Ok(_) => {
                let bytes = super::read_bounded_regular_file(
                    &path.join(STATE),
                    "live playback state",
                    MAX_STATE_BYTES,
                )?;
                let state: State = norito::decode_canonical(&bytes).map_err(|error| {
                    format!(
                        "`{}` is damaged ({error}); choose an empty --hls-out directory",
                        path.join(STATE).display()
                    )
                })?;
                if &state.publisher != publisher || state.stream != stream {
                    return Err(format!(
                        "`{}` holds another stream; choose an empty --hls-out directory",
                        path.display()
                    )
                    .into());
                }
                Ok(Some(state))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let foreign = fs::read_dir(path)?.find_map(|entry| {
                    let name = entry.ok()?.file_name();
                    let own = name == LOCK || name.to_str()?.starts_with(STAGED);
                    (!own).then_some(name)
                });
                if let Some(name) = foreign {
                    return Err(format!(
                        "`{}` already contains {name:?}; live playback needs an empty --hls-out directory because it deletes old media",
                        path.display()
                    )
                    .into());
                }
                Ok(None)
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Keep the longest run of slots at the end whose files survived. An interrupted
    /// update lost at most the files of its newest slot, which can be fetched again.
    fn recover(&mut self) -> Result<()> {
        self.delete_expired()?;
        let intact: Vec<bool> = self
            .state
            .slots
            .iter()
            .map(|slot| {
                slot.media.values().all(|media| {
                    hls::authentic_file(&self.path.join(&media.uri))
                        && hls::authentic_file(&self.path.join(&media.init))
                })
            })
            .collect();
        if intact.iter().all(|intact| *intact) {
            return Ok(());
        }
        let mut state = self.state.clone();
        let end = intact.len() - usize::from(!intact[intact.len() - 1]);
        let start = intact[..end]
            .iter()
            .rposition(|intact| !intact)
            .map_or(0, |last| last + 1);
        let kept: Vec<_> = state.slots.drain(..).collect();
        for (index, slot) in kept.into_iter().enumerate() {
            if (start..end).contains(&index) {
                state.slots.push(slot);
            } else {
                state.discontinuities += u64::from(index < start && slot.discontinuity);
                state
                    .expired
                    .extend(slot.media.into_values().map(|media| media.uri));
            }
        }
        let unused: Vec<_> = self
            .state
            .names()
            .difference(&state.names())
            .cloned()
            .collect();
        state.expired.extend(unused);
        self.write_state(&state)?;
        self.state = state;
        self.delete_expired()
    }

    /// The sequence number and end time of the newest slot.
    pub(super) fn last(&self) -> Option<(u64, u64)> {
        self.state
            .slots
            .last()
            .map(|slot| (slot.sequence, slot.end))
    }

    /// The last sequence number of each rendition on disk.
    pub(super) fn seen(&self) -> BTreeMap<String, u64> {
        self.state
            .slots
            .iter()
            .flat_map(|slot| slot.media.keys().map(|id| (id.clone(), slot.sequence)))
            .collect()
    }

    /// How many of the oldest slots no player can need any more. A removed segment stays as
    /// long as the playlist that listed it last, in slots and in time. Several slots can come
    /// at once after an interruption.
    fn outdated(&self, now: Instant) -> usize {
        let count = self.state.slots.len();
        let excess = count.saturating_sub(self.window * 2);
        let length = Duration::from_secs(self.state.target_secs * self.window as u64);
        (0..excess)
            .take_while(|index| {
                // A slot leaves the playlist when the window behind it is full.
                self.added
                    .get(index + self.window)
                    .is_none_or(|left| now.duration_since(*left) >= length)
            })
            .count()
            .max(count.saturating_sub(self.window * 4))
    }

    /// Add one slot and refresh the playlists.
    ///
    /// # Errors
    /// Reports file errors. The same slot can be added again after reopening.
    pub(super) fn append(&mut self, release: Release) -> Result<&Slot> {
        let mut state = self.state.clone();
        self.delete_expired()?;
        state.expired.clear();
        let mut files = BTreeMap::new();
        let reset = state
            .slots
            .last()
            .is_some_and(|last| release.reset || last.sequence + 1 != release.sequence);
        let mut slot = Slot {
            sequence: release.sequence,
            start: release.start,
            end: release.end,
            discontinuity: reset,
            media: BTreeMap::new(),
        };
        for (id, ready) in release.parts {
            let (media, codec) = hls::describe(
                &id,
                slot.sequence,
                slot.start,
                &ready.init,
                &ready.payload,
                ready.digest,
            );
            let previous = state
                .slots
                .iter()
                .rev()
                .find_map(|slot| slot.media.get(&id));
            slot.discontinuity |= previous.is_some_and(|last| hls::restarts(last, &media));
            if previous.is_none_or(|last| last.init != media.init) {
                files.insert(media.init.clone(), ready.init);
            }
            files.insert(media.uri.clone(), ready.payload);
            state.renditions.insert(
                id.clone(),
                Rendition {
                    track: ready.track,
                    codec,
                },
            );
            slot.media.insert(id, media);
        }
        // RFC 8216 keeps the target fixed. Only a longer fragment can force a change.
        state.target_secs = state.target_secs.max(hls::target_secs(&slot));
        let now = Instant::now();
        let excess = self.outdated(now);
        for old in state.slots.drain(..excess).collect::<Vec<_>>() {
            state.discontinuities += u64::from(old.discontinuity);
            state
                .expired
                .extend(old.media.into_values().map(|media| media.uri));
        }
        state.slots.push(slot);
        // Players may still poll the playlist of a rendition that ended, so it stays.
        while state.renditions.len() > MAX_RENDITIONS {
            let gone = state
                .renditions
                .keys()
                .find(|id| !state.slots.iter().any(|slot| slot.media.contains_key(*id)))
                .cloned();
            let Some(gone) = gone else { break };
            state.renditions.remove(&gone);
        }
        let unused: Vec<_> = self
            .state
            .names()
            .difference(&state.names())
            .cloned()
            .collect();
        state.expired.extend(unused);
        // Name the files before they exist, so a crash cannot leave unknown ones.
        self.write_state(&state)?;
        for (name, bytes) in files {
            self.write(&name, &bytes)?;
        }
        self.state = state;
        self.added.drain(..excess);
        self.added.push_back(now);
        self.publish(false)?;
        self.state
            .slots
            .last()
            .ok_or_else(|| "a live slot vanished".into())
    }

    /// Mark the stream as finished, so that players stop asking for more.
    pub(super) fn finish(&mut self) -> Result<()> {
        if self.state.slots.is_empty() {
            return Ok(());
        }
        self.publish(true)
    }

    fn publish(&self, ended: bool) -> Result<()> {
        // A playlist cannot jump over sequence numbers. It starts again behind a jump.
        let run = self
            .state
            .slots
            .windows(2)
            .rposition(|pair| pair[0].sequence + 1 != pair[1].sequence)
            .map_or(0, |last| last + 1);
        let split = self.state.slots.len().saturating_sub(self.window).max(run);
        let (hidden, slots) = self.state.slots.split_at(split);
        // A window of gaps alone has nothing to play yet.
        if slots.iter().all(|slot| slot.media.is_empty()) {
            return Ok(());
        }
        let hidden = hidden.iter().filter(|slot| slot.discontinuity).count() as u64;
        let lists = Presentation {
            renditions: &self.state.renditions,
            slots,
            discontinuities: self.state.discontinuities + hidden,
            target_secs: self.state.target_secs,
            recording: false,
            ended,
        }
        .playlists()?;
        for (name, text) in lists {
            self.write(&name, text.as_bytes())?;
        }
        Ok(())
    }

    fn write_state(&self, state: &State) -> Result<()> {
        Ok(self.write(STATE, &norito::encode_canonical(state)?)?)
    }

    fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let mut options = tempfile::Builder::new();
        options.prefix(STAGED);
        // Media is public and is usually served by another user.
        #[cfg(unix)]
        options.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o644));
        let mut file = options.tempfile_in(&self.path)?;
        file.write_all(bytes)?;
        if name == STATE {
            file.as_file().sync_all()?;
        }
        file.persist(self.path.join(name))
            .map_err(|error| error.error)?;
        Ok(())
    }

    fn delete_expired(&self) -> Result<()> {
        for name in &self.state.expired {
            let own = !name.contains(['/', '\\'])
                && ["media-", "init-", "track-"]
                    .iter()
                    .any(|prefix| name.starts_with(prefix));
            if !own {
                return Err("live playback state names a file outside its directory".into());
            }
            match fs::remove_file(self.path.join(name)) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
    use iroha_data_model::taikai::{TaikaiCodec, TaikaiResolution};

    const STEP: u64 = 2_000_000;
    const HOLD: Duration = Duration::from_secs(2);

    fn ready(tag: &str) -> Ready {
        let payload = tag.as_bytes().to_vec();
        Ready {
            track: TaikaiTrackMetadata::video(
                TaikaiCodec::AvcHigh,
                1000,
                TaikaiResolution::new(1280, 720),
            ),
            init: b"init".to_vec(),
            digest: blake3::hash(&payload),
            payload,
            signed_unix_ms: 1,
        }
    }

    fn span(sequence: u64) -> (u64, u64) {
        (sequence * STEP, (sequence + 1) * STEP)
    }

    fn key(sequence: u64, id: &str) -> Key {
        (sequence, id.to_owned())
    }

    fn deliver(live: &mut Assembler, sequence: u64, id: &str, now: Instant) {
        live.announce(sequence, id, span(sequence)).unwrap();
        live.ready(key(sequence, id), ready(&format!("{id}-{sequence}")), now);
    }

    fn taken(release: Option<Release>) -> Option<(u64, Vec<String>, bool)> {
        release.map(|slot| {
            assert!(slot.reset || (slot.start, slot.end) == span(slot.sequence));
            (slot.sequence, slot.parts.into_keys().collect(), slot.reset)
        })
    }

    fn names(ids: &[&str]) -> BTreeSet<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    fn slot_of(sequence: u64, ids: &[&str], reset: bool) -> Option<(u64, Vec<String>, bool)> {
        Some((sequence, names(ids).into_iter().collect(), reset))
    }

    fn assembler(window: u64, resume: Option<(u64, u64)>) -> Assembler {
        Assembler::new(window, HOLD, resume, BTreeMap::new())
    }

    #[test]
    fn a_late_rendition_delays_one_slot_and_can_return() {
        let now = Instant::now();
        let mut live = assembler(3, None);
        let mut listed = BTreeMap::new();
        for sequence in 4..8 {
            live.announce(sequence, "hi", span(sequence)).unwrap();
            listed.insert(sequence, names(&["hi"]));
        }
        for sequence in 6..8 {
            live.announce(sequence, "lo", span(sequence)).unwrap();
            listed.insert(sequence, names(&["hi", "lo"]));
        }
        assert!(live.release(now).is_none());
        live.start(&listed);
        // The window covers 5, 6 and 7, and both renditions exist from 6.
        assert!(!live.wants(5) && live.wants(6));
        live.ready(key(6, "hi"), ready("a"), now);
        assert!(live.release(now).is_none());
        live.ready(key(6, "lo"), ready("b"), now);
        assert_eq!(taken(live.release(now)), slot_of(6, &["hi", "lo"], false));

        live.ready(key(7, "hi"), ready("c"), now);
        // The late fragment is listed, so it gets the length of two slots.
        let late = now + Duration::from_secs(4);
        assert_eq!(live.deadline(), Some(late));
        assert!(live.release(now + HOLD).is_none());
        let release = live.release(late).unwrap();
        assert_eq!(release.expected, ["hi", "lo"]);
        assert_eq!(taken(Some(release)), slot_of(7, &["hi"], false));
        // The late rendition is still running, so its next fragment is worth a wait.
        deliver(&mut live, 8, "hi", late);
        assert!(live.release(late).is_none());
        deliver(&mut live, 8, "lo", late);
        assert_eq!(taken(live.release(late)), slot_of(8, &["hi", "lo"], false));
        // A rendition that stopped delays two slots and no more. Each wait is longer than a
        // slot, so one that is only late catches up.
        let mut now = late;
        for sequence in 9..11 {
            deliver(&mut live, sequence, "hi", now);
            assert!(live.release(now + Duration::from_secs(2)).is_none());
            now += Duration::from_millis(2_500);
            assert_eq!(taken(live.release(now)), slot_of(sequence, &["hi"], false));
        }
        live.announce(11, "hi", span(11)).unwrap();
        assert!(live.lacks(&key(11, "hi")));
        live.ready(key(11, "hi"), ready("d"), now);
        assert!(!live.lacks(&key(11, "hi")) && !live.lacks(&key(10, "hi")));
        assert_eq!(taken(live.release(now)), slot_of(11, &["hi"], false));
        // It returns at 14. Nothing waits for the numbers that it skipped.
        deliver(&mut live, 14, "lo", now);
        for sequence in 12..15 {
            deliver(&mut live, sequence, "hi", now);
        }
        assert_eq!(taken(live.release(now)), slot_of(12, &["hi"], false));
        assert_eq!(taken(live.release(now)), slot_of(13, &["hi"], false));
        assert_eq!(taken(live.release(now)), slot_of(14, &["hi", "lo"], false));
    }

    /// Let `hi` arrive with every slot of two seconds and `lo` only `delay` later, and release
    /// what is due. Returns the slots with `lo`, the time of the last release and the dropped
    /// renditions.
    fn play(slots: u64, delay: impl Fn(u64) -> Option<Duration>) -> (Vec<u64>, Duration, usize) {
        let begin = Instant::now();
        let step = Duration::from_micros(STEP);
        let mut live = assembler(6, Some((0, STEP)));
        let mut shown = Vec::new();
        let (mut last, mut dropped) = (Duration::ZERO, 0);
        let mut listed = 0;
        let mut now = Duration::ZERO;
        while live.next.unwrap().0 <= slots {
            while listed < slots && step * u32::try_from(listed).unwrap() <= now {
                listed += 1;
                live.announce(listed, "lo", span(listed)).unwrap();
                deliver(&mut live, listed, "hi", begin + now);
            }
            for sequence in 1..=listed {
                let since = step * u32::try_from(sequence - 1).unwrap();
                if live.lacks(&key(sequence, "lo"))
                    && delay(sequence).is_some_and(|delay| since + delay <= now)
                {
                    live.ready(key(sequence, "lo"), ready("late"), begin + now);
                }
            }
            assert_eq!(live.catch_up(), 0, "playback fell behind");
            while let Some(slot) = live.release(begin + now) {
                assert!(slot.parts.contains_key("hi") && !slot.reset);
                if slot.parts.contains_key("lo") {
                    shown.push(slot.sequence);
                }
                dropped += slot.dropped.len();
                last = now;
            }
            now += Duration::from_millis(50);
        }
        (shown, last, dropped)
    }

    #[test]
    fn a_rendition_that_never_arrives_does_not_slow_the_others_down() {
        // The link carries `hi` alone. Fifty slots arrive within 98 seconds.
        let (shown, last, dropped) = play(50, |_| None);
        assert_eq!((shown.len(), dropped), (0, 1));
        assert!(last < Duration::from_secs(98 + 12), "{last:?}");
        // Constant lateness costs a few slots, and then the wait has paid off.
        for late in [1_500, 3_000, 5_000] {
            let (shown, _, dropped) = play(50, |_| Some(Duration::from_millis(late)));
            assert!(shown.len() >= 47, "{late} ms: {shown:?}");
            assert_eq!((shown.last(), dropped), (Some(&50), 0));
        }
        // It returns by itself when the link recovers.
        let (shown, _, dropped) = play(80, |sequence| {
            (sequence > 30).then_some(Duration::from_secs(1))
        });
        assert_eq!((shown.last(), dropped), (Some(&80), 1));
        assert!(shown.len() >= 80 - 30 - 33, "{shown:?}");
    }

    #[test]
    fn nothing_is_dropped_while_no_rendition_arrives() {
        let now = Instant::now();
        let mut live = assembler(6, Some((0, STEP)));
        for sequence in 1..=20 {
            live.announce(sequence, "v", span(sequence)).unwrap();
        }
        live.ready(key(20, "v"), ready("late"), now);
        let mut at = now;
        while live.next.unwrap().0 < 6 {
            at = live.deadline().unwrap();
            let slot = live.release(at).unwrap();
            assert!(slot.parts.is_empty() && slot.dropped.is_empty());
        }
        assert!(live.lacks(&key(6, "v")) && live.release(at).is_none());
    }

    #[test]
    fn missing_sequences_become_gaps_or_restart_the_window() {
        let now = Instant::now();
        let mut live = assembler(4, Some((1, 2 * STEP)));
        assert!(live.wants(2) && !live.wants(1));
        live.announce(4, "v", (0, STEP)).unwrap();
        assert!(live.announce(4, "w", span(4)).is_err());
        let mut live = assembler(4, Some((1, 2 * STEP)));
        deliver(&mut live, 4, "v", now);
        assert!(live.release(now).is_none());
        // One wait covers both missing slots.
        let late = live.deadline().unwrap();
        assert_eq!(taken(live.release(late)), slot_of(2, &[], false));
        assert_eq!(taken(live.release(late)), slot_of(3, &[], false));
        assert_eq!(taken(live.release(late)), slot_of(4, &["v"], false));
        // Too many missing slots are not worth listing.
        deliver(&mut live, 20, "v", late);
        assert_eq!(live.catch_up(), 12);
        assert_eq!(live.catch_up(), 0);
        assert!(live.release(late).is_none());
        let late = live.deadline().unwrap();
        assert_eq!(taken(live.release(late)), slot_of(20, &["v"], true));
        // A jump in time is not stretched into one long gap.
        live.announce(22, "v", (900 * STEP, 901 * STEP)).unwrap();
        live.ready(key(22, "v"), ready("e"), late);
        let late = live.deadline().unwrap();
        assert_eq!(taken(live.release(late)), slot_of(22, &["v"], true));
    }

    fn slot(sequence: u64, ids: &[&str]) -> Release {
        let (start, end) = span(sequence);
        Release {
            sequence,
            start,
            end,
            parts: ids
                .iter()
                .map(|id| ((*id).to_owned(), ready(&format!("{id}-{sequence}"))))
                .collect(),
            expected: Vec::new(),
            dropped: Vec::new(),
            reset: false,
        }
    }

    #[test]
    fn the_longest_window_of_every_rendition_fits_into_the_state_file() {
        let key = KeyPair::try_from_seed(vec![3; 32], Algorithm::Ed25519).unwrap();
        let media = (0..MAX_RENDITIONS).map(|id| {
            let digest = blake3::hash(&id.to_le_bytes());
            let media = hls::Media {
                uri: format!("media-{digest}-{}-{digest}.m4s", u64::MAX),
                init: format!("init-{digest}-{digest}.mp4"),
                bytes: 1,
                clock_micros: Some(1),
                independent: true,
            };
            (format!("rendition-{id}"), media)
        });
        let slot = Slot {
            sequence: 1,
            start: 0,
            end: STEP,
            discontinuity: false,
            media: media.collect(),
        };
        let state = State {
            publisher: key.public_key().clone(),
            stream: TaikaiStreamBindingV1::new(HashOf::from_untyped_unchecked(Hash::new(b"a"))),
            renditions: BTreeMap::new(),
            // Files stay for up to four windows, and a window has at most 300 slots.
            slots: vec![slot; 4 * 300],
            discontinuities: 0,
            target_secs: 1,
            expired: Vec::new(),
        };
        let bytes = norito::encode_canonical(&state).unwrap();
        assert!(bytes.len() * 2 < MAX_STATE_BYTES, "{}", bytes.len());
        let read: State = norito::decode_canonical(&bytes).unwrap();
        assert!(read.slots == state.slots);
    }

    fn files(path: &Path, prefix: &str) -> usize {
        fs::read_dir(path)
            .unwrap()
            .filter(|entry| {
                let name = entry.as_ref().unwrap().file_name();
                name.to_str().unwrap().starts_with(prefix)
            })
            .count()
    }

    #[test]
    fn the_directory_stays_bounded_and_resumes_the_same_window() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap().join("live");
        let key = KeyPair::try_from_seed(vec![3; 32], Algorithm::Ed25519).unwrap();
        let stream = TaikaiStreamBindingV1::new(HashOf::from_untyped_unchecked(Hash::new(b"a")));
        let open = |stream| LiveDirectory::open(&path, key.public_key(), stream, 3);
        let mut live = open(stream).unwrap();
        assert_eq!(live.last(), None);
        assert!(open(stream).is_err(), "a second viewer needs the lock");
        for sequence in 0..20 {
            let ids: &[&str] = if sequence < 5 { &["hi", "lo"] } else { &["hi"] };
            live.append(slot(sequence, ids)).unwrap();
            // As if every slot had come in its own time.
            for added in &mut live.added {
                *added -= Duration::from_secs(2);
            }
        }
        // Six old slots, the new one and one slot that waits for deletion.
        assert_eq!(files(&path, "media-"), 8);
        // The rendition that ended keeps a playlist of gaps for players that still ask for it.
        assert_eq!((files(&path, "init-"), files(&path, "track-")), (1, 2));
        let ended = fs::read_to_string(path.join(hls::track_uri("lo"))).unwrap();
        assert_eq!(ended.matches("#EXT-X-GAP").count(), 3);
        let list = || fs::read_to_string(path.join(hls::track_uri("hi"))).unwrap();
        assert!(list().contains("#EXT-X-MEDIA-SEQUENCE:17\n"));
        assert_eq!(list().matches("#EXTINF:").count(), 3);

        // Lose the newest file, as after a crash between the state and the media.
        let newest = live.state.slots.last().unwrap().media["hi"].uri.clone();
        drop(live);
        fs::write(path.join(&newest), b"torn").unwrap();
        fs::write(path.join(".taikai-live-left"), b"over").unwrap();
        let mut live = open(stream).unwrap();
        assert_eq!(live.last(), Some((18, 19 * STEP)));
        assert_eq!(live.seen(), BTreeMap::from([("hi".to_owned(), 18)]));
        assert!(!path.join(&newest).exists() && files(&path, STAGED) == 0);
        live.append(slot(19, &["hi"])).unwrap();
        assert!(list().contains("#EXT-X-MEDIA-SEQUENCE:17\n"));
        // Many slots at once do not remove what a player was just told to fetch.
        let burst = list();
        for sequence in 20..25 {
            live.append(slot(sequence, &["hi"])).unwrap();
        }
        let mut listed = burst.lines().filter(|line| line.ends_with(".m4s"));
        assert!(listed.all(|name| path.join(name).exists()));
        for sequence in 25..40 {
            live.append(slot(sequence, &["hi"])).unwrap();
        }
        assert!(
            files(&path, "media-") <= 3 * 4 + 2,
            "the directory stays bounded"
        );
        // A window that starts again keeps a rising discontinuity number, and players can
        // finish the previous one.
        let old = list();
        assert!(live.append(slot(60, &["hi"])).unwrap().discontinuity);
        assert!(list().contains("#EXT-X-MEDIA-SEQUENCE:60\n#EXT-X-DISCONTINUITY\n"));
        live.append(slot(61, &["hi"])).unwrap();
        let mut listed = old.lines().filter(|line| line.ends_with(".m4s"));
        assert!(listed.all(|name| path.join(name).exists()));
        for sequence in 62..76 {
            live.append(slot(sequence, &["hi"])).unwrap();
        }
        assert!(list().contains("#EXT-X-DISCONTINUITY-SEQUENCE:1\n"));
        live.finish().unwrap();
        assert!(list().ends_with("#EXT-X-ENDLIST\n"));
        drop(live);

        let other = TaikaiStreamBindingV1::new(HashOf::from_untyped_unchecked(Hash::new(b"b")));
        assert!(open(other).is_err());
        let foreign = temp.path().canonicalize().unwrap().join("foreign");
        fs::create_dir(&foreign).unwrap();
        fs::write(foreign.join("master.m3u8"), b"recording").unwrap();
        assert!(LiveDirectory::open(&foreign, key.public_key(), stream, 3).is_err());
        assert_eq!(fs::read(foreign.join("master.m3u8")).unwrap(), b"recording");
    }
}
