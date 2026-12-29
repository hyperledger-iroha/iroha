import FastpqCaptureGroup
import FastpqCaptureScope
import FastpqArchiveJournal

/-! Build the ordinal, authority, and mandatory commitment directly from
the previous prefix and the next kinds. The external context and quota
come from Core's source owner. The scalar append is evaluated even when a
worker could have supplied a cached frame. -/
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture.rs::fn prepare_quantity_archive_inputs<'a, Inputs>(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal.rs::impl PreparedQuantityJournal {
namespace Fastpq.Security.CaptureStamp
open FundedTape (Op Effect Tape)
open CaptureLedger (World)
open EffectContext (Context)
open EffectJournal (Journal)
open SourceAdmission (Hash)
open CaptureScope (Commitment)
set_option maxHeartbeats 1300000
set_option maxRecDepth 8192

structure Source where
  authority : TransactionAuth.Account
  purpose : Hash
  kinds : List Op

def stamp (s : Source) (n : Nat) :=
  s.kinds.zipIdx n |>.map fun (op,k) =>
    FundedTape.Effect.mk k.toUInt32 (FundedAuthority.digest s.authority) s.purpose op

theorem count (s : Source) (n : Nat) : (stamp s n).length = s.kinds.length := by
  simp [stamp]

theorem at_index {s n i e} (hit : (stamp s n)[i]? = some e)
    (fits : n + s.kinds.length < 2^32) :
    s.kinds[i]? = some e.op ∧ e.ordinal.toNat = n + i ∧
    e.authority = FundedAuthority.digest s.authority ∧ e.purpose = s.purpose := by
  have lt := (List.getElem?_eq_some_iff.mp hit).choose
  rw [count] at lt
  rw [stamp,List.getElem?_map,List.getElem?_zipIdx,
      List.getElem?_eq_getElem lt] at hit
  simp only [Option.map_some,Option.some.injEq] at hit
  subst e
  simp only [List.getElem?_eq_getElem lt,Nat.toUInt32,UInt32.toNat_ofNat']
  have h : n + i < 2^32 := by omega
  simp only [Nat.mod_eq_of_lt h,and_self]

def commitment (c : Context) (j : Journal) : Commitment := ⟨c,j.count,j.chain⟩

structure Saved where
  ledger : World
  effects : Tape
  journal : Journal
  existsRow : Bool

def start (c : Context) (w : World) (explicitEmpty : Bool) : Saved :=
  ⟨w,[],EffectJournal.new (EffectContext.frame c),explicitEmpty⟩

def original (c : Context) (s : Saved) :=
  if s.existsRow then some (commitment c s.journal) else none

def aligned (c : Context) (s : Saved) : Prop :=
  EffectJournal.build EffectWire.frame (EffectContext.frame c) s.effects = some s.journal

theorem empty (c : Context) (w : World) (seed : Bool) : aligned c (start c w seed) := rfl

theorem size {c s} (ok : aligned c s) :
    s.journal.count.toNat = s.effects.length ∧ s.journal.context = EffectContext.frame c ∧
      s.effects.length < 2^32 := by
  unfold aligned EffectJournal.build at ok
  obtain ⟨ctx,n,_⟩ := EffectJournal.scanned ok
  have same : s.journal.count.toNat = s.effects.length := by
    simpa only [EffectJournal.new,UInt32.toNat_zero,Nat.zero_add] using n
  exact ⟨same,ctx,same ▸ s.journal.count.toNat_lt⟩

def extend (s : Saved) (batch : Source) (w : World) : Option Saved := do
  let added := stamp batch s.effects.length
  let j ← EffectJournal.scan EffectWire.frame s.journal added
  return ⟨w,s.effects ++ added,j,true⟩

theorem appended {c s batch w next} (ok : aligned c s) (ran : extend s batch w = some next) :
    aligned c next ∧ next.ledger = w ∧ next.existsRow = true ∧
    next.effects = s.effects ++ stamp batch s.effects.length ∧
    next.journal.count.toNat = s.effects.length + batch.kinds.length ∧
    original c next = some (commitment c next.journal) := by
  obtain ⟨j,scanned,h⟩ := Option.bind_eq_some_iff.mp ran
  cases h
  have seen := (EffectJournal.scanned scanned).2.1
  rw [(size ok).1,count] at seen
  refine ⟨?_,rfl,rfl,rfl,seen,rfl⟩
  unfold aligned EffectJournal.build at ok ⊢
  dsimp only
  rw [EffectJournal.split,ok]
  exact scanned

/-- The Rust journal rechecks the old commitment against the local and
parent views after the callback. Its new row is calculated independently
of the caller's proposed bytes. -/
def install (c : Context) (s next : Saved) (i : CaptureScope.Input) : CaptureScope.Input :=
  {i with prepared := match i.prepared with
    | .ready j a => .ready {j with before := original c s,commitment := commitment c next.journal} a
    | p => p}

def bind (c : Context) (s next : Saved) (i : CaptureScope.Input) :=
  CaptureScope.bindHash (CaptureScope.bindTape (install c s next i) next.effects) c.2.hash

variable {c : Context} {s next : Saved} {i : CaptureScope.Input}

theorem published (ok : CaptureScope.accepted (bind c s next i) = true) :
    ∃ j a, (CaptureScope.run (bind c s next i)).published = some j ∧
      (CaptureScope.run (bind c s next i)).inserted = some a ∧
      j.hash = c.2.hash ∧ a.hash = c.2.hash ∧
      j.before = original c s ∧ j.commitment = commitment c next.journal ∧
      a.effects = next.effects ∧ CaptureScope.publishable (bind c s next i) j ∧
      CaptureScope.unchanged (bind c s next i) a := by
  obtain ⟨⟨a,save⟩,⟨j,send⟩,_⟩ := CaptureScope.accepted_outputs.mp ok
  obtain ⟨_,_,made,can⟩ := CaptureScope.publication.mp send
  have unchanged := (CaptureScope.insertion.mp save).2.2.2
  obtain ⟨hj,ha⟩ := CaptureScope.bound (i := CaptureScope.bindTape (install c s next i) next.effects)
    (key := c.2.hash) ok
  have tape : (CaptureScope.run (bind c s next i)).inserted.map CaptureScope.Archive.effects =
      some next.effects := by
    unfold bind at ok ⊢
    rw [CaptureScope.commute] at ok ⊢
    exact CaptureScope.bound_tape ok
  unfold bind at save send tape
  rw [save] at tape ha
  rw [send] at hj
  refine ⟨j,a,send,save,Option.some.inj hj,Option.some.inj ha,?_,?_,Option.some.inj tape,can,?_⟩
  · cases h : i.prepared <;> simp [bind,CaptureScope.bindHash,CaptureScope.bindTape,install,h,
      CaptureScope.journal] at made
    subst j
    rfl
  · cases h : i.prepared <;> simp [bind,CaptureScope.bindHash,CaptureScope.bindTape,install,h,
      CaptureScope.journal] at made
    subst j
    rfl
  · exact unchanged.2.2.1

end Fastpq.Security.CaptureStamp
