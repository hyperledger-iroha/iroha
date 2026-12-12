//! Observer-process evidence for a signed RS16 acquisition held one row below threshold.
use super::{rs16_hold, rs16_row_source, transport_evidence};
use eyre::{Result, ensure, eyre};
use iroha_core::sumeragi::certified_chain::CertifiedBlock;
use iroha_model_base::peer::PeerId;
use iroha_test_network::{Network, NetworkPeer};
use norito::json::Value;
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};
use tokio::runtime::Runtime;

pub(super) struct Receiver<'a> {
    network: &'a Network,
    observer: &'a NetworkPeer,
    run: usize,
    expected: transport_evidence::Expected,
    sender: String,
    prefix: BTreeSet<usize>,
    withheld: usize,
}

#[derive(Default)]
struct Progress {
    acquisition: Option<u64>,
    indices: BTreeSet<usize>,
    custody: bool,
    applied: bool,
}

pub(super) struct Held {
    pub(super) acquisition: u64,
    indices: BTreeSet<usize>,
    prefix_len: usize,
    prefix_hash: blake3::Hash,
}

/// Identity of a single live daemon, even when another fixture peer is offline.
pub(super) fn process_run(
    network: &Network,
    peer: &NetworkPeer,
    rt: &Runtime,
) -> Result<(u32, usize)> {
    let pid = rt
        .block_on(peer.process_id())
        .ok_or_else(|| eyre!("observer is not running"))?;
    let (run, _) = rs16_hold::current_log_source(network, peer)?;
    ensure!(
        rt.block_on(peer.process_id()) == Some(pid),
        "observer process changed while resolving its log run"
    );
    Ok((pid, run))
}

impl<'a> Receiver<'a> {
    pub(super) fn new(
        network: &'a Network,
        observer: &'a NetworkPeer,
        original: (u32, usize),
        certified: &CertifiedBlock,
        rows: &rs16_row_source::Rows,
        sender: &PeerId,
    ) -> Result<Self> {
        let roster =
            rs16_hold::TransportRoster::from_peers(network.all_peers().map(NetworkPeer::id))?;
        let expected =
            rs16_hold::expected_transport(&roster, &observer.id(), original.0, certified)?;
        let withheld_index = usize::try_from(rows.final_index())?;
        let prefix = rows
            .prefix_indices()
            .into_iter()
            .map(usize::try_from)
            .collect::<Result<BTreeSet<_>, _>>()?;
        let total = expected
            .width
            .checked_mul(expected.stripes)
            .ok_or_else(|| eyre!("row count overflow"))?;
        ensure!(
            original.0 != 0
                && original.1 > 0
                && !expected.local_is_author
                && expected.k > 0
                && expected.k < expected.width
                && withheld_index < total,
            "invalid observer, withheld coordinate or certified geometry"
        );
        let sender = hex::encode(iroha_core::sumeragi::schedule::consensus_key(sender)?.as_bytes());
        ensure!(
            sender != expected.local && expected.peers.contains(&sender),
            "row source must be another member of the test network"
        );
        Ok(Self {
            network,
            observer,
            run: original.1,
            expected,
            sender,
            prefix,
            withheld: withheld_index,
        })
    }

    fn log(&self, rt: &Runtime, deadline: Instant) -> Result<Vec<u8>> {
        ensure!(
            Instant::now() < deadline,
            "observer evidence deadline elapsed"
        );
        ensure!(
            rt.block_on(self.observer.process_id()) == Some(self.expected.process_id),
            "observer PID changed during acquisition"
        );
        let (run, log) = rs16_hold::current_transport_log(self.network, self.observer)?;
        ensure!(
            run == self.run,
            "observer log run changed during acquisition"
        );
        Ok(log)
    }

    pub(super) fn held_now(&self, rt: &Runtime, deadline: Instant) -> Result<Option<Held>> {
        let log = self.log(rt, deadline)?;
        let progress = observe(&log, &self.expected, &self.sender)?;
        Ok(
            held_acquisition(&progress, &self.expected, &self.prefix, self.withheld)?.map(
                |acquisition| Held {
                    acquisition,
                    indices: progress.indices,
                    prefix_len: log.len(),
                    prefix_hash: blake3::hash(&log),
                },
            ),
        )
    }

    pub(super) fn still_held(&self, rt: &Runtime, held: &Held, deadline: Instant) -> Result<()> {
        let log = self.log(rt, deadline)?;
        held.check_prefix(&log)?;
        let progress = observe(&log, &self.expected, &self.sender)?;
        ensure!(
            held_acquisition(&progress, &self.expected, &self.prefix, self.withheld)?
                == Some(held.acquisition)
                && progress.indices == held.indices,
            "observer did not retain the original partial acquisition"
        );
        Ok(())
    }

    pub(super) fn recovered(&self, rt: &Runtime, held: &Held, deadline: Instant) -> Result<()> {
        loop {
            let log = self.log(rt, deadline)?;
            held.check_prefix(&log)?;
            let progress = observe(&log, &self.expected, &self.sender)?;
            if progress.applied {
                let verified = transport_evidence::verify(&log, &self.expected)?;
                ensure!(
                    held.released_only(&progress, self.withheld)
                        && verified.admitted_rows == progress.indices.len(),
                    "recovery must complete the same acquisition with exactly the released row"
                );
                // Keep the signed expectation independent of the observed audit lines.
                // The byte offset binds each admission to the checked pre-release prefix.
                let expected = &self.expected;
                eprintln!(
                    "RS16_DA_EXPECTED instance={} height={} block={} result={} digest={} payload={} bytes={} pid={} run={} acquisition={} k={} width={} stripes={} sender={} held_log_bytes={} release={}",
                    expected.instance,
                    expected.height,
                    expected.block,
                    expected.result,
                    expected.availability,
                    expected.payload,
                    expected.bytes,
                    expected.process_id,
                    self.run,
                    held.acquisition,
                    expected.k,
                    expected.width,
                    expected.stripes,
                    self.sender,
                    held.prefix_len,
                    self.withheld,
                );
                for entry in verified.audit_lines {
                    eprintln!("RS16_DA_AUDIT {} {}", entry.offset, entry.line.trim_end());
                }
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Held {
    fn released_only(&self, progress: &Progress, withheld: usize) -> bool {
        progress.acquisition == Some(self.acquisition)
            && progress.indices.len() == self.indices.len() + 1
            && self.indices.is_subset(&progress.indices)
            && progress.indices.contains(&withheld)
    }

    fn check_prefix(&self, log: &[u8]) -> Result<()> {
        ensure!(
            log.get(..self.prefix_len)
                .is_some_and(|prefix| blake3::hash(prefix) == self.prefix_hash),
            "original observer log prefix changed after the hold"
        );
        Ok(())
    }
}

fn observe(log: &[u8], expected: &transport_evidence::Expected, sender: &str) -> Result<Progress> {
    let mut progress = Progress::default();
    for line in std::str::from_utf8(log)?.lines().filter(|line| {
        line.contains("sumeragi payload row admitted")
            || line.contains("sumeragi payload custody verified")
            || line.contains("sumeragi block applied")
    }) {
        let event: Value = norito::json::from_str(line)?;
        let fields = event
            .get("fields")
            .ok_or_else(|| eyre!("observer audit fields missing"))?;
        let text = |key| fields.get(key).and_then(Value::as_str);
        let number = |key| fields.get(key).and_then(Value::as_u64);
        if text("instance") != Some(expected.instance.as_str())
            || number("height") != Some(expected.height)
            || text("block") != Some(expected.block.as_str())
        {
            continue;
        }
        ensure!(
            number("process_id") == Some(u64::from(expected.process_id)),
            "wrong observer PID in target block audit"
        );
        match text("message") {
            Some("sumeragi payload row admitted") => {
                ensure!(
                    text("availability_digest") == Some(expected.availability.as_str())
                        && text("from") == Some(sender),
                    "target row sender or signed table changed"
                );
                let id = number("acquisition")
                    .filter(|id| *id != 0)
                    .ok_or_else(|| eyre!("missing acquisition identity"))?;
                let index = usize::try_from(
                    number("index").ok_or_else(|| eyre!("missing admitted row coordinate"))?,
                )?;
                ensure!(
                    *progress.acquisition.get_or_insert(id) == id
                        && index / expected.width < expected.stripes
                        && progress.indices.insert(index),
                    "replaced acquisition or duplicate/out-of-range admitted row"
                );
            }
            Some("sumeragi payload custody verified") => progress.custody = true,
            Some("sumeragi block applied") => progress.applied = true,
            _ => (),
        }
    }
    Ok(progress)
}

fn held_acquisition(
    progress: &Progress,
    expected: &transport_evidence::Expected,
    prefix: &BTreeSet<usize>,
    withheld: usize,
) -> Result<Option<u64>> {
    ensure!(
        !progress.custody && !progress.applied && !progress.indices.contains(&withheld),
        "observer obtained the withheld row, custody or application before release"
    );
    ensure!(
        progress.indices.is_subset(prefix),
        "observer admitted a coordinate absent from the withheld prefix"
    );
    let mut ready = progress.indices == *prefix;
    for stripe in 0..expected.stripes {
        let count = progress
            .indices
            .range(stripe * expected.width..(stripe + 1) * expected.width)
            .count();
        if stripe == withheld / expected.width {
            ensure!(
                count < expected.k,
                "another row completed the held stripe before release"
            );
            ready &= count + 1 == expected.k;
        } else {
            ensure!(count <= expected.k, "nonheld stripe received an extra row");
            ready &= count == expected.k;
        }
    }
    Ok(if ready { progress.acquisition } else { None })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expected() -> transport_evidence::Expected {
        transport_evidence::Expected {
            process_id: 11,
            instance: "global".into(),
            height: 2,
            block: "b".into(),
            result: "result".into(),
            availability: "digest".into(),
            payload: "payload".into(),
            bytes: 12,
            epoch: 1,
            context: "ctx".into(),
            proposer: 0,
            local_is_author: false,
            local: "observer".into(),
            peers: std::sync::Arc::new(["sender".into()].into()),
            k: 2,
            width: 3,
            stripes: 2,
        }
    }

    fn row(index: usize) -> String {
        format!(
            r#"{{"fields":{{"message":"sumeragi payload row admitted","instance":"global","height":2,"block":"b","process_id":11,"availability_digest":"digest","from":"sender","acquisition":7,"index":{index}}}}}"#
        ) + "\n"
    }

    #[test]
    fn threshold_counts_each_stripe_and_requires_the_designated_missing_coordinate() {
        let e = expected();
        let inspect = |indices: &[usize]| {
            let log: String = indices.iter().map(|&i| row(i)).collect();
            held_acquisition(
                &observe(log.as_bytes(), &e, "sender")?,
                &e,
                &[0, 3, 4].into(),
                2,
            )
        };
        assert_eq!(inspect(&[0, 3, 4]).unwrap(), Some(7));
        assert!(inspect(&[3, 4, 5]).is_err());
        assert!(inspect(&[0, 3, 5]).is_err()); // Correct counts, substituted coordinate.
        assert!(inspect(&[0, 3, 4, 5]).is_err()); // Extra row on the complete stripe.
        assert_eq!(inspect(&[0, 3]).unwrap(), None);
        assert!(inspect(&[0, 1, 3, 4]).is_err());
        assert!(inspect(&[0, 2, 3, 4]).is_err());
        assert!(inspect(&[0, 0, 3, 4]).is_err());
        assert!(inspect(&[0, 6]).is_err());
    }

    #[test]
    fn release_adds_only_the_withheld_row_to_the_original_run_and_acquisition() {
        let before = format!("{}{}{}", row(0), row(3), row(4));
        let held = Held {
            acquisition: 7,
            indices: [0, 3, 4].into(),
            prefix_len: before.len(),
            prefix_hash: blake3::hash(before.as_bytes()),
        };
        let after = before.clone() + &row(2);
        let e = expected();
        held.check_prefix(after.as_bytes()).unwrap();
        assert!(held.released_only(&observe(after.as_bytes(), &e, "sender").unwrap(), 2));
        assert!(!held.released_only(
            &observe((before.clone() + &row(1)).as_bytes(), &e, "sender").unwrap(),
            2
        ));
        assert!(!held.released_only(
            &observe((after.clone() + &row(5)).as_bytes(), &e, "sender").unwrap(),
            2
        ));
        let substituted = after.replace(r#""acquisition":7"#, r#""acquisition":8"#);
        assert!(!held.released_only(&observe(substituted.as_bytes(), &e, "sender").unwrap(), 2));
        assert!(held.check_prefix(substituted.as_bytes()).is_err());
        assert!(held.check_prefix(row(2).as_bytes()).is_err());
    }

    #[test]
    fn wrong_source_or_prior_completion_cannot_qualify_a_hold() {
        let e = expected();
        let start = row(0);
        let next = row(3);
        for substitute in [
            next.replace(r#""acquisition":7"#, r#""acquisition":9"#),
            next.replace(r#""process_id":11"#, r#""process_id":13"#),
            next.replace(
                r#""availability_digest":"digest""#,
                r#""availability_digest":"other""#,
            ),
            next.replace(r#""from":"sender""#, r#""from":"other""#),
        ] {
            assert!(observe(format!("{start}{substitute}").as_bytes(), &e, "sender").is_err());
        }
        for phase in [
            "sumeragi payload custody verified",
            "sumeragi block applied",
        ] {
            let log = format!("{}{}{}", row(0), row(3), row(4))
                + &row(0).replace("sumeragi payload row admitted", phase);
            assert!(
                held_acquisition(
                    &observe(log.as_bytes(), &e, "sender").unwrap(),
                    &e,
                    &[0, 3, 4].into(),
                    2
                )
                .is_err()
            );
        }
    }
}
