//! A circuit's template rows and lookup tuples in a compact form.
//!
//! A gadget writes an array's templates as builder structures: a `Vec` per
//! linear combination, 64 bytes per term, a `Vec<Option<usize>>` per link
//! map and a buffer (or a shared allocation) per coefficient vector. Nothing
//! after the gadget needs them that way, and for a wallet primary they were
//! the largest allocation from the wiring to the exact check of the compiled
//! program.
//!
//! A sealed wiring (`full::Wiring::sealed`) moves each array's rows and
//! tuples into this form as the array is pushed, so the builder form of one
//! array at a time is all that exists: eight bytes per term where four u16
//! indices suffice, sixteen for lists with a larger index, link maps as `u32`
//! entries, and equal coefficient vectors and equal maps stored once for the
//! whole wiring. Each array keeps its own lists, so the build can append the
//! rows it adds (LogUp, chunk links, copies), drop the lookups it folds away
//! and relink the cells it moves into chunk arrays on the packed terms
//! ([`PackedTemplates::relink`]) without unpacking anything. A builder-form
//! wiring (`full::Wiring::default`, the tests' and tools') is packed once
//! its last row is added instead
//! ([`UniformCircuit::build_packed_rows_grouped_with_release`] takes the
//! sealed form; `pack_templates` packs a built circuit).
//!
//! Nothing is recomputed and no value changes: every reader below returns
//! the same terms in the same order as the builder form, so the relation,
//! each proof under the same entropy and the compiled program are the same.
use std::borrow::Cow;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use super::*;

/// An absent link map entry.
const ABSENT: u32 = u32::MAX;
const KIND_ONE: u32 = 0;
const KIND_OWN: u32 = 1;
const KIND_LINK: u32 = 2;
const KIND_ALL: u32 = 3;

/// A count or index of the packed form.
///
/// Every packed count is a count of builder objects that are in memory when
/// it is taken (terms, rows, lookups, map entries, arrays, cells), each at
/// least as large as its packed word: 2^30 of the smallest (an `Array`
/// header) are over 100 GiB, so those conversions cannot fail in a process
/// that holds the builder form. A link map's target is not such a count
/// (the build checks a target only where its coefficient is nonzero and its
/// slot present): one that does not fit below the absent mark stops the
/// build here. Either way the outcome depends on the public wiring alone,
/// never on a witness.
fn small(v: usize) -> u32 {
    u32::try_from(v).expect("a packed template index")
}

/// One template term: its source kind in the low two bits of `tag`, the
/// source's array above them, the source's cell, and its coefficient vector
/// and (for a link) its map by index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PackedTerm {
    tag: u32,
    cell: u32,
    coef: u32,
    map: u32,
}

impl PackedTerm {
    fn narrow(self) -> Option<[u16; 4]> {
        let Self {
            tag,
            cell,
            coef,
            map,
        } = self;
        if (tag | cell | coef | map) > u32::from(u16::MAX) {
            return None;
        }
        Some([tag as u16, cell as u16, coef as u16, map as u16])
    }

    fn widen(words: [u16; 4]) -> Self {
        let [tag, cell, coef, map] = words.map(u32::from);
        Self {
            tag,
            cell,
            coef,
            map,
        }
    }
}

/// An array's row or tuple terms start at half width. One larger public index
/// promotes that list once. The index into a list always has the full width.
enum TermList {
    Narrow(Vec<[u16; 4]>),
    Wide(Vec<PackedTerm>),
}

impl Default for TermList {
    fn default() -> Self {
        Self::Narrow(Vec::new())
    }
}

impl TermList {
    fn len(&self) -> usize {
        match self {
            Self::Narrow(terms) => terms.len(),
            Self::Wide(terms) => terms.len(),
        }
    }

    fn heap_bytes(&self) -> u128 {
        match self {
            Self::Narrow(terms) => terms.capacity() as u128 * size_of::<[u16; 4]>() as u128,
            Self::Wide(terms) => terms.capacity() as u128 * size_of::<PackedTerm>() as u128,
        }
    }

    fn reserve_exact(&mut self, count: usize) {
        match self {
            Self::Narrow(terms) => terms.reserve_exact(count),
            Self::Wide(terms) => terms.reserve_exact(count),
        }
    }

    fn shrink_to_fit(&mut self) {
        match self {
            Self::Narrow(terms) => terms.shrink_to_fit(),
            Self::Wide(terms) => terms.shrink_to_fit(),
        }
    }

    fn wide(&mut self) -> &mut Vec<PackedTerm> {
        if let Self::Narrow(terms) = self {
            let mut wide = Vec::with_capacity(terms.capacity());
            wide.extend(terms.iter().copied().map(PackedTerm::widen));
            *self = Self::Wide(wide);
        }
        let Self::Wide(terms) = self else {
            unreachable!()
        };
        terms
    }

    fn push(&mut self, term: PackedTerm) {
        if let Self::Narrow(terms) = self
            && let Some(words) = term.narrow()
        {
            terms.push(words);
        } else {
            self.wide().push(term);
        }
    }

    fn set(&mut self, index: usize, term: PackedTerm) {
        if let Self::Narrow(terms) = self
            && let Some(words) = term.narrow()
        {
            terms[index] = words;
        } else {
            self.wide()[index] = term;
        }
    }

    #[inline]
    fn get(&self, index: usize) -> PackedTerm {
        match self {
            Self::Narrow(terms) => PackedTerm::widen(terms[index]),
            Self::Wide(terms) => terms[index],
        }
    }

    fn iter(
        &self,
        range: std::ops::Range<usize>,
    ) -> impl ExactSizeIterator<Item = PackedTerm> + Clone {
        range.map(|i| self.get(i))
    }
}

/// One array's rows and lookup tuples. Every list is appended to: an index
/// is the end of its item, the start being the item before's end (or 0).
#[derive(Default)]
struct PackedArray {
    /// Per row and matrix, the end of its terms in `terms`.
    lin_ends: Vec<u32>,
    terms: TermList,
    /// Per lookup, its table id and the end of its tuple's linear
    /// combinations in `tuple_ends`.
    lookup_ids: Vec<u32>,
    lookup_ends: Vec<u32>,
    /// Per tuple linear combination, the end of its terms in `tuple_terms`.
    tuple_ends: Vec<u32>,
    tuple_terms: TermList,
}

/// The item `i` of a list of ends: its range in what the ends index.
fn span(ends: &[u32], i: usize) -> std::ops::Range<usize> {
    let start = if i == 0 { 0 } else { ends[i - 1] };
    start as usize..ends[i] as usize
}

impl PackedArray {
    fn rows(&self) -> usize {
        self.lin_ends.len() / 3
    }

    /// The terms of matrix `mat` of row `j` (out of bounds past the array's
    /// rows, as in the builder's form).
    fn row_lin(&self, j: usize, mat: usize) -> impl ExactSizeIterator<Item = PackedTerm> + Clone {
        assert!(mat < 3, "a row has three matrices");
        self.terms.iter(span(&self.lin_ends, 3 * j + mat))
    }

    /// The linear combinations of lookup `lj`'s tuple, as indices into
    /// `tuple_ends`.
    fn tuple(&self, lj: usize) -> std::ops::Range<usize> {
        span(&self.lookup_ends, lj)
    }

    /// The terms of linear combination `k` of lookup `lj`'s tuple.
    fn tuple_lin(&self, lj: usize, k: usize) -> impl ExactSizeIterator<Item = PackedTerm> + Clone {
        let tuple = self.tuple(lj);
        self.tuple_terms
            .iter(span(&self.tuple_ends, tuple.start + k))
    }

    /// Every term of lookup `lj`'s tuple, its combinations in order.
    fn tuple_all(&self, lj: usize) -> std::ops::Range<usize> {
        let tuple = self.tuple(lj);
        if tuple.is_empty() {
            return 0..0;
        }
        span(&self.tuple_ends, tuple.start).start..self.tuple_ends[tuple.end - 1] as usize
    }

    fn heap_bytes(&self) -> u128 {
        fn bytes<T>(v: &Vec<T>) -> u128 {
            v.capacity() as u128 * size_of::<T>() as u128
        }
        bytes(&self.lin_ends)
            + self.terms.heap_bytes()
            + bytes(&self.lookup_ids)
            + bytes(&self.lookup_ends)
            + bytes(&self.tuple_ends)
            + self.tuple_terms.heap_bytes()
    }
}

pub(crate) struct PackedTemplates<F> {
    arrays: Vec<PackedArray>,
    /// Each distinct coefficient vector, one shared allocation.
    coefs: Vec<Arc<[F]>>,
    /// Each distinct link map: its start and length in `maps`.
    map_spans: Vec<(u32, u32)>,
    maps: Vec<u32>,
    /// What is stored, by content, while arrays are still being sealed.
    pool: Option<Pool>,
}

/// What a store holds, by content.
#[derive(Default)]
struct Pool {
    /// The stored coefficient allocations by address. Each is alive in the
    /// store itself, so an address names one allocation.
    shared: HashMap<usize, u32>,
    /// Stored coefficient vectors and maps by a hash of their content; a
    /// reuse compares the content itself.
    coefs: HashMap<u64, Vec<u32>>,
    maps: HashMap<u64, Vec<u32>>,
}

impl<F> Default for PackedTemplates<F> {
    fn default() -> Self {
        PackedTemplates {
            arrays: Vec::new(),
            coefs: Vec::new(),
            map_spans: Vec::new(),
            maps: Vec::new(),
            pool: Some(Pool::default()),
        }
    }
}

/// A hash of public coefficients by their canonical encodings.
fn coefficient_hash<F: Scalar>(coef: &[F]) -> u64 {
    let mut hash = coef.len() as u64;
    for value in coef {
        for word in value.to_repr().chunks_exact(8) {
            let word = u64::from_le_bytes(word.try_into().expect("eight bytes"));
            hash = (hash.rotate_left(5) ^ word).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
    }
    hash
}

impl<F: Scalar> PackedTemplates<F> {
    /// Move every array's rows and lookup tuples out of `arrays`, an array
    /// at a time ([`Self::seal`]), into a finished store.
    #[cfg(test)]
    pub(super) fn pack(arrays: &mut [Array<F>]) -> Self {
        let mut packed = Self::default();
        for (a, array) in arrays.iter_mut().enumerate() {
            packed.seal(a, array);
        }
        packed.finish(arrays.len());
        packed
    }

    /// Append array `a`'s builder rows and lookup tuples to its packed ones
    /// and leave it none: its builder form is freed as it is stored, and its
    /// coefficient buffers move into the store or (a duplicate's) are freed.
    /// A sealed array can take builder rows again; sealing it again appends
    /// them after the packed ones, in order.
    pub(crate) fn seal(&mut self, a: usize, array: &mut Array<F>) {
        if array.rows.is_empty() && array.lookups.is_empty() {
            return;
        }
        // (A source array rides in 30 bits beside its kind.)
        let _ = small((a + 1) << 2);
        if self.arrays.len() <= a {
            self.arrays.resize_with(a + 1, PackedArray::default);
        }
        let mut pool = self.pool.take().unwrap_or_default();
        let lins = |lins: &[Lin<F>]| lins.iter().map(Vec::len).sum::<usize>();
        let mut packed = std::mem::take(&mut self.arrays[a]);
        packed.lin_ends.reserve_exact(3 * array.rows.len());
        packed
            .terms
            .reserve_exact(array.rows.iter().map(|row| lins(row)).sum());
        for row in std::mem::take(&mut array.rows) {
            for lin in row {
                for term in lin {
                    let term = self.store(term, &mut pool);
                    packed.terms.push(term);
                }
                packed.lin_ends.push(small(packed.terms.len()));
            }
        }
        packed.lookup_ids.reserve_exact(array.lookups.len());
        packed.lookup_ends.reserve_exact(array.lookups.len());
        packed
            .tuple_ends
            .reserve_exact(array.lookups.iter().map(|(_, tuple)| tuple.len()).sum());
        packed
            .tuple_terms
            .reserve_exact(array.lookups.iter().map(|(_, tuple)| lins(tuple)).sum());
        for (tid, tuple) in std::mem::take(&mut array.lookups) {
            for lin in tuple {
                for term in lin {
                    let term = self.store(term, &mut pool);
                    packed.tuple_terms.push(term);
                }
                packed.tuple_ends.push(small(packed.tuple_terms.len()));
            }
            packed.lookup_ids.push(tid);
            packed.lookup_ends.push(small(packed.tuple_ends.len()));
        }
        self.arrays[a] = packed;
        self.pool = Some(pool);
    }

    /// Give array `a` its rows and lookup tuples back in the builder's form
    /// (before any it has taken since it was sealed) and hold none of them.
    pub(crate) fn unseal(&mut self, a: usize, array: &mut Array<F>) {
        let Some(packed) = self.arrays.get_mut(a).map(std::mem::take) else {
            return;
        };
        let mut rows: Vec<[Lin<F>; 3]> = (0..packed.rows())
            .map(|j| std::array::from_fn(|mat| self.lin(packed.row_lin(j, mat))))
            .collect();
        rows.append(&mut array.rows);
        array.rows = rows;
        let mut lookups: Vec<(u32, Vec<Lin<F>>)> = (0..packed.lookup_ids.len())
            .map(|lj| {
                let tuple = (0..packed.tuple(lj).len())
                    .map(|k| self.lin(packed.tuple_lin(lj, k)))
                    .collect();
                (packed.lookup_ids[lj], tuple)
            })
            .collect();
        lookups.append(&mut array.lookups);
        array.lookups = lookups;
    }

    /// Forget the arrays from `n` on (their wiring took them back out).
    pub(crate) fn truncate(&mut self, n: usize) {
        self.arrays.truncate(n);
    }

    /// No array is sealed after this: drop the tables that find stored
    /// vectors by content, and hold exactly `n` arrays.
    pub(crate) fn finish(&mut self, n: usize) {
        self.pool = None;
        self.arrays.resize_with(n, PackedArray::default);
        self.arrays.shrink_to_fit();
        for array in &mut self.arrays {
            array.lin_ends.shrink_to_fit();
            array.terms.shrink_to_fit();
            array.lookup_ids.shrink_to_fit();
            array.lookup_ends.shrink_to_fit();
            array.tuple_ends.shrink_to_fit();
            array.tuple_terms.shrink_to_fit();
        }
        self.coefs.shrink_to_fit();
        self.map_spans.shrink_to_fit();
        self.maps.shrink_to_fit();
    }

    fn store(&mut self, term: Term<F>, pool: &mut Pool) -> PackedTerm {
        let tagged = |array: usize, kind: u32| small(array << 2) | kind;
        let (tag, cell, map) = match term.src {
            Src::One => (KIND_ONE, 0, 0),
            Src::Own(cell) => (KIND_OWN, small(cell), 0),
            Src::Link { array, cell, map } => (
                tagged(array, KIND_LINK),
                small(cell),
                self.store_map(&map, pool),
            ),
            Src::All { array, cell } => (tagged(array, KIND_ALL), small(cell), 0),
        };
        PackedTerm {
            tag,
            cell,
            coef: self.store_coef(term.coef, pool),
            map,
        }
    }

    /// The stored vector equal to `coef`, or `coef` itself, stored now as
    /// one shared allocation (an owned buffer is copied into it once, and a
    /// duplicate is freed).
    fn store_coef(&mut self, coef: Coefficients<F>, pool: &mut Pool) -> u32 {
        if let Coefficients::Shared(values) = &coef
            && let Some(id) = pool.shared.get(&(values.as_ptr() as usize))
        {
            return *id;
        }
        let ids = pool.coefs.entry(coefficient_hash(&coef)).or_default();
        if let Some(id) = ids
            .iter()
            .copied()
            .find(|id| self.coefs[*id as usize][..] == coef[..])
        {
            return id;
        }
        let id = small(self.coefs.len());
        let shared: Arc<[F]> = match coef {
            Coefficients::Owned(values) => values.into(),
            Coefficients::Shared(values) => values,
        };
        pool.shared.insert(shared.as_ptr() as usize, id);
        self.coefs.push(shared);
        ids.push(id);
        id
    }

    fn store_map(&mut self, map: &[Option<usize>], pool: &mut Pool) -> u32 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        map.hash(&mut hasher);
        let ids = pool.maps.entry(hasher.finish()).or_default();
        let same = |id: &u32| {
            let stored = self.map(*id);
            stored.len() == map.len()
                && stored
                    .iter()
                    .zip(map)
                    .all(|(stored, entry)| map_entry(*stored) == *entry)
        };
        if let Some(id) = ids.iter().copied().find(same) {
            return id;
        }
        let id = small(self.map_spans.len());
        self.map_spans
            .push((small(self.maps.len()), small(map.len())));
        self.maps.extend(map.iter().map(|entry| match entry {
            Some(r) => {
                let target = small(*r);
                assert!(target != ABSENT, "a link target below the absent mark");
                target
            }
            None => ABSENT,
        }));
        ids.push(id);
        id
    }

    fn coef(&self, id: u32) -> &[F] {
        &self.coefs[id as usize]
    }

    fn map(&self, id: u32) -> &[u32] {
        let (start, len) = self.map_spans[id as usize];
        &self.maps[start as usize..][..len as usize]
    }

    /// A stored term as the prover reads it.
    fn view(&self, term: PackedTerm) -> TermView<'_, F> {
        let (array, cell) = ((term.tag >> 2) as usize, term.cell as usize);
        let src = match term.tag & 3 {
            KIND_ONE => SrcView::One,
            KIND_OWN => SrcView::Own(cell),
            KIND_LINK => SrcView::Link {
                array,
                cell,
                map: MapView::Packed(self.map(term.map)),
            },
            _ => SrcView::All { array, cell },
        };
        TermView {
            src,
            coef: CoefView::Slice(self.coef(term.coef)),
        }
    }

    /// A stored term in the builder's form: its coefficients by reference
    /// to the stored allocation, its map in a buffer of its own.
    fn term(&self, term: PackedTerm) -> Term<F> {
        let (array, cell) = ((term.tag >> 2) as usize, term.cell as usize);
        let src = match term.tag & 3 {
            KIND_ONE => Src::One,
            KIND_OWN => Src::Own(cell),
            KIND_LINK => Src::Link {
                array,
                cell,
                map: self.map(term.map).iter().map(|m| map_entry(*m)).collect(),
            },
            _ => Src::All { array, cell },
        };
        Term {
            src,
            coef: Coefficients::Shared(self.coefs[term.coef as usize].clone()),
        }
    }

    fn lin(&self, terms: impl Iterator<Item = PackedTerm>) -> Lin<F> {
        terms.map(|t| self.term(t)).collect()
    }

    /// Array `a`'s packed rows and tuples (none for an array never sealed).
    fn array(&self, a: usize) -> Option<&PackedArray> {
        self.arrays.get(a)
    }

    /// The terms of matrix `mat` of row `j` of array `a`.
    fn row_lin(
        &self,
        a: usize,
        j: usize,
        mat: usize,
    ) -> impl ExactSizeIterator<Item = PackedTerm> + Clone {
        self.arrays[a].row_lin(j, mat)
    }

    /// The terms of linear combination `k` of the tuple of lookup `lj` of
    /// array `a`.
    fn tuple_lin(
        &self,
        a: usize,
        lj: usize,
        k: usize,
    ) -> impl ExactSizeIterator<Item = PackedTerm> + Clone {
        self.arrays[a].tuple_lin(lj, k)
    }

    /// The linear combinations of that tuple.
    fn width(&self, a: usize, lj: usize) -> usize {
        self.arrays[a].tuple(lj).len()
    }

    /// The terms of that tuple, its combinations in order.
    fn tuple_len(&self, a: usize, lj: usize) -> usize {
        self.arrays[a].tuple_all(lj).len()
    }

    pub(crate) fn rows(&self, a: usize) -> usize {
        self.array(a).map_or(0, PackedArray::rows)
    }

    pub(crate) fn lookups(&self, a: usize) -> usize {
        self.array(a).map_or(0, |array| array.lookup_ids.len())
    }

    fn lookup_id(&self, a: usize, lj: usize) -> u32 {
        self.arrays[a].lookup_ids[lj]
    }

    /// Term `at` of the tuple's linear combinations taken in order, and the
    /// index of the combination holding it.
    fn tuple_term(&self, a: usize, lj: usize, at: usize) -> (TermView<'_, F>, usize) {
        let array = &self.arrays[a];
        let all = array.tuple_all(lj);
        assert!(at < all.len());
        let term = array.tuple_terms.get(all.start + at);
        // The first combination ending past the term holds it (an empty one
        // before it ends at or before it).
        let ends = &array.tuple_ends[array.tuple(lj)];
        let k = ends.partition_point(|end| *end as usize <= all.start + at);
        (self.view(term), k)
    }

    /// Whether a row of array `a` links to or sums over another array that
    /// `hit` names.
    pub(crate) fn rows_read(&self, a: usize, hit: &dyn Fn(usize) -> bool) -> bool {
        self.array(a).is_some_and(|array| {
            array.terms.iter(0..array.terms.len()).any(|term| {
                let source = (term.tag >> 2) as usize;
                matches!(term.tag & 3, KIND_LINK | KIND_ALL) && source != a && hit(source)
            })
        })
    }

    /// Every term of array `a`'s rows and lookup tuples, as the prover
    /// reads it.
    pub(super) fn for_each_term(&self, a: usize, f: &mut dyn FnMut(TermView<'_, F>)) {
        if let Some(array) = self.array(a) {
            for list in [&array.terms, &array.tuple_terms] {
                for term in list.iter(0..list.len()) {
                    f(self.view(term));
                }
            }
        }
    }

    /// Per lookup of array `a`: its table and, when every combination of
    /// its tuple is one own cell with unit coefficients, those cells (what
    /// the chunk grouping reads of a lookup).
    pub(crate) fn chunk_candidates(&self, a: usize) -> Vec<(u32, Option<Vec<usize>>)> {
        let Some(array) = self.array(a) else {
            return Vec::new();
        };
        (0..array.lookup_ids.len())
            .map(|lj| {
                let cells = (0..array.tuple(lj).len())
                    .map(|k| {
                        let mut lin = array.tuple_lin(lj, k);
                        if lin.len() != 1 {
                            return None;
                        }
                        let term = lin.next()?;
                        (term.tag & 3 == KIND_OWN
                            && self.coef(term.coef).iter().all(|c| *c == F::ONE))
                        .then_some(term.cell as usize)
                    })
                    .collect();
                (array.lookup_ids[lj], cells)
            })
            .collect()
    }

    /// Drops the lookups of array `a` that `removed` marks, keeping the
    /// others in order.
    pub(crate) fn retain_lookups(&mut self, a: usize, removed: &[bool]) {
        let Some(array) = self.arrays.get_mut(a) else {
            return;
        };
        if !removed.iter().any(|removed| *removed) {
            return;
        }
        let (ids, ends, lin_ends, terms) = (
            std::mem::take(&mut array.lookup_ids),
            std::mem::take(&mut array.lookup_ends),
            std::mem::take(&mut array.tuple_ends),
            std::mem::take(&mut array.tuple_terms),
        );
        for lj in (0..ids.len()).filter(|lj| !removed[*lj]) {
            for k in span(&ends, lj) {
                for term in terms.iter(span(&lin_ends, k)) {
                    array.tuple_terms.push(term);
                }
                array.tuple_ends.push(small(array.tuple_terms.len()));
            }
            array.lookup_ids.push(ids[lj]);
            array.lookup_ends.push(small(array.tuple_ends.len()));
        }
    }

    /// Relinks array `a`'s packed terms to the chunk arrays their cells
    /// moved into, as the build relinks the builder's form: an own cell
    /// `k` with `moved[a][k] = (chunk array, cell, j)` becomes a link to
    /// that cell at chunk `j` of each present slot; a link to a moved cell
    /// becomes a link into its chunk array with its map shifted to chunk
    /// `j`; no sum reads a moved cell. `shifted` keeps the shifted maps
    /// across arrays.
    pub(crate) fn relink(
        &mut self,
        a: usize,
        moved: &[Vec<Option<(usize, usize, usize)>>],
        rhos: &[usize],
        rfield: &[(usize, usize, usize)],
        shifted: &mut HashMap<(u32, usize, usize), u32>,
    ) {
        let Some(mut packed) = self.arrays.get_mut(a).map(std::mem::take) else {
            return;
        };
        let mut pool = self.pool.take().unwrap_or_default();
        let mut own: HashMap<usize, u32> = HashMap::new();
        for list in [&mut packed.terms, &mut packed.tuple_terms] {
            for index in 0..list.len() {
                let term = list.get(index);
                let (array, cell) = ((term.tag >> 2) as usize, term.cell as usize);
                let (target, map) = match term.tag & 3 {
                    KIND_OWN => {
                        let Some((chunks, chunk_cell, j)) = moved[a][cell] else {
                            continue;
                        };
                        let map = *own.entry(j).or_insert_with(|| {
                            let sigma = rhos[a];
                            let map: Vec<Option<usize>> = (0..1usize << sigma)
                                .map(|r| field_present(rfield[a], r).then_some((j << sigma) | r))
                                .collect();
                            self.store_map(&map, &mut pool)
                        });
                        ((chunks, chunk_cell), map)
                    }
                    KIND_LINK => {
                        let Some((chunks, chunk_cell, j)) = moved[array][cell] else {
                            continue;
                        };
                        let sigma = rhos[array];
                        let map = *shifted.entry((term.map, j, sigma)).or_insert_with(|| {
                            let map: Vec<Option<usize>> = self
                                .map(term.map)
                                .iter()
                                .map(|m| map_entry(*m).map(|t| (j << sigma) | t))
                                .collect();
                            self.store_map(&map, &mut pool)
                        });
                        ((chunks, chunk_cell), map)
                    }
                    KIND_ALL => {
                        assert!(
                            moved[array][cell].is_none(),
                            "sum over a moved chunk column"
                        );
                        continue;
                    }
                    _ => continue,
                };
                list.set(
                    index,
                    PackedTerm {
                        tag: small(target.0 << 2) | KIND_LINK,
                        cell: small(target.1),
                        coef: term.coef,
                        map,
                    },
                );
            }
        }
        self.arrays[a] = packed;
        self.pool = Some(pool);
    }

    /// Array `a`'s rows in the builder's form (a copy; the array stays
    /// sealed).
    pub(crate) fn rows_of(&self, a: usize) -> Vec<[Lin<F>; 3]> {
        (0..self.rows(a))
            .map(|j| std::array::from_fn(|mat| self.lin(self.row_lin(a, j, mat))))
            .collect()
    }

    /// Array `a`'s lookups in the builder's form (a copy; the array stays
    /// sealed).
    pub(crate) fn lookups_of(&self, a: usize) -> Vec<(u32, Vec<Lin<F>>)> {
        (0..self.lookups(a))
            .map(|lj| {
                let tuple = (0..self.width(a, lj))
                    .map(|k| self.lin(self.tuple_lin(a, lj, k)))
                    .collect();
                (self.lookup_id(a, lj), tuple)
            })
            .collect()
    }

    /// Heap bytes by capacity.
    pub(super) fn heap_bytes(&self) -> u128 {
        fn bytes<T>(v: &Vec<T>) -> u128 {
            v.capacity() as u128 * size_of::<T>() as u128
        }
        bytes(&self.arrays)
            + self
                .arrays
                .iter()
                .map(PackedArray::heap_bytes)
                .sum::<u128>()
            + bytes(&self.coefs)
            + self
                .coefs
                .iter()
                .map(|coef| (std::mem::size_of_val(&coef[..]) + 2 * size_of::<usize>()) as u128)
                .sum::<u128>()
            + bytes(&self.map_spans)
            + bytes(&self.maps)
    }

    /// Terms, distinct coefficient vectors and their bytes, distinct maps and
    /// their bytes (measurement lines).
    pub(super) fn census(&self) -> [u128; 5] {
        [
            self.arrays
                .iter()
                .map(|array| (array.terms.len() + array.tuple_terms.len()) as u128)
                .sum(),
            self.coefs.len() as u128,
            self.coefs
                .iter()
                .map(|coef| std::mem::size_of_val(&coef[..]) as u128)
                .sum(),
            self.map_spans.len() as u128,
            (self.maps.len() * size_of::<u32>()) as u128,
        ]
    }
}

/// A packed link map entry as the builder wrote it.
#[inline]
pub(super) fn map_entry(stored: u32) -> Option<usize> {
    (stored != ABSENT).then_some(stored as usize)
}

/// How a built circuit's rows and lookup tuples are read: from its arrays
/// (the builder's form) or from their packed form. Every reader of a built
/// circuit's templates goes through these, whichever form it holds.
impl<F: Scalar> UniformCircuit<F> {
    /// Move a built circuit's template rows and lookup tuples into their
    /// packed form, as a packed build does midway
    /// ([`Self::build_packed_rows_grouped_with_release`]). The circuit, its
    /// relation, its proofs and its compiled program are unchanged; the
    /// arrays keep their layout and values and lose only their builder rows.
    #[cfg(test)]
    pub(crate) fn pack_templates(&mut self) {
        if self.packed.is_none() && self.verifier_only.is_none() {
            self.packed = Some(PackedTemplates::pack(&mut self.arrays));
        }
    }

    /// Whether the templates are packed.
    #[cfg(test)]
    pub(crate) fn templates_packed(&self) -> bool {
        self.packed.is_some()
    }

    /// Change one public word of the packed templates in place (tests of the
    /// exact program check). `false` when the circuit has no such word.
    ///
    /// 0: every coefficient of the first row term. 1: two unequal entries
    /// of one link map swapped (a wrong link). 2: one own-cell term moved to
    /// its array's next placed cell. 3: two links of one array into one
    /// chunk array exchange their maps (the wrong chunk order). 4: the last
    /// term of a row's linear combination, a link into a chunk array, is
    /// dropped (a term lost at a chunk border).
    #[cfg(test)]
    pub(crate) fn tamper_packed_templates(&mut self, word: usize) -> bool {
        // Per array, its placed cells, and whether it is a chunk array.
        let placed: Vec<Vec<usize>> = (0..self.arrays.len())
            .map(|a| {
                (0..self.arrays[a].cells())
                    .filter(|k| self.cell_placed(a, *k))
                    .collect()
            })
            .collect();
        let chunks: Vec<bool> = self
            .arrays
            .iter()
            .map(|array| array.name == "lookup chunks")
            .collect();
        let Some(packed) = self.packed.as_mut() else {
            return false;
        };
        let chunk_link =
            |term: &PackedTerm| term.tag & 3 == KIND_LINK && chunks[(term.tag >> 2) as usize];
        match word {
            0 => {
                let Some(term) = packed
                    .arrays
                    .iter()
                    .find_map(|array| array.terms.iter(0..array.terms.len()).next())
                else {
                    return false;
                };
                let changed: Arc<[F]> = packed.coefs[term.coef as usize]
                    .iter()
                    .map(|c| *c + F::ONE)
                    .collect();
                packed.coefs[term.coef as usize] = changed;
                true
            }
            1 => {
                for (start, len) in packed.map_spans.clone() {
                    let map = &mut packed.maps[start as usize..][..len as usize];
                    let present = |entry: u32| entry != ABSENT;
                    if let Some(other) =
                        (1..map.len()).find(|r| present(map[*r]) && map[*r] != map[0])
                        && present(map[0])
                    {
                        map.swap(0, other);
                        return true;
                    }
                }
                false
            }
            2 => {
                for (array, placed) in packed.arrays.iter_mut().zip(&placed) {
                    for term in array.terms.wide() {
                        if term.tag & 3 != KIND_OWN {
                            continue;
                        }
                        let Some(at) = placed.iter().position(|k| *k == term.cell as usize) else {
                            continue;
                        };
                        if placed.len() > 1 {
                            term.cell = small(placed[(at + 1) % placed.len()]);
                            return true;
                        }
                    }
                }
                false
            }
            3 => {
                for array in &mut packed.arrays {
                    let terms = array.terms.wide();
                    let links: Vec<usize> = (0..terms.len())
                        .filter(|t| chunk_link(&terms[*t]))
                        .collect();
                    let Some(&first) = links.first() else {
                        continue;
                    };
                    let (tag, map) = (terms[first].tag, terms[first].map);
                    if let Some(&other) = links
                        .iter()
                        .find(|t| terms[**t].tag == tag && terms[**t].map != map)
                    {
                        terms[first].map = terms[other].map;
                        terms[other].map = map;
                        return true;
                    }
                }
                false
            }
            _ => {
                for array in &mut packed.arrays {
                    let terms = array.terms.wide();
                    for i in 0..array.lin_ends.len() {
                        let lin = span(&array.lin_ends, i);
                        if lin.len() > 1 && chunk_link(&terms[lin.end - 1]) {
                            terms.remove(lin.end - 1);
                            for end in &mut array.lin_ends[i..] {
                                *end -= 1;
                            }
                            return true;
                        }
                    }
                }
                false
            }
        }
    }

    /// Readers of the builder's form itself (tools and expansions that take
    /// whole rows by reference) run on an unpacked circuit only.
    pub(super) fn require_builder_templates(&self) {
        assert!(
            self.packed.is_none(),
            "{}: packed templates have no builder rows",
            self.label
        );
    }

    /// Template rows of array `a`.
    pub(super) fn template_rows(&self, a: usize) -> usize {
        match &self.packed {
            Some(packed) => packed.rows(a),
            None => self.arrays[a].rows.len(),
        }
    }

    /// Terms of matrix `mat` of declared row `j` of array `a`.
    pub(super) fn template_len(&self, a: usize, j: usize, mat: usize) -> usize {
        match &self.packed {
            Some(packed) => packed.row_lin(a, j, mat).len(),
            None => self.arrays[a].rows[j][mat].len(),
        }
    }

    /// Term `t` of matrix `mat` of declared row `j` of array `a`.
    pub(super) fn template_term(
        &self,
        a: usize,
        j: usize,
        mat: usize,
        t: usize,
    ) -> TermView<'_, F> {
        match &self.packed {
            Some(packed) => {
                let array = &packed.arrays[a];
                assert!(mat < 3);
                let range = span(&array.lin_ends, 3 * j + mat);
                assert!(t < range.len());
                packed.view(array.terms.get(range.start + t))
            }
            None => TermView::of(&self.arrays[a].rows[j][mat][t]),
        }
    }

    /// Declared row `j` of array `a` in the builder's form.
    pub(super) fn template_row(&self, a: usize, j: usize) -> Cow<'_, [Lin<F>; 3]> {
        match &self.packed {
            Some(packed) => Cow::Owned(std::array::from_fn(|mat| {
                packed.lin(packed.row_lin(a, j, mat))
            })),
            None => Cow::Borrowed(&self.arrays[a].rows[j]),
        }
    }

    /// Lookups of array `a`.
    pub(super) fn template_lookups(&self, a: usize) -> usize {
        match &self.packed {
            Some(packed) => packed.lookups(a),
            None => self.arrays[a].lookups.len(),
        }
    }

    /// The table id of lookup `lj` of array `a`.
    pub(super) fn lookup_id(&self, a: usize, lj: usize) -> u32 {
        match &self.packed {
            Some(packed) => packed.lookup_id(a, lj),
            None => self.arrays[a].lookups[lj].0,
        }
    }

    /// The linear combinations of the tuple of lookup `lj` of array `a`.
    pub(super) fn lookup_width(&self, a: usize, lj: usize) -> usize {
        match &self.packed {
            Some(packed) => packed.width(a, lj),
            None => self.arrays[a].lookups[lj].1.len(),
        }
    }

    /// The value of linear combination `k` of that tuple at instance `i`,
    /// from `w` ([`Self::eval_w`] over either form; nothing is allocated).
    pub(super) fn lookup_value<W: Cells<F> + ?Sized>(
        &self,
        w: &W,
        a: usize,
        lj: usize,
        k: usize,
        i: usize,
    ) -> F {
        let Some(packed) = &self.packed else {
            return self.eval_w(w, a, &self.arrays[a].lookups[lj].1[k], i);
        };
        let r = i & ((1 << self.arrays[a].rho) - 1);
        packed
            .tuple_lin(a, lj, k)
            .map(|term| {
                let term = packed.view(term);
                match term.src {
                    SrcView::One => term.coef.at(r),
                    src => self
                        .ypos_view(a, src, i)
                        .map_or(F::ZERO, |y| term.coef.at(r) * w.cell(y)),
                }
            })
            .sum()
    }

    /// Terms of the compressed tuple row of lookup `lj` of array `a`: its
    /// table tag, then the tuple's terms.
    pub(super) fn lookup_row_len(&self, a: usize, lj: usize) -> usize {
        1 + match &self.packed {
            Some(packed) => packed.tuple_len(a, lj),
            None => self.arrays[a].lookups[lj]
                .1
                .iter()
                .map(Vec::len)
                .sum::<usize>(),
        }
    }

    /// Term `t` of the compressed tuple row of lookup `lj` of array `a`
    /// ([`tuple_term`]).
    pub(super) fn lookup_row_term(
        &self,
        a: usize,
        lj: usize,
        t: usize,
    ) -> (TermView<'_, F>, Factor) {
        match &self.packed {
            Some(packed) => {
                if t == 0 {
                    return (
                        TermView::ones(SrcView::One),
                        Factor::AlphaMinus(packed.lookup_id(a, lj) as u64 + 1),
                    );
                }
                let (term, k) = packed.tuple_term(a, lj, t - 1);
                (term, Factor::NegBeta(k + 1))
            }
            None => {
                let (tid, tuple) = &self.arrays[a].lookups[lj];
                tuple_term(t, *tid, tuple)
            }
        }
    }

    /// The tuple of lookup `lj` of array `a` in the builder's form.
    pub(super) fn lookup_tuple(&self, a: usize, lj: usize) -> Cow<'_, [Lin<F>]> {
        match &self.packed {
            Some(packed) => Cow::Owned(
                (0..packed.width(a, lj))
                    .map(|k| packed.lin(packed.tuple_lin(a, lj, k)))
                    .collect(),
            ),
            None => Cow::Borrowed(&self.arrays[a].lookups[lj].1),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_term_lists_promote_at_each_word_boundary_and_preserve_order() {
        let limit = u32::from(u16::MAX);
        let small = PackedTerm {
            tag: limit,
            cell: 7,
            coef: 11,
            map: limit,
        };
        let other = PackedTerm { tag: 3, ..small };
        for wide in [
            PackedTerm {
                tag: limit + 1,
                ..small
            },
            PackedTerm {
                cell: limit + 1,
                ..small
            },
            PackedTerm {
                coef: limit + 1,
                ..small
            },
            PackedTerm {
                map: u32::MAX,
                ..small
            },
        ] {
            let mut terms = TermList::default();
            terms.reserve_exact(3);
            terms.push(small);
            terms.push(other);
            terms.set(1, small);
            terms.shrink_to_fit();
            assert!(matches!(terms, TermList::Narrow(_)));
            assert_eq!(terms.heap_bytes(), 16);
            terms.set(1, wide);
            terms.push(other);
            assert!(matches!(terms, TermList::Wide(_)));
            assert_eq!(terms.iter(0..3).collect::<Vec<_>>(), [small, wide, other]);

            let mut appended = TermList::default();
            appended.push(other);
            appended.push(wide);
            appended.set(0, small);
            assert_eq!(appended.iter(0..2).collect::<Vec<_>>(), [small, wide]);
        }
    }

    type Fv = iroha_pasta::Fp;

    fn same_view(packed: TermView<'_, Fv>, built: TermView<'_, Fv>, n: usize) {
        match (packed.src, built.src) {
            (SrcView::One, SrcView::One) => {}
            (SrcView::Own(a), SrcView::Own(b)) => assert_eq!(a, b),
            (
                SrcView::Link {
                    array: a,
                    cell: ka,
                    map: ma,
                },
                SrcView::Link {
                    array: b,
                    cell: kb,
                    map: mb,
                },
            ) => {
                assert_eq!((a, ka, ma.len(n)), (b, kb, mb.len(n)));
                for r in 0..ma.len(n) {
                    assert_eq!(ma.at(r), mb.at(r));
                }
            }
            (SrcView::All { array: a, cell: ka }, SrcView::All { array: b, cell: kb }) => {
                assert_eq!((a, ka), (b, kb))
            }
            _ => panic!("a term's source kind"),
        }
        let (CoefView::Slice(packed), CoefView::Slice(built)) = (packed.coef, built.coef) else {
            panic!("a declared term's own coefficients")
        };
        assert_eq!(packed, built);
    }

    fn same_lin(packed: &Lin<Fv>, built: &Lin<Fv>) {
        assert_eq!(packed.len(), built.len());
        for (p, b) in packed.iter().zip(built) {
            assert_eq!(p.src, b.src);
            assert_eq!(p.coef, b.coef);
        }
    }

    /// Every reader returns the builder's rows and tuples: equal coefficient
    /// vectors and maps are stored once (shared or owned), absent map entries
    /// and empty combinations survive, an array without rows stays empty, and
    /// a tuple term names its combination.
    #[test]
    fn packed_rows_and_tuples_read_back_as_built() {
        let coef = |v: &[u64]| -> Coefficients<Fv> { v.iter().map(|x| Fv::from(*x)).collect() };
        let shared = Coefficients::Shared(vec![Fv::from(3), Fv::from(4)].into());
        let term = |src: Src, coef: &Coefficients<Fv>| Term {
            src,
            coef: coef.clone(),
        };
        let link = |array: usize, cell: usize, map: &[Option<usize>]| Src::Link {
            array,
            cell,
            map: map.to_vec(),
        };
        let array = |rows: Vec<[Lin<Fv>; 3]>, lookups: Vec<(u32, Vec<Lin<Fv>>)>| Array {
            name: "packed fixture",
            family: 0,
            rho: 1,
            r_count: 2,
            fixed: false,
            lookups,
            widths: vec![255],
            rows,
            values: vec![],
        };
        let mut arrays = vec![
            array(
                vec![
                    [
                        vec![
                            term(Src::Own(0), &coef(&[1, 1])),
                            term(link(2, 0, &[Some(1), None]), &coef(&[3, 4])),
                        ],
                        vec![],
                        vec![term(Src::All { array: 2, cell: 1 }, &coef(&[1]))],
                    ],
                    [
                        vec![term(Src::One, &shared)],
                        vec![term(link(2, 1, &[Some(1), None]), &shared)],
                        vec![term(link(0, 0, &[None, Some(0)]), &coef(&[1, 1]))],
                    ],
                ],
                vec![
                    (
                        7,
                        vec![
                            vec![term(Src::Own(0), &coef(&[1, 1]))],
                            vec![],
                            vec![
                                term(link(2, 0, &[Some(1), None]), &shared),
                                term(Src::One, &coef(&[5, 6])),
                            ],
                        ],
                    ),
                    (9, vec![]),
                ],
            ),
            array(vec![], vec![]),
            array(
                vec![[vec![], vec![term(Src::Own(1), &coef(&[0, 9]))], vec![]]],
                vec![(11, vec![vec![term(Src::Own(1), &shared)]])],
            ),
        ];
        let rows: Vec<Vec<[Lin<Fv>; 3]>> = arrays.iter().map(|a| a.rows.clone()).collect();
        let lookups: Vec<Vec<(u32, Vec<Lin<Fv>>)>> =
            arrays.iter().map(|a| a.lookups.clone()).collect();
        let packed = PackedTemplates::pack(&mut arrays);
        assert!(
            arrays
                .iter()
                .all(|a| a.rows.is_empty() && a.lookups.is_empty())
        );
        // [1, 1], [3, 4] (owned and shared alike), [1], [5, 6], [0, 9]; the
        // two maps.
        assert_eq!(packed.coefs.len(), 5);
        assert!(packed.pool.is_none());
        assert_eq!(packed.map_spans.len(), 2);
        assert_eq!(packed.census()[0], 11);
        let n = 2;
        for (a, rows) in rows.iter().enumerate() {
            assert_eq!(packed.rows(a), rows.len());
            for (j, row) in rows.iter().enumerate() {
                for mat in 0..3 {
                    let stored = packed.row_lin(a, j, mat);
                    same_lin(&packed.lin(stored.clone()), &row[mat]);
                    assert_eq!(stored.len(), row[mat].len());
                    for (t, built) in row[mat].iter().enumerate() {
                        same_view(
                            packed.view(stored.clone().nth(t).unwrap()),
                            TermView::of(built),
                            n,
                        );
                    }
                }
            }
        }
        for (a, lookups) in lookups.iter().enumerate() {
            assert_eq!(packed.lookups(a), lookups.len());
            for (lj, (tid, tuple)) in lookups.iter().enumerate() {
                assert_eq!(packed.lookup_id(a, lj), *tid);
                assert_eq!(packed.width(a, lj), tuple.len());
                for (k, built) in tuple.iter().enumerate() {
                    same_lin(&packed.lin(packed.tuple_lin(a, lj, k)), built);
                }
                let terms: usize = tuple.iter().map(Vec::len).sum();
                assert_eq!(packed.tuple_len(a, lj), terms);
                // The builder's compressed tuple row, term by term.
                for t in 1..=terms {
                    let (built, factor) = tuple_term(t, *tid, tuple);
                    let (view, k) = packed.tuple_term(a, lj, t - 1);
                    same_view(view, built, n);
                    assert!(matches!(factor, Factor::NegBeta(e) if e == k + 1));
                }
            }
        }
    }

    /// Packing holds no second copy of what it packs: over the builder form
    /// it replaces, this thread's allocation rises by no more than the
    /// store's own lists, one array's packed rows (each array's are
    /// allocated as its own builder rows are freed), the maps and the pass's
    /// tables. A coefficient vector is copied into its shared allocation
    /// once, as its builder buffer is freed, and a duplicate never. The
    /// pass ends far below where it began.
    #[test]
    fn packing_allocates_only_its_index_arrays_over_the_builder_form() {
        let n = 32usize;
        let shared: Vec<Coefficients<Fv>> = (0..4u64)
            .map(|s| Coefficients::Shared((0..n as u64).map(|r| Fv::from(100 + s + r)).collect()))
            .collect();
        let owned = |seed: u64| -> Coefficients<Fv> {
            (0..n as u64).map(|r| Fv::from(seed % 7 + r)).collect()
        };
        let map = |shift: usize| -> Vec<Option<usize>> {
            (0..n)
                .map(|r| (r % 5 != 0).then_some((r + shift) % n))
                .collect()
        };
        let mut arrays: Vec<Array<Fv>> = (0..200usize)
            .map(|a| Array {
                name: "packing fixture",
                family: 0,
                rho: 5,
                r_count: n,
                fixed: false,
                lookups: (0..4usize)
                    .map(|l| {
                        (
                            l as u32,
                            vec![vec![Term {
                                src: Src::Own(l),
                                coef: owned((a + l) as u64),
                            }]],
                        )
                    })
                    .collect(),
                widths: vec![255; 4],
                rows: (0..20usize)
                    .map(|j| {
                        std::array::from_fn(|mat| {
                            vec![
                                Term {
                                    src: Src::Own(mat),
                                    coef: owned((a + j + mat) as u64),
                                },
                                Term {
                                    src: Src::Link {
                                        array: (a + 1) % 200,
                                        cell: j % 4,
                                        map: map((a + j) % 3),
                                    },
                                    coef: shared[(a + j + mat) % 4].clone(),
                                },
                                Term {
                                    src: Src::One,
                                    coef: owned(j as u64),
                                },
                            ]
                        })
                    })
                    .collect(),
                values: vec![],
            })
            .collect();
        drop(shared);
        let (packed, peak, net) =
            crate::prof::counted::thread_peak(|| PackedTemplates::pack(&mut arrays));
        let [terms, coefs, coef_bytes, maps, map_bytes] = packed.census();
        assert_eq!(terms, 200 * (20 * 9 + 4));
        // Seven owned patterns and four shared ones; three maps.
        assert_eq!((coefs, maps), (11, 3));
        // Everything but the coefficient vectors and the terms; then one
        // array's terms (180 of its rows, 4 of its tuples).
        let list_bytes = packed.heap_bytes() - coef_bytes - terms * 8;
        let one_array = (180 + 4) * 8;
        // (Lists grow by doubling; a hash table holds its old and its new
        // buckets while it grows; one vector is in two buffers while copied.)
        let pass_tables = map_bytes + (coefs + maps) * 256 + (64 << 10);
        assert!(
            (peak as u128) <= list_bytes + one_array + pass_tables,
            "packing rose {peak} B over the builder form; its own lists are {list_bytes} B"
        );
        // 36,800 builder terms of 64 B alone are 2.4 MB; their buffers and
        // maps several times that.
        assert!(
            net < -(4 << 20),
            "packing freed the builder form: net {net} B"
        );
    }
}
