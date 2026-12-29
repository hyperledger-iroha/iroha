import FastpqSealedRecord
import FastpqIteratorOrigin

/-! Current and undo projections for the native sealed commitment read.
Undo rows include explicit tombstones. The map operations below model
normally completed edits to operable cursors and paired checkpoint
application. TODO: verify native tree edits, acquisitions, lifetimes,
allocation and unwind guards. -/
-- Rust: crates/mv/src/storage.rs::pub fn get_before_block<Q>(
-- Rust: crates/mv/src/storage.rs::fn record_touch(
-- Rust: crates/mv/src/storage.rs::fn apply_edited(
-- Rust: crates/mv/src/storage/acquisition.rs::if mode == BlockMode::Replace
-- Rust: crates/mv/src/storage/frozen_read.rs::pub fn get_before_block<Q>(
-- Rust: crates/iroha_core/src/state/block_field/read.rs::pub fn get_before_block<Q>(
-- Rust: crates/iroha_core/src/tx.rs::pub(crate) fn authenticated_signed_replay_alias(
namespace Fastpq.Security.SealedView
open NoritoProof (Bytes)
open SealedRecord (World Pending)
set_option maxRecDepth 8192
set_option maxHeartbeats 550000

abbrev Row := Bytes × Option Bytes

structure State where
  current : World
  undo : List Row

def put (w : World) (kv : Row) : World := fun k =>
  if k = kv.1 then kv.2 else w k

def previous : List Row → Bytes → Option (Option Bytes)
  | [], _ => none
  | r :: rows, k => if k = r.1 then some r.2 else previous rows k

def before (s : State) : World := fun k =>
  match previous s.undo k with
  | none => s.current k
  | some old => old

def record (s : State) (k : Bytes) :=
  if (previous s.undo k).isSome then s.undo else (k,s.current k) :: s.undo

def write (s : State) (kv : Row) : State := ⟨put s.current kv,record s kv.1⟩

def Clean (s : State) := (s.undo.map Prod.fst).Nodup

/-- Insert and delete both retain the first old value, even when absent. -/
theorem preimage (s : State) (kv : Row) : before (write s kv) = before s := by
  funext k
  by_cases h : k = kv.1
  · subst k
    cases hit : previous s.undo kv.1 <;>
      simp [before,write,record,hit,show ∀ v, previous ((kv.1,v)::s.undo) kv.1 = some v by
        intro v; simp [previous]]
  · cases hit : previous s.undo kv.1 <;> simp [before,write,put,h,record,hit,previous]

private theorem untouched (rows : List Row) (k : Bytes) :
    previous rows k = none ↔ k ∉ rows.map Prod.fst := by
  induction rows with
  | nil => simp [previous]
  | cons kv rows ih =>
    by_cases h : k = kv.1
    · simp [previous,h]
    · simp only [previous,h,↓reduceIte,List.map_cons,List.mem_cons,false_or,ih]

theorem clean_write {s : State} (ok : Clean s) (kv : Row) : Clean (write s kv) := by
  unfold Clean write record
  cases h : previous s.undo kv.1 with
  | none => exact List.nodup_cons.mpr ⟨(untouched ..).mp h,ok⟩
  | some x => exact ok

inductive Edit where
  | direct (change : Row)
  | child (changes : List Row) (apply : Bool)

def step (s : State) : Edit → State
  | .direct kv => write s kv
  | .child changes accept =>
    let privateRoots := changes.foldl write s
    if accept then privateRoots else s

def run (s : State) (edits : List Edit) := edits.foldl step s

private theorem folded {P : State → Prop} {α} (f : State → α → State)
    (preserve : ∀ s x, P s → P (f s x)) (s : State) (xs : List α) (base : P s) :
    P (xs.foldl f s) := by
  induction xs generalizing s with
  | nil => exact base
  | cons x xs ih => exact ih _ (preserve s x base)

private theorem invariant {P : State → Prop} (stable : ∀ s kv, P s → P (write s kv))
    (s : State) (edits : List Edit) (base : P s) : P (run s edits) := by
  apply folded step _ s edits base
  intro old edit h
  cases edit with
  | direct kv => exact stable old kv h
  | child changes accept => cases accept with
    | false => exact h
    | true => exact folded write stable old changes h

theorem stable (s : State) (edits : List Edit) : before (run s edits) = before s :=
  invariant (P := fun x => before x = before s) (fun old kv h => (preimage old kv).trans h)
    s edits rfl

theorem clean_run {s : State} (ok : Clean s) (edits : List Edit) : Clean (run s edits) :=
  invariant (P := Clean) (fun _ kv h => clean_write h kv) s edits ok

/-- A replacement walks every prior undo entry before clearing undo.
The proof is independent of the tree's traversal order. -/
def acquire (s : State) (replace : Bool) : State :=
  ⟨if replace then s.undo.foldl put s.current else s.current,[]⟩

private theorem unchanged (w : World) (rows : List Row) (k : Bytes)
    (absent : k ∉ rows.map Prod.fst) : rows.foldl put w k = w k := by
  induction rows generalizing w with
  | nil => rfl
  | cons a xs ih =>
    simp only [List.map_cons,List.mem_cons,not_or] at absent
    rw [List.foldl_cons,ih _ absent.2]
    simp [put,absent.1]

private theorem restore (w : World) (rows : List Row) (ok : (rows.map Prod.fst).Nodup) :
    rows.foldl put w = before ⟨w,rows⟩ := by
  induction rows generalizing w with
  | nil => rfl
  | cons a xs ih =>
    simp only [List.map_cons,List.nodup_cons] at ok
    rw [List.foldl_cons]
    funext k
    by_cases h : k = a.1
    · subst k
      rw [unchanged _ _ _ ok.1]
      simp [before,previous,put]
    · rw [ih _ ok.2]
      simp [before,previous,put,h]

theorem ordinary (s : State) : before (acquire s false) = s.current := rfl

theorem replacement {s : State} (ok : Clean s) : before (acquire s true) = before s :=
  restore s.current s.undo ok

theorem baseline (initial : World) (a b : List Edit) :
    before (run (acquire (run ⟨initial,[]⟩ a) true) b) = initial := by
  rw [stable,replacement (clean_run (by simp [Clean]) a),stable]; rfl

def read (s : State) (x : LedgerReveal.Input) (permit : Bool) (mode : LedgerReveal.Encoding) :=
  SealedRecord.lookup (before s) x.commitment permit mode

theorem alias {s : State} {edits : List Edit} {pub act x p}
    (ok : IteratorOrigin.translate pub = some act)
    (mem : IteratorOrigin.Entry.reveal x (read (run s edits) x true .ready) ∈ pub.entries)
    (record : before s (SealedRecord.key x.commitment) = some (SealedRecord.encode p))
    (valid : SealedRecord.Valid p)
    {e fields} (wire : SignedWire.decode x.wire = some e)
    (parsed : PayloadWire.parse e.payload = some fields)
    (eligible : LedgerReveal.eligible pub.height (SealedRecord.payload p) fields)
    (computed : LedgerReveal.compute p.network x.wire x.salt p.deadline = p.commitment)
    (same : p.commitment = x.commitment) :
    LedgerHistory.signed e.payload ∈ LedgerHistory.keys act.block := by
  apply IteratorOrigin.alias ok mem wire parsed _ eligible computed same
  rw [read,stable]
  exact SealedRecord.found.mpr ⟨rfl,rfl,p,record,valid,rfl⟩

end Fastpq.Security.SealedView
