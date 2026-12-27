//! Conditional private lists. Views can forget the payload. For a mutating
//! consumer, retain typed numeric fields under the same guards as the count.
//! Never expose an inactive field or partially published row.

use super::super::word::PrivateList;
use super::*;
use std::rc::Rc;

impl Executor<'_, '_> {
    fn flat_sig(layout: &Layout, types: &mut Vec<PointerType>) -> Option<()> {
        match layout {
            Layout::Product(fields) => {
                for f in fields {
                    Self::flat_sig(f, types)?;
                }
            }
            Layout::Pointer(k) => types.push(*k),
            _ => return None,
        }
        Some(())
    }
    /// A private return still validates the entire ABI. Its original
    /// words are copied into the caller. Reads remain subject to the
    /// region restrictions. A public result always uses the full decoder.
    pub(super) fn validate_shape(
        &mut self,
        path: &mut Path,
        layout: &Layout,
        words: &mut dyn Iterator<Item = Word>,
    ) -> Stepped<()> {
        match layout {
            Layout::Product(fs) => {
                for f in fs {
                    self.validate_shape(path, f, words)?;
                }
            }
            Layout::List { element, capacity } => {
                let Some(word) = words.next() else {
                    return unsupported("absent list result");
                };
                if let Word::Address(Space::Region(i), 0) = word
                    && let Some(shape) = &path.regions[i].list
                {
                    let mut sig = Vec::new();
                    if Self::flat_sig(element, &mut sig).is_none()
                        || shape.fields != sig
                        || shape.written != 0
                        || path.regions[i].words.get(&8) != Some(&Word::Const(*capacity as u64))
                    {
                        return unsupported("private result shape");
                    }
                    return Ok(());
                }
                self.decode(path, layout, &mut std::iter::once(word))?;
            }
            _ => {
                self.decode(path, layout, words)?;
            }
        }
        Ok(())
    }
    /// Inspect every live field before the first seal. A zero length has
    /// no type constraint until at least one arm has a live row.
    fn private_fields(
        &mut self,
        r: &Region,
        cap: u64,
        width: usize,
    ) -> Option<(Poly, Vec<PointerType>)> {
        if let Some(shape) = r.list.as_ref() {
            if shape.fields.len() != width || shape.written != 0 {
                return None;
            }
            let Word::Number(len) = r.words.get(&0)? else {
                return None;
            };
            if upper_len(&self.machine.arena, len)? > cap as usize {
                return None;
            }
            return Some((len.clone(), shape.fields.clone()));
        }
        let Word::Const(n) = r.words.get(&0)? else {
            return None;
        };
        if *n > cap {
            return None;
        }
        let mut fields = Vec::new();
        for row in 0..*n {
            for field in 0..width {
                let Word::Handle(h) = r
                    .words
                    .get(&((2 + row as i64 * width as i64 + field as i64) * 8))?
                else {
                    return None;
                };
                let kind = match h.as_ref() {
                    Handle::Literal { kind, .. } | Handle::Scalar { kind, .. } => *kind,
                    _ => return None,
                };
                self.scalar(h, kind).ok()??;
                if row == 0 {
                    fields.push(kind);
                } else if fields[field] != kind {
                    return None;
                }
            }
        }
        Some((Poly::int(*n as i64), fields))
    }
    /// Called after private_fields has checked the header, width and
    /// live envelopes. Never reconstruct a previously erased payload.
    fn contents(
        &mut self,
        region: &Region,
        cap: u64,
        fields: &[PointerType],
    ) -> Option<Rc<Vec<Poly>>> {
        if let Some(shape) = &region.list {
            return shape.payload.clone();
        }
        let Word::Const(n) = *region.words.get(&0)? else {
            return None;
        };
        let mut items = vec![Poly::zero(); cap as usize * fields.len()];
        for (i, dst) in items.iter_mut().take(n as usize * fields.len()).enumerate() {
            let Word::Handle(h) = region.words.get(&((i + 2) as i64 * WORD))? else {
                return None;
            };
            *dst = self.scalar(h, fields[i % fields.len()]).ok()??;
        }
        Some(Rc::new(items))
    }

    /// Only an ordinary load at a concrete offset can use this rule.
    /// The exact strict inequality must hold on this path for the CURRENT
    /// count. The allocation's capacity alone says nothing about liveness.
    pub(super) fn load_slot(&mut self, path: &Path, i: usize, offset: i64) -> Stepped<Word> {
        let region = &path.regions[i];
        let Some(shape) = &region.list else {
            return unsupported("expected a private list");
        };
        let Some(payload) = &shape.payload else {
            return unsupported("sealed list payload");
        };
        if offset % WORD != 0 || offset < 16 || offset >= region.bytes || shape.written != 0 {
            return unsupported("incomplete or displaced private row");
        }
        let j = (offset / WORD - 2) as usize;
        let Some(Word::Number(len)) = region.words.get(&0) else {
            return unsupported("bad private list length");
        };
        let bound = self
            .machine
            .arena
            .lt(&Poly::int((j / shape.fields.len()) as i64), len);
        if bound != self.machine.arena.truth() && !path.state.path.contains(&bound) {
            return unsupported("unproved private row bound");
        }
        let Some(value) = payload.get(j) else {
            return unsupported("missing private field");
        };
        Ok(Word::scalar(
            shape.fields[j % shape.fields.len()],
            value.clone(),
        ))
    }

    /// Merge only existing heap regions with a matching exact allocation
    /// size. The successor receives the guarded count. Neither arm may be
    /// in the middle of publishing a row.
    pub(super) fn merge_shape(
        &mut self,
        old: &[Region],
        a: &Path,
        b: &mut Path,
        guard: FormulaId,
        flip: bool,
    ) -> Option<()> {
        for (i, o) in old.iter().enumerate() {
            let x = &a.regions[i];
            let y = &b.regions[i];
            if x == o && y == o {
                continue;
            }
            if x.access != Access::Heap
                || x.access != o.access
                || y.access != o.access
                || x.bytes != o.bytes
                || y.bytes != o.bytes
            {
                return None;
            }
            let Word::Const(cap) = *o.words.get(&8)? else {
                return None;
            };
            if cap == 0
                || cap > 64
                || x.words.get(&8) != o.words.get(&8)
                || y.words.get(&8) != o.words.get(&8)
            {
                return None;
            }
            let width = usize::try_from((o.bytes - 16) / (cap as i64 * 8)).ok()?;
            if width == 0 || width > 64 || o.bytes != 16 + width as i64 * 8 * cap as i64 {
                return None;
            }
            let (l, u) = self.private_fields(x, cap, width)?;
            let (r, v) = self.private_fields(y, cap, width)?;
            let fields = if u.is_empty() {
                v
            } else if v.is_empty() || v == u {
                u
            } else {
                return None;
            };
            if fields.is_empty() {
                return None;
            }
            let len = if flip {
                self.machine.arena.ite(guard, r, l)
            } else {
                self.machine.arena.ite(guard, l, r)
            };
            let payload = if self.machine.track_rows
                && fields
                    .iter()
                    .all(|k| matches!(k, PointerType::Int | PointerType::Quantity))
            {
                let xp = self.contents(x, cap, &fields)?;
                let yp = self.contents(y, cap, &fields)?;
                Some(Rc::new(
                    xp.iter()
                        .zip(yp.iter())
                        .map(|(p, q)| {
                            let (on, off) = if flip { (q, p) } else { (p, q) };
                            self.machine.arena.ite(guard, on.clone(), off.clone())
                        })
                        .collect(),
                ))
            } else {
                None
            };
            let region = &mut b.regions[i];
            region.words.clear();
            region.words.insert(0, Word::Number(len));
            region.words.insert(8, Word::Const(cap));
            region.list = Some(PrivateList {
                fields,
                written: 0,
                payload,
            });
        }
        Some(())
    }
    /// Never accept a displaced pointer to a previous or a future row.
    /// The store must be the next typed field of the row under construction.
    pub(super) fn write_slot(
        &mut self,
        path: &mut Path,
        i: usize,
        len: Poly,
        at: i64,
        w: &Word,
    ) -> Stepped<()> {
        let r = &mut *path.regions[i];
        let Some(shape) = &mut r.list else {
            return unsupported("bad conditional allocation");
        };
        let Some(Word::Const(cap)) = r.words.get(&8) else {
            return unsupported("bad capacity");
        };
        if r.words.get(&0) != Some(&Word::Number(len.clone()))
            || !upper_len(&self.machine.arena, &len).is_some_and(|k| k < *cap as usize)
            || at != 16 + shape.written as i64 * 8
            || shape.written >= shape.fields.len()
        {
            return unsupported("bad conditional store offset");
        }
        let Word::Handle(h) = w else {
            return unsupported("bad conditional field");
        };
        let Ok(Some(item)) = self.scalar(h, shape.fields[shape.written]) else {
            return unsupported("bad conditional field type");
        };
        if let Some(payload) = &mut shape.payload {
            // One concrete slot is selected on any valuation. Until all
            // fields and the count are stored no payload can be observed.
            let data = Rc::make_mut(payload);
            for (k, row) in data.chunks_exact_mut(shape.fields.len()).enumerate() {
                let selected = self.machine.arena.eq(&len, &Poly::int(k as i64));
                let dst = &mut row[shape.written];
                *dst = self.machine.arena.ite(selected, item.clone(), dst.clone());
            }
        }
        shape.written += 1;
        Ok(())
    }
}
