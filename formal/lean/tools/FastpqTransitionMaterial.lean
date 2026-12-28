import FastpqTransitionTree
import FastpqTransitionStatement
import FastpqTransitionLimits
import FastpqTransitionStorage

/-! Semantic checks of the source constructor and the independent borrowed
view. The constructor gets its endpoints from chronological updates. The
borrowed view compares both endpoints with independent public inputs. These
are the successful allocation paths. TransitionStorage accounts for the
two retained buffers separately. -/
namespace Fastpq.Security.TransitionMaterial
open SourceAdmission (Hash Leaf)
open TransitionStatement (Statement)
open EffectTape (Data)
open FundedTape (Result Limits)
open TransitionTree (Roots)
set_option maxHeartbeats 2000000
set_option maxRecDepth 16384

structure Product where
  out : Result
  roots : Roots

def build (leaf : Leaf) (d : Data) (p : Product) : Statement :=
  let xs := TransitionRows.rows d.effects p.out
  ⟨EffectPublic.fromLeaf leaf p.roots.oldRoot p.roots.newRoot,TransitionWire.digest xs,xs,d⟩

def tape (d : Data) : SourceAdmission.Tape FundedTape.Effect :=
  ⟨d.context.1,d.context.2,d.effects⟩

def source (leaf : Leaf) (d : Data) (l : TransitionLimits.Limits) (updates : UInt64) :=
  SourceAdmission.checkSourceLeaf (2^64-1) (tape d) (SourceAdmission.expected leaf) leaf &&
  TransitionLimits.preflight l d none && decide (2*d.effects.length ≤ updates.toNat) &&
  decide ((EffectTape.frame d).length ≤ l.cap) && decide (EffectTape.digest d = some leaf.digest)

def generate (leaf : Leaf) (d : Data) (lim : Limits) (l : TransitionLimits.Limits)
    (updates : UInt64) : Option Product :=
  if source leaf d l updates then do
    let o ← FundedTape.prepare d.effects lim
    let xs := TransitionRows.rows d.effects o
    let _ ← TransitionWire.bounded xs l.cap
    let r ← TransitionTree.derive d.effects o
    let s := build leaf d ⟨o,r⟩
    let _ ← ExactWriter.bounded TransitionStatement.domain (TransitionStatement.frame s) l.cap
    return ⟨o,r⟩
  else none

structure Made (leaf : Leaf) (d : Data) (lim : Limits) (l : TransitionLimits.Limits)
    (updates : UInt64) (p : Product) : Prop where
  matchesLeaf : SourceAdmission.Matches (2^64-1) (tape d) (SourceAdmission.expected leaf) leaf
  limits : TransitionLimits.Allowed l d
  updatesFit : 2*d.effects.length ≤ updates.toNat
  tapeFits : (EffectTape.frame d).length ≤ l.cap
  committed : EffectTape.digest d = some leaf.digest
  prepared : FundedTape.prepare d.effects lim = some p.out
  derived : TransitionTree.derive d.effects p.out = some p.roots
  order : TransitionWire.bounded (build leaf d p).transitions l.cap =
    some ((build leaf d p).ordering,(TransitionWire.frame (build leaf d p).transitions).length)
  statement : ExactWriter.bounded TransitionStatement.domain
    (TransitionStatement.frame (build leaf d p)) l.cap =
      some (TransitionStatement.digest (build leaf d p),(TransitionStatement.frame (build leaf d p)).length)

theorem generate_iff {leaf d lim l updates p} :
    generate leaf d lim l updates = some p ↔ Made leaf d lim l updates p := by
  have src : source leaf d l updates = true ↔
      SourceAdmission.Matches (2^64-1) (tape d) (SourceAdmission.expected leaf) leaf ∧
      TransitionLimits.Allowed l d ∧ 2*d.effects.length ≤ updates.toNat ∧
      (EffectTape.frame d).length ≤ l.cap ∧ EffectTape.digest d = some leaf.digest := by
    simp only [source,Bool.and_eq_true,SourceAdmission.check_source_leaf_iff,
      TransitionLimits.source,decide_eq_true_eq,and_assoc]
  constructor
  · intro ok
    unfold generate at ok
    split at ok
    · rename_i start
      obtain ⟨leafOk,allowed,fit,length,hash⟩ := src.mp start
      obtain ⟨o,prep,ok⟩ := Option.bind_eq_some_iff.mp ok
      obtain ⟨⟨h,n⟩,order,ok⟩ := Option.bind_eq_some_iff.mp ok
      obtain ⟨r,tree,ok⟩ := Option.bind_eq_some_iff.mp ok
      obtain ⟨result,measured,endEq⟩ := Option.bind_eq_some_iff.mp ok
      cases endEq
      obtain ⟨_,_,rfl,rfl⟩ := TransitionWire.bounded_iff.mp order
      rw [(TransitionStatement.bounded.mp measured).2.2] at measured
      exact ⟨leafOk,allowed,fit,length,hash,prep,tree,order,measured⟩
    · contradiction
  · intro made
    have start := src.mpr ⟨made.matchesLeaf,made.limits,made.updatesFit,made.tapeFits,made.committed⟩
    rw [generate,start]
    exact Option.bind_eq_some_iff.mpr ⟨_,made.prepared,Option.bind_eq_some_iff.mpr
      ⟨_,made.order,Option.bind_eq_some_iff.mpr
        ⟨_,made.derived,Option.bind_eq_some_iff.mpr ⟨_,made.statement,rfl⟩⟩⟩⟩

variable {leaf : Leaf} {d : Data} {lim : Limits} {l : TransitionLimits.Limits}
  {updates : UInt64} {p : Product}

theorem valid (made : Made leaf d lim l updates p) (parsed : EffectTape.Valid d) :
    TransitionStatement.Valid (build leaf d p) :=
  ⟨(SourceAdmission.data_space leaf.entry.dataSpace).1,
    (TransitionWire.counts (TransitionWire.bounded_iff.mp made.order).1).1,parsed⟩

theorem counts (made : Made leaf d lim l updates p) :
    (build leaf d p).transitions.length = 2*d.effects.length ∧
      p.roots.intermediate.length + 1 = d.effects.length :=
  ⟨TransitionRows.length made.prepared,TransitionTree.count made.derived⟩

theorem storage (made : Made leaf d lim l updates p) (pool : Nat) {credits v g}
    (ok : TransitionStorage.Fits (2*d.effects.length) credits v g) :
    TransitionStorage.Built pool (build leaf d p).transitions credits v g :=
  TransitionStorage.complete pool _ (by rw [(counts made).1]; exact ok)

structure Expectations where
  statement : Hash
  inputs : EffectPublic.Public
  effects : Hash

def verify (leaf : Leaf) (s : Statement) (e : Expectations) (lim : Limits)
    (l : TransitionLimits.Limits) : Option Result := do
  guard (SourceAdmission.checkSourceLeaf (2^64-1) (tape s.tape) s.inputs.inputs leaf)
  guard (e.effects = leaf.digest)
  guard (TransitionLimits.preflight l s.tape (some s.transitions))
  let (h,_) ← ExactWriter.bounded TransitionStatement.domain (TransitionStatement.frame s) l.cap
  guard (h = e.statement ∧ s.inputs = e.inputs)
  guard ((EffectTape.frame s.tape).length ≤ l.cap ∧ EffectTape.digest s.tape = some e.effects)
  let o ← FundedTape.prepare s.tape.effects lim
  let xs := TransitionRows.rows s.tape.effects o
  let (order,_) ← TransitionWire.bounded xs l.cap
  guard (xs = s.transitions ∧ order = s.ordering)
  return o

structure Verified (leaf : Leaf) (s : Statement) (e : Expectations) (lim : Limits)
    (l : TransitionLimits.Limits) (o : Result) : Prop where
  sourceLeaf : SourceAdmission.Matches (2^64-1) (tape s.tape) s.inputs.inputs leaf
  expectation : e.effects = leaf.digest
  counts : TransitionLimits.Allowed l s.tape
  length : s.transitions.length = 2*s.tape.effects.length
  values : (TransitionLimits.values s.transitions).sum ≤ l.cap
  frameFits : (TransitionStatement.frame s).length ≤ l.cap
  digest : TransitionStatement.digest s = e.statement
  inputs : s.inputs = e.inputs
  tapeFits : (EffectTape.frame s.tape).length ≤ l.cap
  effects : EffectTape.digest s.tape = some e.effects
  prepared : FundedTape.prepare s.tape.effects lim = some o
  orderFits : (TransitionWire.frame s.transitions).length ≤ l.cap
  canonical : TransitionRows.rows s.tape.effects o = s.transitions
  ordering : TransitionWire.digest s.transitions = s.ordering

theorem verify_iff {s e o} :
    verify leaf s e lim l = some o ↔ Verified leaf s e lim l o := by
  have fit : l.cap < 2^64 := l.maxPublicBytes.toNat_lt
  have guard_ok (a : Prop) [Decidable a] (u : Unit) : (guard a : Option Unit) = some u ↔ a := by
    cases u
    by_cases h : a
    · exact ⟨fun _ => h,fun _ => by simp only [guard,h,↓reduceIte];rfl⟩
    · simp only [guard,h,↓reduceIte]
      exact ⟨fun h => by contradiction,fun x => x.elim⟩
  simp only [verify,Option.bind_eq_bind,Option.pure_def,Option.bind_eq_some_iff,
    Option.some.injEq,guard_ok]
  constructor
  · rintro ⟨_,src,_,same,_,pre,⟨h,n⟩,frame,_,expected,_,tapeOk,out,prep,⟨k,m⟩,order,_,canonical,rfl⟩
    obtain ⟨_,len,eq⟩ := TransitionStatement.bounded.mp frame
    obtain ⟨rfl,rfl⟩ := Prod.mk.inj eq
    obtain ⟨_,size,rfl,rfl⟩ := TransitionWire.bounded_iff.mp order
    obtain ⟨eff,count,cap⟩ := TransitionLimits.supplied.mp pre
    rw [canonical.1] at size
    exact ⟨(SourceAdmission.check_source_leaf_iff ..).mp src,same,eff,count,cap,len,
      expected.1,expected.2,tapeOk.1,tapeOk.2,prep,size,canonical.1,
      by rw [← canonical.1];exact canonical.2⟩
  · intro pass
    have a := (SourceAdmission.check_source_leaf_iff ..).mpr pass.sourceLeaf
    have c := TransitionLimits.supplied.mpr ⟨pass.counts,pass.length,pass.values⟩
    have frame := TransitionStatement.bounded.mpr
      ⟨Nat.lt_of_le_of_lt pass.frameFits fit,pass.frameFits,rfl⟩
    have order := TransitionWire.bounded_iff.mpr
      ⟨Nat.lt_of_le_of_lt pass.orderFits fit,pass.orderFits,rfl,rfl⟩
    rw [← pass.canonical] at order
    exact ⟨(),a,(),pass.expectation,(),c,_,frame,(),
      ⟨pass.digest,pass.inputs⟩,(),⟨pass.tapeFits,pass.effects⟩,o,
      pass.prepared,_,order,(),⟨pass.canonical,by rw [pass.canonical,pass.ordering]⟩,rfl⟩


theorem value_bytes (xs : List TransitionWire.Transition) :
    (TransitionLimits.values xs).sum ≤ TransitionWire.dataSize xs := by
  induction xs with
  | nil => exact Nat.le_refl 0
  | cons x xs ih =>
    change (x.key.length :: x.pre.length :: x.post.length :: TransitionLimits.values xs).sum ≤ _
    simp only [List.sum_cons,TransitionWire.dataSize,TransitionWire.rowSize,TransitionWire.fieldSize]
    omega

/-- Verification of a producer result succeeds exactly for the independent
expectations that match that result. It cannot choose its own commitment. -/
theorem expectations (made : Made leaf d lim l updates p) (e : Expectations) :
    verify leaf (build leaf d p) e lim l = some p.out ↔
      e.effects = leaf.digest ∧ e.statement = TransitionStatement.digest (build leaf d p) ∧
        e.inputs = (build leaf d p).inputs := by
  rw [verify_iff]
  constructor
  · intro checked
    exact ⟨checked.expectation,checked.digest.symm,checked.inputs.symm⟩
  · rintro ⟨eq,stmt,inputs⟩
    have small := (TransitionWire.bounded_iff.mp made.order).2.1
    have bound := value_bytes (build leaf d p).transitions
    have fields : (TransitionLimits.values (build leaf d p).transitions).sum ≤ l.cap := by
      rw [TransitionWire.size_frame,TransitionWire.size] at small
      omega
    exact ⟨made.matchesLeaf,eq,made.limits,(counts made).1,fields,
      (TransitionStatement.bounded.mp made.statement).2.1,stmt.symm,inputs.symm,
      made.tapeFits,by rw [eq];exact made.committed,made.prepared,small,rfl,rfl⟩

end Fastpq.Security.TransitionMaterial
