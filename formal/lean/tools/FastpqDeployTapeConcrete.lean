import FastpqDeployTapeEncode
import FastpqDeployTapeRealize

/-! The 512-byte representation of a recovered tape. Operation readers
now consume the stored tags, identifiers, accounts and incarnations.
A typed quantity read remains at each active numeric address.

TODO: prove the digit storage of the Rust BigInt values and the lifetime
of each borrow through the final journal append. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect.rs::pub enum FastpqExecutionEffectKindV1 {
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read.rs::fn verify_record(
namespace Fastpq.Security.DeployTapeConcrete
open DeployTapeHeap (State regions node)
open DeployArchiveRead (Full Tape Media)
open DeployTapeStorage (view word Separate)
open DeployTapeRealize (material)
open DeployContext (read64)
set_option maxHeartbeats 450000
set_option maxRecDepth 16384

def layout : DeployTapeSlots.Layout := ⟨DeployTapeEncode.bytes,DeployTapeEncode.quantity⟩

theorem valid : DeployTapeRealize.Valid layout := by
  intro x q a op same vals
  exact DeployTapeEncode.recoverBytes (x := x) (q := q) (a := a) (op := op) same vals

noncomputable section
variable {s : State} {r : Full} {i : Nat} {t : Tape} {l : SourceAdmission.Leaf}
  {v : DeployView.Calls} {env : DeployCredit.Environment} {e : DeployPrepare.Entry}
  {P : Type} [DecidableEq P] {c : DeployArchiveRecord.Context P}
  {lim : DeployArchiveRecord.Limits} {file : Media}

def heap (s : State) (r : Full) := DeployTapeRealize.heap layout s r

def run (s : State) (r : Full) (lim : DeployArchiveRecord.Limits) :=
  DeployTapeRealize.run layout s r lim

theorem allRows (ok : Separate (regions s r)) (handles : DeployTapeVerify.Handles s r)
    (success : DeployArchiveRead.recover c lim file = some r) (size : lim.effects < 2^64) :
    run s r lim = DeployPrepare.maxWord :=
  DeployTapeRealize.allRows valid ok handles success size

structure Readback (s : State) (r : Full) (i : Nat) (t : Tape) (l : SourceAdmission.Leaf)
    (e : DeployPrepare.Entry) : Prop where
  pointer : word (heap s r) (e.effects+8) = s.nested i
  count : word (heap s r) (e.effects+16) = t.effects.length
  meter : word (heap s r) (e.effects+16) = (node s r).m (e.effects+16)
  digest : DeployTapeHeader.digest (heap s r) e.effects = some l.digest
  projected : ∀ j item, t.effects[j]? = some item →
    let a := s.nested i + 512*j
    read64 (view (heap s r) a) 0 ≤ 4 ∧
    DeployTapePayload.projected (material layout (regions s r) s.initial) a = item ∧
    DeployTapeLoop.borrow (heap s r) a = some item

theorem selected (ok : Separate (regions s r))
    (sel : DeployTapeSelection.Selected s r i t l v env e) : Readback s r i t l e := by
  have pos : 0 < t.effects.length := by have := sel.paid.rows.1;omega
  obtain ⟨ptr,len,_⟩ := DeployTapeRealize.retained layout ok sel.tape pos
  have load (off : Nat) : word (heap s r) (e.effects+off) =
      read64 (view (heap s r) (s.plan.tapes+232*i)) off :=
    (DeployTapeStorage.views (heap s r) e.effects off).symm.trans
      (congrArg (fun a => read64 (view (heap s r) a) off) sel.effects)
  have d := (congrArg (DeployTapeHeader.digest (heap s r)) sel.effects).trans
    (DeployTapeRealize.hashed valid ok sel.tape pos)
  have old := (congrArg (DeployTapeHeader.digest (DeployTapeHeap.memory s r)) sel.effects).trans
    (DeployTapeHeap.digest ok sel.tape)
  exact ⟨(load 8).trans ptr,(load 16).trans len,((load 16).trans len).trans sel.size.symm,
    d.trans (old.symm.trans sel.digest),fun _ _ hit =>
      DeployTapeRealize.element valid ok s.initial (DeployTapeHeap.effects sel.tape) hit⟩

#print axioms valid
#print axioms allRows
#print axioms selected
end
end Fastpq.Security.DeployTapeConcrete
