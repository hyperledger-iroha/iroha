import FastpqDeployTapeSnapshot

/-! Select the charged effect vector in the same image that was checked.
The count feeds both the receipt and the digest. The partial digit
reader succeeds on the five active fields of each non-retirement. -/

-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read.rs::fn verify_record(
-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::fn prepare_owned<'a>(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::fn materialize_effect_components(
namespace Fastpq.Security.DeployTapeBorrow
open DeployArchiveRead (Full Media Tape)
open DeployTapeDigitPool (Requests)
open DeployTapeHeap (State regions)
open DeployTapeSnapshot (plan node heap)
open DeployTapeUnified (Ready)
open DeployTapeOverlay (material)
open DeployTapeStorage (view)
open DeployPrepare (Entry)
open DeployRecover (Observation)
open DeployContext (read64)
open SourceAdmission (Leaf)
open DeployChecked (invoke)
set_option maxHeartbeats 680000
set_option maxRecDepth 16384
noncomputable section

variable {P : Type} [DecidableEq P] {c : DeployArchiveRecord.Context P}
  {lim : DeployArchiveRecord.Limits} {file : Media} {s : State} {r : Full}
  {o : Observation} {e : Entry} {t : Tape} {l : Leaf} {x : Requests}

structure Selected (s : State) (r : Full) (x : Requests) (i : Nat) (t : Tape) (l : Leaf)
    (v : DeployView.Calls) (env : DeployCredit.Environment) (e : Entry) : Prop where
  tape : r.tapes[i]? = some t
  effects : e.effects = s.plan.tapes+232*i
  leaf : e.leaf = s.plan.leaves.base+240*i
  buffer : (node s r x).m (e.effects+8) = s.nested i
  size : (node s r x).m (e.effects+16) = t.effects.length
  count : t.effects.length = l.count.toNat
  digest : DeployTapeHeader.digest (heap s r x) e.effects = some l.digest
  paid : DeployTapeMeter.Charge (DeployTapeMeter.frame (invoke (node s r x) v) env e)
    t.effects.length (DeployTapeMeter.amount (invoke (node s r x) v) env e)
  effect : ∀ j item, t.effects[j]? = some item →
    let a := s.nested i+512*j
    DeployTapePayload.projected (material (regions s r) x s.initial) a = item ∧
      DeployTapeLoop.borrow (heap s r x) a = some item
  quantities : ∀ j item, t.effects[j]? = some item →
    ∀ k, k < 5 → DeployTapePrefix.base item.op < 440 →
    let off := DeployTapePrefix.base item.op+40*k
    let a := s.nested i+512*j+off
    let q := DeployTapeEncode.quantity item.op off
    DeployTapeMagnitude.amount (heap s r x).bytes a = some q ∧
      DeployTapeMagnitude.body (heap s r x).bytes a = some (EffectQuantity.body q)

theorem data {rs : List DeployTapeStorage.Region} (m : DeployTapeStorage.Memory)
    (request : Requests) :
    (DeployTapeOverlay.memory rs request m).bytes = DeployTapeOverlay.bytes rs request m := rfl

theorem pointers {m : DeployTapeStorage.Memory}
    (ready : DeployArchiveMount.Ready c lim file r (DeployTapeHeap.withMemory s m))
    (found : DeployBinding.selected (DeployArchiveMount.mount (DeployTapeHeap.withMemory s m) r)
      o = some e) :
    e.effects = s.plan.tapes+232*o.cursor ∧ e.leaf = s.plan.leaves.base+240*o.cursor := by
  obtain ⟨_,eq⟩ := (DeployArchiveMount.lookup ready o e).mp found
  rw [eq]
  simp only [DeployTapeHeap.withMemory,and_self]

theorem selected {v env}
    (ready : DeployArchiveMount.Ready c lim file r (plan s r x))
    (h : Ready (regions s r) x)
    (paid : DeployCredit.Receipt (invoke (node s r x) v) env o e)
    (row : DeployArchiveRecord.entry (.complete r) o.cursor = some (t,l)) :
    Selected s r x o.cursor t l v env e := by
  obtain ⟨hit,pos,num,digest⟩ := DeployTapeSelection.verified ready.ok row
  have addr := pointers (m := heap s r x) (s := s) ready (DeployTapeSelection.lookup paid)
  obtain ⟨ptr,len,_⟩ := DeployTapeSnapshot.retained h hit pos
  have load (off : Nat) : (node s r x).m (e.effects+off) =
      read64 (view (heap s r x) (s.plan.tapes+232*o.cursor)) off := by
    rw [DeployTapeSnapshot.words h,addr.1,DeployTapeStorage.views]
  have bound := (load 16).trans len
  have same := congrArg (DeployTapeHeader.digest (heap s r x)) addr.1
  have mem := DeployTapeHeap.effects (s := s) hit
  refine ⟨hit,addr.1,addr.2,(load 8).trans ptr,bound,num,
    same.trans ((DeployTapeSnapshot.hashed h hit pos).trans digest),
    DeployTapeSelection.quote paid pos bound,?_,?_⟩
  · intro j item active
    exact (DeployTapeUnified.element h s.initial mem active).2
  · intro j item active k lt has
    obtain ⟨onA,amount⟩ := DeployTapeUnified.activeSlot h mem active lt has
    obtain ⟨raw,canonical,_⟩ := DeployTapeUnified.loaded h s.initial onA
    rw [amount] at raw canonical
    simp only [heap,data]
    exact ⟨raw,canonical⟩

#print axioms data
#print axioms pointers
#print axioms selected
end
end Fastpq.Security.DeployTapeBorrow
