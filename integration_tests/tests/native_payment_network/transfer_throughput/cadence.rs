//! Fixed-height paid-transfer qualification. Proofs authorize decisions, counts and the
//! creation time that each leader signed. Certification and application times come from a
//! single boot's post-barrier CommitQC and application audit lines. A proof download time
//! measures neither.
//!
//! The gate has no allowance. Over the judged heights the signed creation times step by
//! exactly the cadence, and every validator certifies and applies a height within one cadence
//! of its signed creation time. Intervals between the records of one validator carry its
//! scheduling noise in both directions, so they are printed and not judged.
//!
//! Leaders and audit lines read the system clock of the one machine that runs every validator,
//! so no offset between hosts enters the comparison. A leader signs a time only once that
//! clock has reached it, and a line is stamped after the event it records. A record from before
//! the signed time therefore means that the clock was set back, and it fails. A setback shorter
//! than the lag of a height goes unnoticed and shortens that one lag.

use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufRead, BufReader},
    time::Duration,
};

use eyre::{Result, WrapErr as _, ensure, eyre};
use iroha_data_model::sumeragi_finality::{
    MAX_FINALITY_BLOCK_BYTES, SumeragiFinalityProof, VerifiedSumeragiBlock,
};
use iroha_sumeragi::message::Qc;
use iroha_test_network::Network;
use norito::json::Value;

use super::ONE_SECOND;

/// The cold limit and seven doubling steps at a 500 ms hint, capped at 20,000.
/// This is a sizing model. The node still makes every actual packing decision.
const RAMP: [usize; 8] = [250, 500, 1000, 2000, 4000, 8000, 16000, SLOTS];
/// Each validator learns from follower executions but updates its own cap when proposing.
/// Budget a whole rotation per step. Never move this boundary after seeing results.
pub(super) const WARMUP: usize = RAMP.len() * 4;
/// Judge this many consecutive successors, including the step from the last warmup height.
pub(super) const HEIGHTS: usize = 100;
/// Both the signed step and the latest certification and application of a height.
const CADENCE: Duration = Duration::from_millis(ONE_SECOND.cadence_ms);
/// The logger cuts a record's time to microseconds, so the event can be this much later.
const LOG_UNIT: Duration = Duration::from_micros(1);
/// Offer one full signed block per second throughout the run.
const SLOTS: usize = ONE_SECOND.inputs.get() as usize;
/// Four leaders' independent growth deficits, plus a leased block,
/// one second of new arrivals and one extra second of scheduling slack.
#[allow(clippy::cast_possible_wrap)] // 493,000 fits.
pub(super) const QUEUE_CAPACITY: i64 = {
    let mut queued = 3 * SLOTS;
    let mut i = 0;
    while i < RAMP.len() {
        queued += 4 * (SLOTS - RAMP[i]);
        i += 1;
    }
    queued as i64
};
/// The measured retained charge is 7,768 bytes (2,048 + 8 × 715). Budget 8 KiB each.
pub(super) const QUEUE_BYTES: i64 = QUEUE_CAPACITY * 8 * 1024;
/// The measured 33,443,728-byte executed wire nearly fills the 32 MiB protocol bound.
/// Allow 1 MiB beyond that bound for outer framing, header and four voters.
/// Enforce 25% headroom against the actual complete canonical response at each full height.
const RESPONSE_BUDGET: usize = MAX_FINALITY_BLOCK_BYTES + 1024 * 1024;
/// Only the full-size network overrides the test harness's 16 MiB HTTP limit.
pub(super) const RESPONSE_LIMIT: usize = RESPONSE_BUDGET + RESPONSE_BUDGET.div_ceil(4);

/// One authenticated decision. Keep no block or certificate buffers across heights.
pub(super) struct Decision {
    /// Authenticated consensus instance.
    instance: String,
    /// Contiguous verifier position.
    height: u64,
    /// Certified view, which need not be the block's origin view.
    view: u64,
    /// Complete native header hash.
    block: String,
    /// Certified execution result.
    result: String,
    /// Creation time in the header that the leader signed, a whole number of milliseconds.
    created: Duration,
    /// Original signed offers with successful execution and verified fee burn.
    paid: usize,
    /// False if the observation deadline interrupted the count.
    scan_complete: bool,
    /// Canonical HTTP body including the committee and framing.
    pub(super) response_bytes: usize,
}

impl Decision {
    /// Project the certificate only after the SDK authenticated the exact proof.
    pub(super) fn capture(
        proof: &SumeragiFinalityProof,
        verified: &VerifiedSumeragiBlock,
        paid: usize,
        scan_complete: bool,
    ) -> Result<Self> {
        let bytes = verified
            .block()
            .commit_certificate()
            .ok_or_else(|| {
                eyre!(
                    "missing authenticated CommitQC at height {}",
                    verified.height()
                )
            })?
            .commit_qc();
        let qc: Qc = norito::decode_canonical_for_admission(
            bytes,
            norito::canonical_decode_limits(bytes.len()),
        )
        .map_err(|err| {
            eyre!(
                "reading verified CommitQC at height {}: {err:?}",
                verified.height()
            )
        })?;
        ensure!(
            qc.height == verified.height()
                && qc.height == proof.height()
                && qc.block_hash == verified.core_hash()
                && qc.result == verified.result(),
            "mismatched authenticated decision at height {}",
            verified.height()
        );
        // Same counting pass as Torii native_projection_response::encode_canonical.
        // The SDK accepts only the canonical singleton frame and owns its raw HTTP body.
        let response_bytes = norito::canonical_frame_len(proof)?;
        Ok(Self {
            instance: qc.instance.to_string(),
            height: qc.height,
            view: qc.view,
            block: qc.block_hash.to_string(),
            result: qc.result.to_string(),
            created: verified.block().header().creation_time(),
            paid,
            scan_complete,
            response_bytes,
        })
    }
}

/// Validator-local times for exactly one authenticated decision.
#[derive(Default, Clone, Copy)]
struct Times {
    /// First release of CommitQC through the persistence barrier to the executor.
    queued: Option<Duration>,
    /// Completion of publication on the same validator.
    applied: Option<Duration>,
}

/// Validate the UTC timestamp emitted by the JSON tracing subscriber. Count Gregorian
/// days so midnight, month and year boundaries do not reset the interval clock.
fn utc(text: &str) -> Result<Duration> {
    let stamp = text
        .strip_suffix('Z')
        .ok_or_else(|| eyre!("expected UTC audit time"))?;
    let (whole, fraction) = stamp.split_once('.').unwrap_or((stamp, "0"));
    ensure!(
        whole.len() == 19
            && whole.is_ascii()
            && &whole[4..5] == "-"
            && &whole[7..8] == "-"
            && &whole[10..11] == "T"
            && &whole[13..14] == ":"
            && &whole[16..17] == ":"
            && (1..=9).contains(&fraction.len())
            && fraction.bytes().all(|b| b.is_ascii_digit()),
        "invalid UTC audit timestamp {text}"
    );
    let number = |s: &str| -> Result<u64> {
        ensure!(
            s.bytes().all(|b| b.is_ascii_digit()),
            "invalid UTC component"
        );
        Ok(s.parse()?)
    };
    let year = number(&whole[..4])?;
    let month = usize::try_from(number(&whole[5..7])?)?;
    let day = number(&whole[8..10])?;
    let hour = number(&whole[11..13])?;
    let minute = number(&whole[14..16])?;
    let second = number(&whole[17..])?;
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let months = [
        31,
        28 + u64::from(leap),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    ensure!(
        year != 0
            && (1..=12).contains(&month)
            && (1..=months[month - 1]).contains(&day)
            && hour < 24
            && minute < 60
            && second < 60,
        "invalid UTC audit timestamp {text}"
    );
    let y = year - 1;
    // Signed header times count from 1970-01-01, which is 719,162 days after 0001-01-01.
    let days =
        (y * 365 + y / 4 - y / 100 + y / 400 + months[..month - 1].iter().sum::<u64>() + day - 1)
            .checked_sub(719_162)
            .ok_or_else(|| eyre!("audit timestamp before 1970: {text}"))?;
    let nanos = fraction.parse::<u32>()? * 10u32.pow(9 - u32::try_from(fraction.len())?);
    Ok(Duration::new(
        days * 86400 + hour * 3600 + minute * 60 + second,
        nanos,
    ))
}

/// The mailbox logs frames and their entry counts. Separate data space events count
/// attempts, including intentional suppression. Neither metric counts unique transfers.
#[derive(Default)]
struct Gossip {
    /// Observed plane-tagged debug traffic, to distinguish quiet logs from missing coverage.
    observed: bool,
    /// Frames refused by the mailbox.
    frames: u64,
    /// Entries in those frames, including retries.
    entries: u64,
    /// Data space drop events per logged reason.
    reasons: BTreeMap<String, usize>,
}

/// Read only relevant records from one peer's JSON log. Other instances have independent heights.
fn read_audit(reader: impl BufRead, decisions: &[Decision]) -> Result<(Vec<Times>, Gossip)> {
    let mut times = vec![Times::default(); decisions.len()];
    let mut gossip = Gossip::default();
    for line in reader.lines() {
        let line = line?;
        if !line.contains("sumeragi certified block queued")
            && !line.contains("sumeragi block applied")
            && !line.contains("dropping gossip")
            && !line.contains("transaction gossip drop recorded for dataspace")
            && (gossip.observed || !line.contains("transaction gossip sent metric recorded"))
        {
            continue;
        }
        let event: Value = norito::json::from_str(&line)?;
        let fields = event
            .get("fields")
            .ok_or_else(|| eyre!("missing event fields"))?;
        let field = |key: &str| fields.get(key).and_then(Value::as_str);
        let count = |key: &str| {
            fields
                .get(key)
                .and_then(Value::as_u64)
                .ok_or_else(|| eyre!("missing or invalid {key} in validator audit"))
        };
        let Some(name) = field("message") else {
            continue;
        };
        let target = event.get("target").and_then(Value::as_str);
        let applied = match (target, name) {
            (Some("iroha_core::gossiper"), "transaction gossip sent metric recorded") => {
                gossip.observed = true;
                continue;
            }
            (
                Some("iroha_core::gossiper"),
                "transaction gossiper queue full; dropping gossip"
                | "transaction gossiper channel closed; dropping gossip",
            ) => {
                gossip.observed = true;
                gossip.frames += 1;
                gossip.entries = gossip
                    .entries
                    .checked_add(count("txs")?)
                    .ok_or_else(|| eyre!("gossip entry count overflow"))?;
                continue;
            }
            (Some("iroha_core::gossiper"), "transaction gossip drop recorded for dataspace") => {
                gossip.observed = true;
                let reason = field("reason").ok_or_else(|| eyre!("missing gossip drop reason"))?;
                *gossip.reasons.entry(reason.to_owned()).or_default() += 1;
                continue;
            }
            (Some("iroha_core::sumeragi::driver::audit"), "sumeragi certified block queued") => {
                false
            }
            (Some("iroha_core::sumeragi::driver::audit"), "sumeragi block applied") => true,
            _ => continue,
        };
        let height = count("height")?;
        let Some(index) = decisions
            .first()
            .and_then(|first| height.checked_sub(first.height))
            .and_then(|offset| usize::try_from(offset).ok())
        else {
            continue;
        };
        let Some(row) = decisions.get(index) else {
            continue;
        };
        if field("instance") != Some(row.instance.as_str()) {
            continue;
        }
        ensure!(
            height == row.height
                && field("block") == Some(row.block.as_str())
                && field("result") == Some(row.result.as_str())
                && count("view")? == row.view,
            "audit disagrees with authenticated decision at height {height}"
        );
        let at = utc(event
            .get("timestamp")
            .and_then(Value::as_str)
            .ok_or_else(|| eyre!("missing {name} timestamp at height {height}"))?)?;
        let slot = if applied {
            &mut times[index].applied
        } else {
            &mut times[index].queued
        };
        ensure!(
            slot.replace(at).is_none(),
            "duplicate {name} at height {height}"
        );
    }
    Ok((times, gossip))
}

/// Check the exact predeclared interval, never a best subsequence or an average.
/// Index zero is the authenticated setup block, before the first paid offer.
fn check(decisions: &[Decision], times: &[Times]) -> Result<()> {
    let first = decisions
        .first()
        .ok_or_else(|| eyre!("missing setup certificate"))?;
    ensure!(
        first.height == 2 && first.paid == 0,
        "missing setup anchor at height 2"
    );
    for index in 1..=WARMUP + HEIGHTS {
        let height = first.height + u64::try_from(index)?;
        let row = decisions
            .get(index)
            .ok_or_else(|| eyre!("missing authenticated height {height}"))?;
        ensure!(
            row.height == height && row.instance == first.instance,
            "expected successor height {height}, got {}",
            row.height
        );
        ensure!(
            row.scan_complete,
            "height {height}: signed outcome scan incomplete"
        );
        if index <= WARMUP {
            continue;
        }
        ensure!(
            row.paid == SLOTS,
            "height {height}: {} successful paid transfers, expected {SLOTS}",
            row.paid
        );
        ensure!(
            row.response_bytes > 0 && row.response_bytes <= RESPONSE_BUDGET,
            "height {height}: proof response {} bytes lacks 25% headroom under {RESPONSE_LIMIT}",
            row.response_bytes
        );
        let at = |position: usize| -> Result<(Duration, Duration)> {
            let h = decisions[position].height;
            let (Some(queued), Some(applied)) = times
                .get(position)
                .map_or((None, None), |sample| (sample.queued, sample.applied))
            else {
                return Err(eyre!(
                    "missing certified or applied timestamp at height {h}"
                ));
            };
            ensure!(
                queued <= applied,
                "application before certificate at height {h}"
            );
            Ok((queued, applied))
        };
        let (previous, previous_apply) = at(index - 1)?;
        let (queued, applied) = at(index)?;
        ensure!(
            queued > previous && applied > previous_apply,
            "non-increasing validator clock at height {height}"
        );
        let step = row.created.checked_sub(decisions[index - 1].created);
        ensure!(
            step == Some(CADENCE),
            "height {height}: signed creation time steps by {step:?}, expected {CADENCE:?}"
        );
        for (event, time) in [("certified", queued), ("applied", applied)] {
            let after = time
                .checked_sub(row.created)
                .ok_or_else(|| eyre!("height {height}: {event} before its signed creation time"))?;
            ensure!(
                after + LOG_UNIT <= CADENCE,
                "height {height}: {event} {after:?} after its signed creation time, limit {CADENCE:?}"
            );
        }
    }
    Ok(())
}

/// Print the signed step, the lag behind the signed time and the local interval of every
/// matched height, including warmup and drain, even on a failed gate.
fn report_peer(peer: &str, decisions: &[Decision], times: &[Times]) {
    for (index, pair) in times.windows(2).enumerate() {
        let row = &decisions[index + 1];
        let elapsed = |start: Option<Duration>, end: Option<Duration>| {
            start
                .zip(end)
                .and_then(|(a, b)| b.checked_sub(a))
                .map_or_else(|| String::from("unavailable"), |d| d.as_nanos().to_string())
        };
        let certified = elapsed(pair[0].queued, pair[1].queued);
        let applied = elapsed(pair[0].applied, pair[1].applied);
        let created = Some(row.created);
        let signed_step = elapsed(Some(decisions[index].created), created);
        let certified_after = elapsed(created, pair[1].queued);
        let applied_after = elapsed(created, pair[1].applied);
        eprintln!(
            "validator={peer} height={} core_hash={} view={} successful_paid={} scan_complete={} proof_response_bytes={} signed_step_ns={signed_step} certified_after_creation_ns={certified_after} applied_after_creation_ns={applied_after} certified_interval_ns={certified} applied_interval_ns={applied}",
            row.height, row.block, row.view, row.paid, row.scan_complete, row.response_bytes
        );
    }
}

/// Join after the timed work. Never infer a timestamp from a poll, a later height or another peer.
pub(super) fn report(
    network: &Network,
    decisions: &[Decision],
    full_blocks: bool,
    qualify: bool,
) -> Result<()> {
    eprintln!(
        "certified_clock=post_barrier_commit_qc_queued applied_clock=block_applied clock_source=one_machine_utc signed_step_ms={0} certified_and_applied_within_ms={0} tolerance_ms=0",
        CADENCE.as_millis()
    );
    ensure!(network.validators().len() == 4, "expected four validators");
    let mut verdict = Ok(());
    if full_blocks {
        let full = decisions
            .iter()
            .filter(|row| row.scan_complete && row.paid == SLOTS);
        let count = full.clone().count();
        eprintln!(
            "response_limit_bytes={RESPONSE_LIMIT} required_response_headroom_percent=25 authenticated_full_responses={count}"
        );
        if let Some(row) = full.max_by_key(|row| row.response_bytes) {
            eprintln!(
                "largest_full_response_height={} max_full_proof_response_bytes={} response_headroom_bytes={}",
                row.height,
                row.response_bytes,
                RESPONSE_LIMIT.saturating_sub(row.response_bytes)
            );
            if row.response_bytes > RESPONSE_BUDGET {
                let error = eyre!(
                    "height {}: largest proof lacks 25% response headroom",
                    row.height
                );
                eprintln!("response_budget_failure={error}");
                verdict = Err(error);
            }
        }
    }
    for peer in network.validators() {
        let name = peer.mnemonic();
        let result = (|| -> Result<()> {
            let path = peer.latest_stdout_log_path().ok_or_else(|| eyre!("missing validator log"))?;
            let (times, gossip) = read_audit(BufReader::new(File::open(&path)?), decisions)?;
            if gossip.observed {
                eprintln!(
                    "validator={name} boot_gossip_mailbox_dropped_frames={} boot_gossip_mailbox_dropped_entries={} boot_gossip_drop_events_by_reason={:?}",
                    gossip.frames, gossip.entries, gossip.reasons
                );
            } else {
                eprintln!("validator={name} boot_gossip_drop_coverage=unavailable");
            }
            report_peer(name, decisions, &times);
            if qualify {
                check(decisions, &times)?;
            }
            Ok(())
        })().wrap_err_with(|| format!("validator {name}"));
        if let Err(err) = &result {
            eprintln!("validator_audit_failure={err:#}");
            verdict = verdict.and(result);
        }
    }
    verdict
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exactly 100 judged heights and their authenticated predecessors, each certified 900 ms
    /// and applied 980 ms after its signed creation time.
    fn run() -> (Vec<Decision>, Vec<Times>) {
        (0..=WARMUP + HEIGHTS)
            .map(|index| {
                let height = 2 + u64::try_from(index).unwrap();
                let created = Duration::from_secs(height);
                let queued = created + Duration::from_millis(900);
                (
                    Decision {
                        instance: "11".repeat(32),
                        height,
                        view: 1,
                        block: format!("{height:064x}"),
                        result: "33".repeat(32),
                        created,
                        paid: if index <= WARMUP { 0 } else { SLOTS },
                        scan_complete: true,
                        response_bytes: RESPONSE_BUDGET,
                    },
                    Times {
                        queued: Some(queued),
                        applied: Some(queued + Duration::from_millis(80)),
                    },
                )
            })
            .unzip()
    }

    /// The fixed run and its resource limits. A record one logger unit below the cadence after
    /// the signed creation time still passes, one nanosecond more does not, for either record of
    /// any judged height: the event itself can be up to one unit later than its record.
    #[test]
    fn fixed_run_limits_both_records_of_the_first_and_last_height_without_rounding() {
        let (rows, mut times) = run();
        assert_eq!(HEIGHTS, 100);
        assert_eq!(WARMUP, 32);
        assert_eq!(QUEUE_CAPACITY, 493_000);
        assert_eq!(SLOTS, 20_000);
        assert_eq!(RESPONSE_LIMIT, 43_253_760);
        const { assert!(RESPONSE_LIMIT < iroha::client::SUMERAGI_FINALITY_RESPONSE_MAX_BYTES) };
        assert!(
            u64::try_from(RESPONSE_LIMIT).unwrap()
                <= iroha_config::parameters::defaults::torii::TORII_PROXY_MAX_INNER_BODY_BYTES_V1
        );
        check(&rows, &times).unwrap();
        for index in [WARMUP + 1, WARMUP + 50, WARMUP + HEIGHTS] {
            let saved = times[index];
            let limit = rows[index].created + Duration::from_micros(999_999);
            let late = limit + Duration::from_nanos(1);
            let sample = |queued, applied| Times {
                queued: Some(queued),
                applied: Some(applied),
            };
            times[index] = sample(limit, limit);
            check(&rows, &times).unwrap();
            for (event, bad) in [
                ("certified", sample(late, late)),
                ("applied", sample(limit, late)),
            ] {
                times[index] = bad;
                let message = check(&rows, &times).unwrap_err().to_string();
                assert!(message.contains(&format!("height {}: {event}", rows[index].height)));
            }
            times[index] = saved;
        }
        // The last warmup height is not judged, whatever its lag.
        times[WARMUP].applied = Some(rows[WARMUP].created + Duration::from_millis(1_400));
        check(&rows, &times).unwrap();
    }

    /// Judged signed times step by exactly the cadence, also from the last warmup height.
    #[test]
    fn signed_creation_times_step_by_exactly_the_cadence() {
        let (mut rows, times) = run();
        // One early or late signature breaks the step into its height or out of it.
        for (index, reported) in [
            (WARMUP, WARMUP + 1),
            (WARMUP + 50, WARMUP + 50),
            (WARMUP + HEIGHTS, WARMUP + HEIGHTS),
        ] {
            let saved = rows[index].created;
            for shifted in [
                saved + Duration::from_millis(1),
                saved.checked_sub(Duration::from_millis(1)).unwrap(),
            ] {
                rows[index].created = shifted;
                let message = check(&rows, &times).unwrap_err().to_string();
                assert!(message.contains(&format!("height {}: signed", rows[reported].height)));
            }
            rows[index].created = saved;
        }
        // Earlier warmup steps are free.
        rows[WARMUP - 1].created = Duration::ZERO;
        check(&rows, &times).unwrap();
        // A chain that is late once and then regular again never catches up.
        for row in &mut rows[WARMUP + 50..] {
            row.created += Duration::from_millis(3);
        }
        assert!(check(&rows, &times).is_err());
    }

    /// Slow and fast local records of on-time heights pass: their interval is not judged.
    #[test]
    fn local_intervals_are_reported_without_a_verdict() {
        let (rows, mut times) = run();
        for (index, time) in times.iter_mut().enumerate() {
            let lag = Duration::from_millis(if index % 2 == 0 { 990 } else { 400 });
            time.queued = Some(rows[index].created + lag);
            time.applied = time.queued;
        }
        check(&rows, &times).unwrap();
        // A record from before the signed time means that the shared clock was set back.
        let index = WARMUP + 9;
        times[index].queued = rows[index].created.checked_sub(Duration::from_nanos(1));
        let message = check(&rows, &times).unwrap_err().to_string();
        assert!(message.contains("before its signed creation time"));
    }

    /// No missing sample, time reversal, duplicate, underfill or response overrun may pass.
    #[test]
    fn rejects_bad_proof_and_clock_accounting() {
        let (mut rows, mut times) = run();
        let i = WARMUP + 1;
        assert!(check(&rows[..rows.len() - 1], &times).is_err());
        assert!(check(&rows, &times[..times.len() - 1]).is_err());
        rows[i].paid -= 1;
        assert!(
            check(&rows, &times)
                .unwrap_err()
                .to_string()
                .contains("19999 successful")
        );
        rows[i].paid = SLOTS;
        rows[i].scan_complete = false;
        assert!(check(&rows, &times).is_err());
        rows[i].scan_complete = true;
        rows[i].response_bytes += 1;
        assert!(
            check(&rows, &times)
                .unwrap_err()
                .to_string()
                .contains("headroom")
        );
        rows[i].response_bytes -= 1;
        rows[i].height -= 1;
        assert!(check(&rows, &times).is_err());
        rows[i].height += 1;
        let saved = times[i];
        times[i].applied = None;
        assert!(check(&rows, &times).is_err());
        times[i].applied = Some(Duration::ZERO);
        assert!(check(&rows, &times).is_err());
        times[i] = saved;
        times[i].queued = times[i - 1].queued;
        assert!(check(&rows, &times).is_err());
        times[i] = saved;
        times[i - 1].queued = None;
        assert!(check(&rows, &times).is_err());
    }

    /// Validator timestamps span calendar boundaries and malformed dates fail closed.
    #[test]
    fn utc_clock_is_exact_across_midnight() {
        let step = |from: &str, to: &str| utc(to).unwrap().checked_sub(utc(from).unwrap());
        assert_eq!(
            step("2026-12-31T23:59:59Z", "2027-01-01T00:00:00.000000001Z"),
            Some(Duration::from_nanos(1_000_000_001))
        );
        assert_eq!(
            step("2028-02-29T23:59:59.900000Z", "2028-03-01T00:00:00.1Z"),
            Some(Duration::from_millis(200))
        );
        // The same origin as the signed creation time in a block header.
        assert_eq!(utc("1970-01-01T00:00:00Z").unwrap(), Duration::ZERO);
        assert_eq!(
            utc("2027-01-01T00:00:00.98Z").unwrap(),
            Duration::from_millis(1_798_761_600_980)
        );
        assert!(utc("1969-12-31T23:59:59Z").is_err());
        for bad in [
            "",
            "2026-02-29T00:00:00Z",
            "2027-01-01T24:00:00Z",
            "2026-12-31T23:59:59",
            "2026-12-31T23:59:59.0000000011Z",
        ] {
            assert!(utc(bad).is_err());
        }
    }

    /// Audit evidence must name the exact decision and contain unambiguous typed data.
    #[test]
    fn joins_only_the_authenticated_identity_and_counts_gossip_separately() {
        let (rows, _) = run();
        let row = &rows[1];
        let queued = format!(
            r#"{{"timestamp":"2026-01-01T00:00:00.010000Z","target":"iroha_core::sumeragi::driver::audit","fields":{{"message":"sumeragi certified block queued","instance":"{}","height":3,"block":"{}","result":"{}","view":1}}}}"#,
            row.instance, row.block, row.result
        );
        let applied = queued
            .replace("certified block queued", "block applied")
            .replace("010000Z", "090000Z");
        let other = queued.replace(&row.instance, &"44".repeat(32));
        let dropped = r#"{"target":"iroha_core::gossiper","fields":{"message":"transaction gossiper queue full; dropping gossip","txs":37}}"#;
        let reason = r#"{"target":"iroha_core::gossiper","fields":{"message":"transaction gossip drop recorded for dataspace","reason":"suppressed"}}"#;
        let unrelated = queued.replace("driver::audit", "other");
        let input =
            format!("{queued}\n{other}\n{unrelated}\n{dropped}\n{applied}\n{dropped}\n{reason}");
        let (times, gossip) = read_audit(input.as_bytes(), &rows).unwrap();
        assert_eq!(
            times[1]
                .applied
                .unwrap()
                .checked_sub(times[1].queued.unwrap()),
            Some(Duration::from_millis(80))
        );
        assert!(times[0].queued.is_none());
        assert_eq!((gossip.frames, gossip.entries), (2, 74));
        assert_eq!(gossip.reasons["suppressed"], 1);
        for bad in [
            queued.replace(&row.block, &"ff".repeat(32)),
            queued.replace(&row.result, &"aa".repeat(32)),
            queued.replace("\"view\":1", "\"view\":0"),
            queued.replace("\"height\":3", "\"height\":false"),
            format!("{queued}\n{queued}"),
            dropped.replace("37", "-1"),
        ] {
            assert!(read_audit(bad.as_bytes(), &rows).is_err());
        }
    }
}
