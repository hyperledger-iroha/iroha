//! Differential tests of Parliament's deterministic invitation matching.

use std::collections::{BTreeSet, VecDeque};

use super::augment_alternate_matching;

fn loads(assignments: &[BTreeSet<usize>], candidates: usize) -> Vec<usize> {
    let mut counts = vec![0; candidates];
    for &candidate in assignments.iter().flatten() {
        counts[candidate] += 1;
    }
    counts
}

/// Reference residual graph with separate vertices for bodies and candidates. Build
/// every adjacency list before searching, independently of the production traversal.
fn augment_reference(
    root: usize,
    ranked: &[Vec<usize>],
    primary: &[BTreeSet<usize>],
    primary_loads: &[usize],
    cap: usize,
    matching: &mut [BTreeSet<usize>],
) -> bool {
    let bodies = ranked.len();
    let reserved = loads(matching, primary_loads.len());
    let mut edges = vec![Vec::new(); bodies + primary_loads.len()];
    for (body, ranking) in ranked.iter().enumerate() {
        let mut neighbors = Vec::new();
        for (rank, &candidate) in ranking.iter().enumerate() {
            let vertex = bodies + candidate;
            if matching[body].contains(&candidate) {
                edges[vertex].push(body);
            } else if !primary[body].contains(&candidate) && primary_loads[candidate] < cap {
                neighbors.push((reserved[candidate] + primary_loads[candidate], rank, vertex));
            }
        }
        neighbors.sort_unstable();
        edges[body].extend(neighbors.into_iter().map(|(_, _, vertex)| vertex));
    }

    let mut parent = vec![None; edges.len()];
    parent[root] = Some(root);
    let mut queue = VecDeque::from([root]);
    while let Some(vertex) = queue.pop_front() {
        if let Some(candidate) = vertex.checked_sub(bodies)
            && reserved[candidate] < cap - primary_loads[candidate]
        {
            // Reverse the path, inserting body-to-candidate edges and removing
            // candidate-to-body edges. The caller recomputes all reference loads.
            let mut child = vertex;
            while child != root {
                let previous = parent[child].expect("reached vertex has a predecessor");
                if child >= bodies {
                    assert!(matching[previous].insert(child - bodies));
                } else {
                    assert!(matching[child].remove(&(previous - bodies)));
                }
                child = previous;
            }
            return true;
        }
        for &next in &edges[vertex] {
            if parent[next].is_none() {
                parent[next] = Some(vertex);
                queue.push_back(next);
            }
        }
    }
    false
}

fn compare_schedule(
    candidates: usize,
    ranked: &[Vec<usize>],
    primary: &[BTreeSet<usize>],
    cap: usize,
    requests: &[usize],
) -> (Vec<bool>, Vec<BTreeSet<usize>>) {
    let primary_loads = loads(primary, candidates);
    let mut actual_loads = primary_loads.clone();
    let mut expected = vec![BTreeSet::new(); ranked.len()];
    let mut actual = expected.clone();
    let mut results = Vec::new();
    for &body in requests {
        let success = augment_reference(body, ranked, primary, &primary_loads, cap, &mut expected);
        let observed =
            augment_alternate_matching(body, ranked, primary, cap, &mut actual_loads, &mut actual);
        let expected_loads: Vec<_> = loads(&expected, candidates)
            .iter()
            .zip(&primary_loads)
            .map(|(reserved, primary)| reserved + primary)
            .collect();
        assert_eq!(
            (observed, &actual, &actual_loads),
            (success, &expected, &expected_loads),
            "body {body}, prior results {results:?}, cap {cap}, rankings {ranked:?}, primaries {primary:?}",
        );
        results.push(success);
    }
    (results, actual)
}

#[test]
fn reroutes_two_reservations_then_leaves_an_impossible_request_intact() {
    let ranked = vec![vec![0, 1, 2]; 4];
    let primary = [
        BTreeSet::from([2]),
        BTreeSet::from([0]),
        BTreeSet::from([0, 1]),
        BTreeSet::from([1, 2]),
    ];
    // The first two reservations fill candidates 0 and 1 to the cap. Body 3
    // can only take 0, which requires body 0 to take 1 and body 1 to take 2.
    let (results, matching) = compare_schedule(3, &ranked, &primary, 3, &[0, 1, 3, 3]);
    assert_eq!(results, [true, true, true, false]);
    assert_eq!(
        matching,
        [
            BTreeSet::from([1]),
            BTreeSet::from([2]),
            BTreeSet::new(),
            BTreeSet::from([0]),
        ]
    );
}

#[test]
fn lower_indexed_owner_breaks_a_tie_between_equal_length_paths() {
    let ranked = vec![vec![0, 1, 2]; 4];
    let primary = [
        BTreeSet::from([2]),
        BTreeSet::from([1]),
        BTreeSet::from([0]),
        BTreeSet::from([1, 2]),
    ];
    // Both earlier bodies reserve 0. Body 3 needs 0, so body 0 can switch to
    // 1 or body 1 can switch to 2. Both replacements have the same free load.
    let (results, matching) = compare_schedule(3, &ranked, &primary, 3, &[0, 1, 3, 3]);
    assert_eq!(results, [true, true, true, false]);
    assert_eq!(
        matching,
        [
            BTreeSet::from([1]),
            BTreeSet::from([0]),
            BTreeSet::new(),
            BTreeSet::from([0]),
        ]
    );
}

#[test]
fn every_two_body_three_candidate_ranking_and_legal_primary_allocation_matches() {
    let rankings = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    for first in rankings {
        for second in rankings {
            let ranked = [first.to_vec(), second.to_vec()];
            for mask in 0..(1 << 6) {
                let primary: Vec<BTreeSet<_>> = (0..2)
                    .map(|body| {
                        (0..3)
                            .filter(|candidate| mask & (1 << (3 * body + candidate)) != 0)
                            .collect()
                    })
                    .collect();
                let highest_primary_load = loads(&primary, 3).into_iter().max().unwrap();
                for cap in highest_primary_load..=2 {
                    compare_schedule(3, &ranked, &primary, cap, &[0, 1, 1, 0, 0, 1, 0, 1]);
                }
            }
        }
    }
}
