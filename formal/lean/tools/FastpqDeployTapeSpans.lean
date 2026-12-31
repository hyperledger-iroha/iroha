import FastpqDeployTapeWalk
import FastpqDeployTapeWindow

/-! Prepare the compact sequence in the second field of a bare tape.
Each row is fetched from the original sequence bytes at its prepared
span. The bounds on individual operations and the 32-bit count imply
the complete table fits the 64-bit indexing arithmetic. The table proof
assumes the caller can reserve storage and charge the traversal. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::impl DecodeField<1, Vec<FastpqExecutionEffectV1>> for PendingFastpqEffectsDecodeV1 {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::if prepared.used() != bytes.len() || prepared.len() > self.max_effects {
-- Rust: crates/norito/src/core/prepared_sequence.rs::fn fill_charged_spans(
-- Rust: crates/norito/src/core/prepared_sequence.rs::pub fn decode_elements<T, E>(
-- Rust: crates/norito/src/core/prepared_sequence.rs::let element = span.get(self.bytes)?;
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read/decode.rs::impl DecodeField<5, Vec<FastpqExecutionEffectsV1>> for SourceDestination {
namespace Fastpq.Security.DeployTapeSpans
open NoritoProof (Bytes digits)
open DeployArchiveWire (Span spans spanIndex spanCount area prepare sourceSpan)
open CompactFields (wrap pack sequence)
open StatementBinding (field)
open TransferWire (written triple extend enough)
open FundedTape (Quantity Values Effect Op)
open EffectTape (Data)
open DeployArchiveRead (Full Tape Media bytes)
set_option maxHeartbeats 600000
set_option maxRecDepth 8192

private theorem compact {b : Bytes} (small : b.length < 2^64) : field b = wrap b := by
  have a := extend (enough b.length) (by omega) (show b.length+1 ≤ b.length+10 by omega)
  have c := extend (show b.length < 128^10 by omega) (by decide)
    (show 10 ≤ b.length+10 by omega)
  rw [field,wrap,a,c]

private theorem short {b : Bytes} {n : Nat} (lim : b.length ≤ n) (fit : n < 128) :
    (field b).length ≤ 1+n := by
  rw [field,List.length_append,digits]
  simp only [show b.length < 128 by omega,↓reduceIte,List.length_cons,List.length_nil]
  omega

private theorem medium {b : Bytes} {n : Nat} (lim : b.length ≤ n) (fit : n < 128^2) :
    (field b).length ≤ 2+n := by
  have a := extend (enough b.length) (by omega) (show b.length+1 ≤ b.length+2 by omega)
  have c := extend (show b.length < 128^2 by omega) (by decide)
    (show 2 ≤ b.length+2 by omega)
  rw [field,List.length_append,a,← c]
  have h : (digits 2 b.length).length ≤ 2 := by
    rw [digits]
    split
    · exact Nat.le_succ _
    · rw [List.length_cons,digits]
      split <;> exact Nat.le_refl _
  omega

private theorem widths (k n : Nat) : EffectQuantity.width k n ≤ k := by
  induction k generalizing n with
  | zero => exact Nat.le_refl _
  | succ k ih =>
    rw [EffectQuantity.width]
    split
    · exact Nat.zero_le _
    · exact Nat.succ_le_succ (ih _)

private theorem quantity (q : Quantity) : (field (EffectQuantity.body q)).length ≤ 75 := by
  let d := EffectQuantity.decimal q
  have width : d.width ≤ 64 := widths 64 _
  have signed : (DecoderRefinement.writeLE 4 d.width ++
      DecoderRefinement.writeLE d.width d.mantissa).length ≤ 68 := by
    rw [List.length_append,written,written]
    omega
  have scale : (DecoderRefinement.writeLE 4 d.scale).length ≤ 4 := by simp [written]
  apply short (n := 74) _ (by decide)
  rw [EffectQuantity.body,TransferWire.decimal,List.length_append]
  exact Nat.add_le_add (short signed (by decide)) (short scale (by decide))

private theorem quantities (v : Values) : (EffectWire.quantities v).length ≤ 375 := by
  simp only [EffectWire.quantities,triple,List.length_append]
  exact Nat.add_le_add (quantity _) (Nat.add_le_add (quantity _)
    (Nat.add_le_add (quantity _) (Nat.add_le_add (quantity _) (quantity _))))

private theorem balance (i : SourceAdmission.Hash) (k : GrantLookup.Key) :
    (field (PortKey.balance i k)).length ≤ 144 := by
  apply medium (n := 142) _ (by decide)
  rw [PortKey.balance_size]
  split <;> decide

private theorem payload (op : Op) : (EffectWire.payload op).length ≤ 663 := by
  cases op with
  | transfer i l j r v =>
    rw [EffectWire.payload,List.length_append,List.length_append]
    exact Nat.add_le_add (balance i l) (Nat.add_le_add (balance j r) (quantities v))
  | mint i k v | burn i k v =>
    rw [EffectWire.payload,List.length_append]
    exact Nat.le_trans (Nat.add_le_add (balance i k) (quantities v)) (by decide)
  | retire a =>
    rw [EffectWire.payload,FundedKey.name_size]
    decide

/-- The largest operation has two scoped balances and five signed
64-byte mantissas. This is a wire bound, independent of the Vec stride. -/
theorem rowSize (e : Effect) : (EffectWire.body e).length ≤ 742 := by
  have tag : (EffectWire.kind e.op).length ≤ 669 := by
    rw [EffectWire.kind,List.length_append,written]
    exact Nat.add_le_add_left (medium (payload _) (by decide)) _
  have left : e.authority.toList.length ≤ 32 := by simp
  have right : e.purpose.toList.length ≤ 32 := by simp
  have ordinal : (DecoderRefinement.writeLE 4 e.ordinal.toNat).length ≤ 4 := by simp [written]
  simp only [EffectWire.body,triple,List.length_append]
  exact Nat.add_le_add (short ordinal (by decide))
    (Nat.add_le_add (short left (by decide)) (Nat.add_le_add (short right (by decide))
      (medium tag (by decide))))

theorem records (es : List Effect) :
    EffectTape.records es = pack (es.map EffectWire.body) ∧
    (EffectTape.records es).length ≤ 744 * es.length := by
  induction es with
  | nil => exact ⟨rfl,Nat.le_refl _⟩
  | cons e es ih =>
    have bound := rowSize e
    have len := medium bound (by decide)
    constructor
    · rw [EffectTape.records,List.map_cons,compact (b := EffectWire.body e) (by omega),ih.1]
      rfl
    · rw [EffectTape.records,List.length_append,List.length_cons]
      have := ih.2
      omega

theorem encoded (es : List Effect) :
    EffectTape.sequence es = sequence (es.map EffectWire.body) := by
  rw [EffectTape.sequence,sequence,List.length_map,(records es).1]

theorem fits (es : List Effect) (small : es.length < 2^32) :
    (EffectTape.sequence es).length < 2^64 := by
  rw [EffectTape.sequence,List.length_append,written]
  have := (records es).2
  omega

structure Table where
  source : Bytes
  entries : List Span
  used : Nat

/-- The input is a bare tape, including its first context field. A
prepared table covering only a prefix of the sequence is refused. -/
def table (payload : Bytes) : Option Table := do
  let [_,source] ← DeployTapeWalk.fields 2 payload | none
  let (entries,used) ← prepare source
  if used = source.length then some ⟨source,entries,used⟩ else none

def collect (source : Bytes) : List Span → Option (List Bytes)
  | [] => some []
  | s :: ss => do
    let b ← s.get source
    return b :: (← collect source ss)

def rows (payload : Bytes) : Option (List Bytes) := do
  let p ← table payload
  collect p.source p.entries

def locate (payload : Bytes) (j : Nat) : Option Span := do
  let p ← table payload
  let s ← p.entries[j]?
  return s.shift (payload.length - p.source.length)

private theorem collected {ss : List Span} {xs : List Bytes} {source : Bytes}
    (count : ss.length = xs.length)
    (get : ∀ (i : Nat) (b : Bytes), xs[i]? = some b →
      (ss[i]?).bind (fun s : Span => s.get source) = some b) :
    collect source ss = some xs := by
  induction ss generalizing xs with
  | nil =>
    cases xs with
    | nil => rfl
    | cons => contradiction
  | cons s ss ih =>
    cases xs with
    | nil => contradiction
    | cons x xs =>
      have one : s.get source = some x := get 0 x rfl
      have rest : collect source ss = some xs :=
        ih (Nat.succ.inj count) (fun i b hit => get (i+1) b hit)
      simp only [collect,one,bind,Option.bind_some,rest]
      rfl

variable {bs : Bytes} {d : Data} {j : Nat} {e : Effect}

/-- The checked count and the original sequence length determine every
entry, including the empty table with its eight-byte count. -/
theorem prepared (ok : EffectTape.read bs = some d) :
    table bs = some ⟨EffectTape.sequence d.effects,spans 8 (d.effects.map EffectWire.body),
      (EffectTape.sequence d.effects).length⟩ := by
  obtain ⟨valid,rfl⟩ := EffectTape.read_iff.mp ok
  have fit := fits d.effects valid.1
  have pair : DeployTapeWalk.fields 2 (EffectTape.body d) =
      some [EffectContext.body d.context,EffectTape.sequence d.effects] := by
    simpa only [EffectTape.body,List.flatMap_cons,List.flatMap_nil,List.append_nil,
      List.length_cons,List.length_nil,Nat.reduceAdd] using
      DeployTapeWalk.many [EffectContext.body d.context,EffectTape.sequence d.effects]
  have result : prepare (EffectTape.sequence d.effects) =
      some (spans 8 (d.effects.map EffectWire.body),(EffectTape.sequence d.effects).length) := by
    rw [encoded] at fit ⊢
    exact DeployArchiveWire.prepared fit
  simp only [table,pair,bind,Option.bind,result,↓reduceIte]

theorem members (ok : EffectTape.read bs = some d) :
    rows bs = some (d.effects.map EffectWire.body) := by
  simp only [rows,prepared ok,bind,Option.bind_some]
  apply collected (spanCount _ _)
  intro i b hit
  rw [spanIndex hit,Option.bind_some,encoded]
  exact sourceSpan hit

theorem indexed (ok : EffectTape.read bs = some d) (hit : d.effects[j]? = some e) :
    (rows bs).bind (·[j]?) = some (EffectWire.body e) := by
  simp only [members ok,Option.bind_some,List.getElem?_map,hit,Option.map_some]

theorem agreement (ok : EffectTape.read bs = some d) : rows bs = DeployTapeWalk.rows bs := by
  rw [members ok]
  obtain ⟨valid,rfl⟩ := EffectTape.read_iff.mp ok
  exact (DeployTapeWalk.members d valid.1).symm

theorem info (ok : EffectTape.read bs = some d) :
    ∃ p, table bs = some p ∧ p.source = EffectTape.sequence d.effects ∧
    p.entries.length = d.effects.length ∧ p.used = p.source.length ∧ p.used < 2^64 := by
  exact ⟨_,prepared ok,rfl,by rw [spanCount,List.length_map],rfl,
    fits d.effects (EffectTape.read_iff.mp ok).1.1⟩

theorem position (ok : EffectTape.read bs = some d) (hit : d.effects[j]? = some e) :
    let s := area 8 (d.effects.map EffectWire.body) j (EffectWire.body e)
    (table bs).bind (fun p => p.entries[j]?) = some s ∧
    s.get (EffectTape.sequence d.effects) = some (EffectWire.body e) := by
  have row : (d.effects.map EffectWire.body)[j]? = some (EffectWire.body e) := by
    simp only [List.getElem?_map,hit,Option.map_some]
  rw [prepared ok,Option.bind_some]
  exact ⟨spanIndex row _,by rw [encoded];exact sourceSpan row⟩

private theorem shifted (s : Span) (a b : Bytes) :
    (s.shift a.length).get (a ++ b) = s.get b := by
  simp only [Span.get,Span.shift,List.length_append,← List.drop_drop,List.drop_left,
    Nat.add_le_add_iff_left,Nat.add_sub_add_left]

/-- A callback can borrow the same original bytes directly from the
bare tape, after shifting the indexed span past both field prefixes. -/
theorem original (ok : EffectTape.read bs = some d) (hit : d.effects[j]? = some e) :
    (locate bs j).bind (fun s => s.get bs) = some (EffectWire.body e) := by
  obtain ⟨index,get⟩ := position ok hit
  rw [prepared ok,Option.bind_some] at index
  simp only [locate,prepared ok,bind,Option.bind_some,index,pure]
  let seq := EffectTape.sequence d.effects
  let pre := field (EffectContext.body d.context) ++ digits (seq.length+1) seq.length
  have form : bs = pre ++ seq := by
    rw [(EffectTape.read_iff.mp ok).2]
    simp only [EffectTape.body,pre,seq,field,List.append_assoc]
  rw [form,List.length_append,Nat.add_sub_cancel,shifted]
  exact get

def select (payload : Bytes) (j : Nat) (k : Fin 5) : Option Bytes := do
  let xs ← rows payload
  let b ← xs[j]?
  DeployTapeWalk.slot b k

theorem selection (ok : EffectTape.read bs = some d) (j : Nat) (k : Fin 5) :
    select bs j k = DeployTapeWalk.select bs j k := by
  rw [select,agreement ok]
  rfl

variable {P : Type} [DecidableEq P] {c : DeployArchiveRecord.Context P}
  {r : Full} {lim : DeployArchiveRecord.Limits} {file : Media} {t : Tape} {i : Nat}

theorem borrowed (ok : DeployArchiveRead.recover c lim file = some r)
    (hit : r.tapes[i]? = some t) :
    (DeployTapeWindow.tape file.raw i).bind rows = some (t.effects.map EffectWire.body) := by
  obtain ⟨source,read⟩ := DeployTapeWindow.borrowed ok hit
  rw [source,Option.bind_some]
  exact members read

theorem fromFile (ok : DeployArchiveRead.recover c lim file = some r)
    (hit : r.tapes[i]? = some t) (row : t.effects[j]? = some e) :
    (DeployTapeWindow.tape file.raw i).bind (fun b =>
      (locate b j).bind (fun s => s.get b)) = some (EffectWire.body e) := by
  obtain ⟨source,read⟩ := DeployTapeWindow.borrowed ok hit
  rw [source,Option.bind_some]
  exact original read row

#print axioms rowSize
#print axioms records
#print axioms encoded
#print axioms fits
#print axioms prepared
#print axioms members
#print axioms indexed
#print axioms agreement
#print axioms info
#print axioms position
#print axioms original
#print axioms selection
#print axioms borrowed
#print axioms fromFile
end Fastpq.Security.DeployTapeSpans
