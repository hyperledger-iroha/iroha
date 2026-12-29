import FastpqDeployCustodyNative
import FastpqDeployArchiveMemory
import FastpqDeployArchiveRead

/-! Bind record recovery to the native producer. Only the recovered owner
is replaced. A later invocation may use any in-range cursor. The caller
supplies the two allocation bases, initialized entry handle, remaining
destination fields and other disjoint machine views.

TODO: derive the destination and retained reader from successful native
allocations and the caller's actual memory. Prove the artifact decoder
supplies the same four statement-index bytes as the submitted request. -/

-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read/decode.rs::pub(super) fn take_complete(
-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::fn prepare_owned<'a>(
-- Rust: crates/iroha_core/src/fastpq/lane/durable.rs::pub(super) fn recover_next(
namespace Fastpq.Security.DeployArchiveMount
open DeployResult (Image)
open DeployContext (read64 encode)
open DeployBinding (Context)
open DeployArchiveRead (Full Media recover)
open DeployArchiveMemory (Backing)
open DeployPrepare (maxWord)
open DeployChecked (invoke)
open DeployResident (vectorBase)
open DeployCustody (record owner)
set_option maxHeartbeats 900000
set_option maxRecDepth 16384
noncomputable section

structure Plan where
  prior : Context
  reader : Image
  localData : Image
  heap : Image
  leaves : Backing
  tapes : Nat
  initialized : ∀ i, i < 8 → (localData (576+i)).isSome = true
  nonempty : read64 localData 576 ≠ maxWord
  tapeLive : 0 < tapes
  tapeAligned : tapes % 8 = 0
  tapeFits : tapes + 232 * leaves.capacity ≤ 2^64
  ownerFits : prior.producer + 79400 ≤ 2^64

/-- The array capacity is the checked count. These length words are
written after both fixed-sequence traversal and reverse completion. -/
def destination (p : Plan) : Image := fun i =>
  if 640 ≤ i ∧ i < 648 then encode p.leaves.base (i-640)
  else if 648 ≤ i ∧ i < 656 then encode p.leaves.capacity (i-648)
  else if 752 ≤ i ∧ i < 760 then encode p.tapes (i-752)
  else if 760 ≤ i ∧ i < 768 then encode p.leaves.capacity (i-760)
  else p.localData i

/-- For complete records the branch has at least one statement. -/
theorem initialized (p : Plan) (i : Nat) (bound : i < 8) :
    (record (destination p) i).isSome = true := by
  have eq := (DeployCustody.handles (destination p) ⟨i,by omega⟩).1
  change record (destination p) i = destination p (576+i) at eq
  rw [eq]
  simp only [destination]
  repeat' first | exact p.initialized i bound | omega | split

theorem handles (p : Plan) (positive : 0 < p.leaves.capacity) :
    let d := record (destination p)
    read64 d 0 ≠ maxWord ∧ read64 d 64 = p.leaves.base ∧
      read64 d 72 = p.leaves.capacity ∧ read64 d 120 = p.tapes ∧
      read64 d 128 = p.leaves.capacity := by
  obtain ⟨a,_,_,b,c,d,e⟩ := DeployCustody.pointers (destination p)
  dsimp only
  rw [a,b,c,d,e]
  have base := p.leaves.fits
  have tapes := p.tapeFits
  have cap := DeployArchiveMemory.layout p.leaves
  refine ⟨?_,?_,?_,?_,?_⟩
  · have same : read64 (destination p) 576 = read64 p.localData 576 := by
      apply DeployCustody.sameRead
      intro i h
      simp only [destination]
      repeat' first | rfl | omega | split
    exact same ▸ p.nonempty
  all_goals
    apply DeployContext.readWritten _ _ _ _ _ (by omega)
    intro i h
    simp only [destination,Nat.add_sub_cancel_left]
    repeat' first | rfl | omega | split

def producer (p : Plan) :=
  DeployCustody.install (p.prior.image p.prior.producer) p.reader (record (destination p))

def addr (p : Plan) := p.prior.producer + DeployRecover.code.job

def load (p : Plan) (a : Nat) :=
  if addr p ≤ a ∧ a+8 ≤ addr p+13984 then read64 (producer p) (a-p.prior.producer)
  else p.prior.m a

theorem word (p : Plan) (i : Nat) (hi : i+8 ≤ 13984) :
    load p (addr p+i) = read64 (owner p.reader (record (destination p))) i := by
  unfold load
  split
  · rw [show addr p+i-p.prior.producer = 65104+i by unfold addr DeployRecover.code; dsimp;omega]
    apply DeployCustody.sameRead
    intro j h
    rw [Nat.add_assoc]
    exact DeployCustody.installed _ _ _ ⟨i+j,by omega⟩
  · omega

structure Ready {P : Type} [DecidableEq P] (c : DeployArchiveRecord.Context P)
    (lim : DeployArchiveRecord.Limits) (file : Media) (r : Full) (p : Plan) : Prop where
  ok : recover c lim file = some r
  size : r.leaves.length = p.leaves.capacity

def mount (p : Plan) (r : Full) :=
  DeployArchiveMemory.install {p.prior with m := load p} p.leaves r.leaves p.heap

variable {P : Type} [DecidableEq P] {c : DeployArchiveRecord.Context P}
  {lim : DeployArchiveRecord.Limits} {file : Media} {r : Full} {p : Plan}

theorem sizes (h : Ready c lim file r p) :
    0 < p.leaves.capacity ∧ r.tapes.length = p.leaves.capacity ∧
    r.manifest.statements.toNat = p.leaves.capacity := by
  have a := DeployArchiveRead.accepted.mp h.ok
  have len := (DeployArchiveRecord.rebuilt a.verified).2.2.1.trans h.size
  have nz := a.positive
  refine ⟨?_,(DeployArchiveRecord.verify_iff.mp a.verified).lengths.trans h.size,len⟩
  rw [← len]
  exact Nat.pos_of_ne_zero fun eq => nz (UInt32.toNat_inj.mp eq)

theorem header (h : Ready c lim file r p) :
    load p (addr p) = 2 ∧ load p (addr p+13648) ≠ maxWord ∧
    load p (addr p+13712) = p.leaves.base ∧
    load p (addr p+13720) = p.leaves.capacity ∧
    load p (addr p+13768) = p.tapes ∧ load p (addr p+13776) = p.leaves.capacity := by
  have tag := (word p 0 (by decide)).trans (DeployCustody.ownerTag _ _)
  refine ⟨tag,?_⟩
  rw [word _ 13648 (by decide),word _ 13712 (by decide),word _ 13720 (by decide),
      word _ 13768 (by decide),word _ 13776 (by decide),
      DeployCustody.words _ _ 0 (by decide),DeployCustody.words _ _ 64 (by decide),
      DeployCustody.words _ _ 72 (by decide),DeployCustody.words _ _ 120 (by decide),
      DeployCustody.words _ _ 128 (by decide)]
  exact handles p (sizes h).1

theorem loads (p : Plan) (r : Full) : (mount p r).m = load p := rfl

theorem job (p : Plan) (r : Full) :
    (mount p r).producer + DeployRecover.code.job = addr p := rfl

theorem base (h : Ready c lim file r p) : vectorBase (mount p r) = p.leaves.base := by
  obtain ⟨tag,_,ptr,_⟩ := header h
  simp only [vectorBase,loads,job,tag,↓reduceIte,ptr]

theorem resident (h : Ready c lim file r p) :
    DeployResident.Resident (mount p r) r.leaves := by
  intro i l row j used
  rw [base h]
  exact (DeployArchiveMemory.placed {p.prior with m := load p} p.leaves p.heap row j
    (by unfold DeployResident.used at used;omega)).trans
      (DeployArchiveMemory.publicFields l j used)

theorem count (h : Ready c lim file r p) :
    DeployRecover.leafCount (mount p r).m (mount p r).producer = r.leaves.length := by
  obtain ⟨tag,live,_,len,_⟩ := header h
  have tagOff : (mount p r).producer + DeployRecover.source.directTag = addr p + 13648 := by
    rw [← job p r,Nat.add_assoc];rfl
  have lenOff : (mount p r).producer + DeployRecover.source.directCount = addr p + 13720 := by
    rw [← job p r,Nat.add_assoc];rfl
  have which : DeployRecover.source.tag = 2 := rfl
  have none : (2:Nat)^64-1 = maxWord := rfl
  simp only [DeployRecover.leafCount,job,loads,which,tag,tagOff,lenOff,none,
    live,↓reduceIte,len,h.size]

theorem lookup (h : Ready c lim file r p) (o : DeployRecover.Observation) (e : DeployPrepare.Entry) :
    DeployBinding.selected (mount p r) o = some e ↔
    o.cursor < r.leaves.length ∧
    e = ⟨1,p.tapes+232*o.cursor,p.leaves.base+240*o.cursor,addr p+13976⟩ := by
  obtain ⟨tag,live,ptr,len,tp,tn⟩ := header h
  rw [DeployBinding.selected,loads,job,DeployPrepare.recovered (load p) _ (addr p) _ tag,
      ptr,len,tp,tn,h.size]
  simp only [live,ne_eq,not_false_eq_true,true_and,and_self_left]

theorem native (h : Ready c lim file r p) {o e}
    (ok : DeployBinding.selected (mount p r) o = some e) :
    DeployCustody.select (record (destination p)) (addr p) o.cursor = some e := by
  obtain ⟨lt,rfl⟩ := (lookup h o e).mp ok
  rw [h.size] at lt
  obtain ⟨live,ptr,len,tp,tn⟩ := handles p (sizes h).1
  have tf := p.tapeFits
  have lf := p.leaves.fits
  have af : addr p + 13976 < 2^64 := by
    have := p.ownerFits
    change p.prior.producer + 65104 + 13976 < 2^64
    omega
  simp only [DeployCustody.select,DeployCustody.limits,ptr,len,tp,tn,live,ne_eq,
    not_false_eq_true,lt,and_self,↓reduceIte,Nat.mod_eq_of_lt af,
    Nat.mod_eq_of_lt (show p.tapes+232*o.cursor < 2^64 by omega),
    Nat.mod_eq_of_lt (show p.leaves.base+240*o.cursor < 2^64 by omega)]

/-- Read the index out of the decoded artifact at +384+224. The equality
test covers all four bytes, as well as the digest and the public fields. -/
theorem cursor (h : Ready c lim file r p) {v env o e}
    (receipt : DeployCredit.Receipt (invoke (mount p r) v) env o e) :
    DeployContext.read (DeployArtifact.decoded
      (DeployChecked.frame (invoke (mount p r) v) env o)) 608 4 = o.cursor := by
  obtain ⟨lt,loc⟩ := (lookup h o e).mp receipt.bound.entry
  have row := List.getElem?_eq_getElem lt
  obtain ⟨_,_,_,_,_,_,idx,_⟩ := DeployArchiveRead.selected h.ok row
  have same := ((DeployEquality.coverage ..).mp receipt.bound.matchEntry.source).2.2
  refine Eq.trans ?_ ((DeployArchiveMemory.indexRead _).trans idx)
  apply DeployCustody.sameRead
  intro i hi
  rw [show 608+i = 384+(224+i) by omega]
  refine (same (224+i) (by omega) (by omega)).trans ?_
  change (mount p r).image e.leaf (224+i) = _
  rw [loc]
  exact DeployArchiveMemory.placed {p.prior with m := load p} p.leaves p.heap row (224+i) (by omega)

#print axioms initialized
#print axioms handles
#print axioms word
#print axioms sizes
#print axioms header
#print axioms loads
#print axioms job
#print axioms base
#print axioms resident
#print axioms count
#print axioms lookup
#print axioms native
#print axioms cursor
end
end Fastpq.Security.DeployArchiveMount
