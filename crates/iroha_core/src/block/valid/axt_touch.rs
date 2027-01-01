//! The touch manifest of an AXT envelope against the prefixes that its descriptor declares.

use iroha_data_model::nexus::{AxtTouchSpec, TouchManifest};
use ivm_abi::axt::touch_entries_match_prefixes;

/// Why `manifest` leaves the prefixes of `spec`, if it does. A read outside them is reported
/// before a write.
///
/// The author of the envelope chooses both lists, and they hold as many keys as fit in it. So this
/// must not compare every key with every prefix. Every validator reports the same reason.
pub(super) fn outside_descriptor(
    manifest: &TouchManifest,
    spec: &AxtTouchSpec,
) -> Option<&'static str> {
    if !touch_entries_match_prefixes(&manifest.read, &spec.read) {
        Some("touch manifest read entry outside descriptor")
    } else if !touch_entries_match_prefixes(&manifest.write, &spec.write) {
        Some("touch manifest write entry outside descriptor")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_model_base::topology::DataSpaceId;

    /// The rule as block validation first stated it: every key against every prefix.
    fn every_pair(manifest: &TouchManifest, spec: &AxtTouchSpec) -> Option<&'static str> {
        let inside = |entries: &[String], prefixes: &[String]| {
            entries
                .iter()
                .all(|entry| prefixes.iter().any(|prefix| entry.starts_with(prefix)))
        };
        if !inside(&manifest.read, &spec.read) {
            return Some("touch manifest read entry outside descriptor");
        }
        if !inside(&manifest.write, &spec.write) {
            return Some("touch manifest write entry outside descriptor");
        }
        None
    }

    fn spec(read: Vec<String>, write: Vec<String>) -> AxtTouchSpec {
        AxtTouchSpec {
            dsid: DataSpaceId::new(1),
            read,
            write,
        }
    }

    #[test]
    fn verdict_reason_and_order_agree_with_the_comparison_of_every_pair() {
        // Every list of up to three of these keys: empty lists, the empty prefix, duplicates,
        // unsorted lists, nested prefixes and characters of more than one byte.
        let keys = ["", "a", "a/b", "ab", "b", "\u{e9}", "\u{e9}a"];
        let mut lists: Vec<Vec<String>> = vec![Vec::new()];
        let mut last = lists.clone();
        for _ in 0..3 {
            last = last
                .iter()
                .flat_map(|list| {
                    keys.iter().map(|key| {
                        let mut longer = list.clone();
                        longer.push((*key).to_owned());
                        longer
                    })
                })
                .collect();
            lists.extend(last.iter().cloned());
        }
        let mut verdicts = std::collections::BTreeMap::new();
        for (index, entries) in lists.iter().enumerate() {
            for (other, prefixes) in lists.iter().enumerate() {
                // Another pair for the writes, so that every verdict occurs.
                let writes = &lists[(index * 7 + other) % lists.len()];
                let write_prefixes = &lists[(other * 11 + index) % lists.len()];
                let manifest = TouchManifest {
                    read: entries.clone(),
                    write: writes.clone(),
                };
                let spec = spec(prefixes.clone(), write_prefixes.clone());
                let expected = every_pair(&manifest, &spec);
                assert_eq!(
                    outside_descriptor(&manifest, &spec),
                    expected,
                    "{manifest:?} against {spec:?}"
                );
                *verdicts.entry(expected).or_insert(0_usize) += 1;
            }
        }
        assert_eq!(verdicts.len(), 3, "every verdict occurs: {verdicts:?}");
    }

    #[test]
    fn a_read_outside_the_descriptor_is_reported_before_a_write() {
        let manifest = TouchManifest {
            read: vec!["other".to_owned()],
            write: vec!["other".to_owned()],
        };
        let inside = || vec!["orders/".to_owned()];
        assert_eq!(
            outside_descriptor(&manifest, &spec(inside(), inside())),
            Some("touch manifest read entry outside descriptor")
        );
        assert_eq!(
            outside_descriptor(&manifest, &spec(manifest.read.clone(), inside())),
            Some("touch manifest write entry outside descriptor")
        );
        assert_eq!(
            outside_descriptor(
                &manifest,
                &spec(manifest.read.clone(), manifest.write.clone())
            ),
            None
        );
    }

    /// Comparing every pair of these lists takes 40,000 x 40,000 string comparisons. The test
    /// asserts the verdict only: what it bounds shows in its running time.
    #[test]
    fn long_lists_are_not_compared_pair_by_pair() {
        const KEYS: usize = 40_000;
        let prefixes: Vec<String> = (0..KEYS).map(|key| format!("key/{key:05}/")).collect();
        let mut manifest = TouchManifest {
            read: prefixes.iter().map(|prefix| format!("{prefix}x")).collect(),
            write: Vec::new(),
        };
        let spec = spec(prefixes, Vec::new());
        assert_eq!(outside_descriptor(&manifest, &spec), None);
        manifest.read.push("key/40000/x".to_owned());
        assert_eq!(
            outside_descriptor(&manifest, &spec),
            Some("touch manifest read entry outside descriptor")
        );
    }
}
