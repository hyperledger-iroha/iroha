//! Finite classical transcript for the four private final-compression inputs.
//! This test-only model charges attempts including aborts, and every observer
//! call including repeats. It never overwrites a public answer.
#![cfg(test)]

/// A refusal in the bounded simulation experiment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// No observer queries remain.
    Queries,
    /// No proving calls remain.
    Attempts,
    /// The prover aborted before releasing a transcript.
    Aborted,
    /// A root input was already answered, or two proposed roots shared it.
    Collision,
}

/// At most four fresh answers per proof plus one per observer query.
#[derive(Clone)]
pub struct History<K, V> {
    attempts: usize,
    queries: usize,
    answers: Vec<(K, V)>,
}

impl<K: Eq, V: Copy> History<K, V> {
    /// Start with no public answers.
    pub fn new(attempts: usize, queries: usize) -> Self {
        Self {
            attempts,
            queries,
            answers: Vec::new(),
        }
    }

    /// Return the original answer or obtain the natural oracle answer once.
    pub fn query(&mut self, key: K, natural: impl FnOnce() -> V) -> Result<V, Refusal> {
        self.queries = self.queries.checked_sub(1).ok_or(Refusal::Queries)?;
        if let Some((_, value)) = self.answers.iter().find(|(old, _)| *old == key) {
            return Ok(*value);
        }
        let value = natural();
        self.answers.push((key, value));
        Ok(value)
    }

    /// Publish all four roots atomically. Refusals spend an attempt too.
    pub fn attempt(&mut self, proposed: Option<[(K, V); 4]>) -> Result<(), Refusal> {
        self.attempts = self.attempts.checked_sub(1).ok_or(Refusal::Attempts)?;
        let entries = proposed.ok_or(Refusal::Aborted)?;
        for (i, (key, _)) in entries.iter().enumerate() {
            if self
                .answers
                .iter()
                .chain(&entries[..i])
                .any(|(old, _)| old == key)
            {
                return Err(Refusal::Collision);
            }
        }
        self.answers.extend(entries);
        Ok(())
    }
}

#[test]
fn observer_selects_next_input_and_preserves_every_previous_answer() {
    let mut oracle = History::new(2, 5);
    oracle
        .attempt(Some([(1, 21), (2, 22), (3, 23), (4, 24)]))
        .unwrap();
    let next = oracle.query(2, || panic!("replaced answer")).unwrap();
    assert_eq!(oracle.query(next, || 99), Ok(99));
    oracle
        .attempt(Some([(5, 25), (6, 26), (7, 27), (8, 28)]))
        .unwrap();
    assert_eq!(oracle.query(next, || 0), Ok(99));
    assert_eq!(oracle.query(2, || 0), Ok(next));
    assert_eq!(oracle.query(8, || 0), Ok(28));
    assert_eq!(oracle.query(next, || 0), Err(Refusal::Queries));
}

#[test]
fn aborts_and_scheduled_collisions_do_not_release_partial_root_sets() {
    let mut oracle = History::new(4, 3);
    let fresh = [(1, 1), (2, 2), (3, 3), (4, 4)];
    assert_eq!(oracle.query(4, || 4), Ok(4));
    assert_eq!(oracle.attempt(Some(fresh)), Err(Refusal::Collision));
    assert_eq!(oracle.attempt(None), Err(Refusal::Aborted));
    assert_eq!(oracle.attempt(Some([(1, 1); 4])), Err(Refusal::Collision));
    oracle
        .attempt(Some([(1, 5), (2, 6), (3, 7), (5, 8)]))
        .unwrap();
    assert_eq!(oracle.attempt(Some(fresh)), Err(Refusal::Attempts));
    assert_eq!(oracle.query(1, || 0), Ok(5));
    assert_eq!(oracle.query(4, || 0), Ok(4));
}
