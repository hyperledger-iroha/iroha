//! Test-only source coordinates for the fixed recursive layout. No
//! opening information is serialized. The private support bound comes
//! from the full layout, never a scan for nonzero witness values.
use super::*;

const CORE: usize = WORDS - 2 * MASKS;
const EXTRA: usize = 2 * MASKS + PADS + FRESH;
const _: () = assert!(EXTRA == 456 && CORE + 2 * MASKS == WORDS);

pub(in crate::recursive::whole) fn fits(occupied: usize) -> bool {
    occupied <= CORE && occupied + EXTRA <= 1 << 19
}

pub(in crate::recursive::whole) struct Support<'a> {
    classes: &'a [F],
    masks: &'a [F],
    labels: [F; PADS],
    block: &'a [F],
}
impl Drop for Support<'_> {
    fn drop(&mut self) {
        for x in &mut self.labels {
            x.0.zeroize();
        }
    }
}

impl<'a> Support<'a> {
    pub(in crate::recursive::whole) fn capture(
        occupied: usize,
        words: &'a [F],
        x: &'a Encoded,
    ) -> Result<Self> {
        ensure!(words.len() == WORDS && x.0.len() == SIZE, "support bounds");
        ensure!(fits(occupied), "unsupported layout");
        ensure!(
            words[occupied..CORE].iter().all(|w| *w == F::ZERO),
            "nonzero fixed suffix"
        );
        Ok(Self {
            classes: &words[..occupied],
            masks: &words[CORE..],
            labels: positions().map(|p| x.0[p.index]),
            block: &x.0[FREE..FREE + FRESH],
        })
    }

    pub(in crate::recursive::whole) fn width(&self) -> usize {
        self.classes.len() + EXTRA
    }

    // Materialize just one fixed-layout chunk. The return value is
    // independent of every private word, including zero-valued masks.
    pub(in crate::recursive::whole) fn fill(&self, start: usize, chunk: &mut [F]) -> bool {
        assert!(start <= SIZE && chunk.len() <= SIZE - start);
        let spots = positions();
        let mut k = spots.partition_point(|p| p.index < start);
        let mut active = false;
        for (offset, out) in chunk.iter_mut().enumerate() {
            let i = start + offset;
            let j = i - k;
            *out = if k < PADS && spots[k].index == i {
                k += 1;
                self.labels[k - 1]
            } else if (FREE..FREE + FRESH).contains(&i) {
                self.block[i - FREE]
            } else if j < self.classes.len() {
                self.classes[j]
            } else if (CORE..WORDS).contains(&j) {
                let mut x = self.masks[j - CORE];
                if j >= A {
                    for (p, &v) in spots.iter().zip(&self.labels) {
                        if p.anchor == Some(j - A) {
                            x -= v;
                        }
                    }
                }
                x
            } else {
                *out = F::ZERO;
                continue;
            };
            active = true;
        }
        active
    }

    // Reconstruct from the compact coordinates alone, independently of
    // scatter. Evaluate the transpose on the raw coordinates at the same
    // time. A label's weight is corrected at the physical anchor, which
    // is distinct from every position carrying the same source label.
    pub(in crate::recursive::whole) fn expand(&self, r: &Point, y: E) -> Result<Encoded> {
        let (lo, hi) = r.split_at(BITS / 2);
        let (a, b) = (chi(lo), chi(hi));
        let weight = |i: usize| a[i % a.len()] * b[i / a.len()];
        let mut table = Encoded(vec![F::ZERO; SIZE]);
        let mut value = E::ZERO;
        let mut labels = positions().into_iter().peekable();
        let mut anchors = [0; 2];
        let mut j = 0;
        for (i, cell) in table.0.iter_mut().enumerate() {
            if labels.peek().is_some_and(|p| p.index == i) {
                labels.next();
                continue;
            }
            if j == WORDS {
                break;
            }
            if j >= A {
                anchors[j - A] = i;
            }
            if j < self.classes.len() || j >= CORE {
                let w = if j < CORE {
                    self.classes[j]
                } else {
                    self.masks[j - CORE]
                };
                *cell = w;
                value += weight(i) * E::from(w);
            }
            j += 1;
        }
        ensure!(
            j == WORDS && anchors[0] != anchors[1] && anchors[1] < FREE,
            "physical anchors"
        );
        for (p, &v) in positions().into_iter().zip(&self.labels) {
            let mut w = weight(p.index);
            if let Some(k) = p.anchor {
                let i = anchors[k];
                table.0[i] -= v;
                w -= weight(i);
            }
            table.0[p.index] = v;
            value += w * E::from(v);
        }
        for (i, &v) in self.block.iter().enumerate() {
            table.0[FREE + i] = v;
            value += weight(FREE + i) * E::from(v);
        }
        ensure!(value == y, "compact coefficient projection");
        Ok(table)
    }
}

// Scatter transposed onto public weights. Each pair is (plus, minus).
// Keeping the map separate lets a reader rebuild it without an assignment.
pub(in crate::recursive::whole) fn indices(
    occupied: usize,
) -> Result<impl Iterator<Item = (usize, Option<usize>)>> {
    ensure!(fits(occupied), "unsupported scalar layout");
    let spots = positions();
    let anchors: [usize; 2] = from_fn(|k| {
        spots
            .iter()
            .fold(A + k, |i, p| i + usize::from(p.index <= i))
    });
    let ordinary = (0..occupied)
        .chain(CORE..WORDS)
        .scan(0usize, move |skip, j| {
            while *skip < PADS && spots[*skip].index <= j + *skip {
                *skip += 1;
            }
            Some((j + *skip, None))
        });
    let labels = spots
        .into_iter()
        .map(move |p| (p.index, p.anchor.map(|k| anchors[k])));
    Ok(ordinary
        .chain(labels)
        .chain((FREE..FREE + FRESH).map(|j| (j, None))))
}

impl Support<'_> {
    pub(in crate::recursive::whole) fn compact(&self) -> impl Iterator<Item = F> + '_ {
        self.classes
            .iter()
            .chain(self.masks)
            .chain(&self.labels)
            .chain(self.block)
            .copied()
    }
}

#[test]
fn sparse_source_includes_anchor_labels_and_block() -> Result<()> {
    let n = 27;
    let mut raw = Encoded(vec![F::ZERO; WORDS]);
    raw.0[1] = F::ONE;
    raw.0[n - 1] = F::TWO;
    sample_words(&mut raw.0[CORE..])?;
    let x = Encoded::sample(&raw.0)?;
    let r = from_fn(|j| QuadraticExtension([F::from_canonical_usize(j + 9), F::TWO]));
    let y = x.value(&r);
    let input = Support::capture(n, &raw.0, &x)?;
    ensure!(input.width() == n + EXTRA);
    ensure!(indices(usize::MAX).is_err());
    for size in [n, (1 << 19) - EXTRA] {
        let source = Support::capture(size, &raw.0, &x)?;
        let mut flat = Encoded(vec![F::ZERO; SIZE]);
        ensure!(
            indices(size)?.count() == source.width() && source.compact().count() == source.width()
        );
        for ((i, anchor), v) in indices(size)?.zip(source.compact()) {
            flat.0[i] += v;
            if let Some(k) = anchor {
                flat.0[k] -= v;
            }
        }
        ensure!(flat.0 == x.0);
    }
    ensure!(fits((1 << 19) - EXTRA) && !fits((1 << 19) - EXTRA + 1) && !fits(usize::MAX));
    let mut skipped = 0;
    let mut chunk = [F::TWO; 1024];
    for (i, expected) in x.0.chunks_exact(chunk.len()).enumerate() {
        if !input.fill(i * chunk.len(), &mut chunk) {
            skipped += 1;
        }
        ensure!(chunk == expected);
    }
    ensure!(skipped > 0);
    ensure!(input.expand(&r, y)?.0 == x.0);
    ensure!(input.expand(&r, y + E::ONE).is_err());
    ensure!(Support::capture(n - 1, &raw.0, &x).is_err());
    ensure!(Support::capture(1 << 19, &raw.0, &x).is_err());
    ensure!(Support::capture(n, &raw.0[1..], &x).is_err());
    ensure!(Support::capture(n, &raw.0, &Encoded(vec![])).is_err());
    Ok(())
}
