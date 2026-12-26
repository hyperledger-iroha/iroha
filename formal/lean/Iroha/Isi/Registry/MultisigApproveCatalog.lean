import Iroha.Isi.Registry.MultisigExecute

/-! MultisigApprove: the complete approval, from qualification to the recorded outcome. The inner
executor is any family of programs over the shared state; it is run on the exact proposal bytes,
in order, with the multisig account as authority. A vote that does not reach quorum, or reaches
an expired proposal, dispatches nothing. -/
namespace Iroha.Isi.Registry.MultisigApprove
open Metadata
open Multisig (Proposal)
open MultisigApproval (Inputs Decision live decision approve qualified approvedWeight)
open MultisigExecute (State Executor commit Done)
open MultisigPropose (Codec)

def approvalLens : Lens (State x) MultisigApproval.State where
  get := State.approval
  put s a := {s with approval := a}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def view' (w : World (State x)) : World MultisigApproval.State := ⟨w.ledger,w.authz,w.fam.approval⟩

def exec (run : Executor x) (c : Codec) (dec : Inputs) (fee : DeferredFee.Codec) (who owner : AccountId)
    (i hash : Nat) : Prog (State x) Unit := do
  let w ← view
  let p := live c w.fam.approval owner i
  let d ← (MultisigApproval.prepare c dec who owner i hash).lift approvalLens
  match d with
  | .execute => commit run c dec fee owner (approve who p)
  | _ => pure ()

def recorded (c : Codec) (dec : Inputs) (who owner : AccountId) (i : Nat) (w : World (State x)) : World (State x) :=
  {w with fam := {w.fam with approval := MultisigApproval.after c dec who owner i (view' w)}}

/-- Exact condition and result of an approval. -/
def Approved (run : Executor x) (c : Codec) (dec : Inputs) (fee : DeferredFee.Codec) (who owner : AccountId)
    (i hash : Nat) (w v : World (State x)) : Prop :=
  (∀ g ∈ MultisigApproval.before c dec who owner i hash (view' w), g.1 = true) ∧
  ((decision c w.fam.approval who (live c w.fam.approval owner i) ≠ .execute ∧ v = recorded c dec who owner i w) ∨
   (decision c w.fam.approval who (live c w.fam.approval owner i) = .execute ∧
     Done run c dec fee owner (approve who (live c w.fam.approval owner i)) (recorded c dec who owner i w) v))

theorem prepare_lift (c : Codec) (dec who owner i hash) (w v : World (State x)) (d : Decision) :
    ((MultisigApproval.prepare c dec who owner i hash).lift approvalLens).run w = .ok (d,v) ↔
    (∀ g ∈ MultisigApproval.before c dec who owner i hash (view' w), g.1 = true) ∧
      d = decision c w.fam.approval who (live c w.fam.approval owner i) ∧ v = recorded c dec who owner i w := by
  rw [Prog.run_lift]
  have key := fun d n => @MultisigApproval.prepare_ok c dec who owner i hash (view' w) n d
  cases h : (MultisigApproval.prepare c dec who owner i hash).run ⟨w.ledger,w.authz,approvalLens.get w.fam⟩ with
  | error e =>
    constructor
    · intro bad; cases bad
    · rintro ⟨hg,hd,_⟩
      have := (key d _).2 ⟨hg,hd,rfl⟩
      rw [show (MultisigApproval.prepare c dec who owner i hash).run (view' w) = .error e from h] at this
      cases this
  | ok r =>
    obtain ⟨e,n⟩ := r
    obtain ⟨hg,rfl,rfl⟩ := (key e n).1 h
    constructor
    · intro ok
      cases ok
      exact ⟨hg,rfl,rfl⟩
    · rintro ⟨_,rfl,rfl⟩
      rfl

theorem exec_ok (run : Executor x) (c dec fee who owner i hash) (w v : World (State x)) :
    (exec run c dec fee who owner i hash).run w = .ok ((),v) ↔ Approved run c dec fee who owner i hash w v := by
  simp only [exec,bind_ok_iff,view_ok_iff,Approved]
  constructor
  · rintro ⟨u,_,⟨rfl,rfl⟩,d,m,hp,h⟩
    obtain ⟨hg,hd,rfl⟩ := (prepare_lift ..).1 hp
    refine ⟨hg,?_⟩
    rw [← hd]
    cases d with
    | execute => exact Or.inr ⟨rfl,(MultisigExecute.commit_ok ..).1 h⟩
    | expired => exact Or.inl ⟨by simp,(pure_ok_iff.1 h).2⟩
    | pending => exact Or.inl ⟨by simp,(pure_ok_iff.1 h).2⟩
  · rintro ⟨hg,h⟩
    refine ⟨w,w,⟨rfl,rfl⟩,_,_,(prepare_lift ..).2 ⟨hg,rfl,rfl⟩,?_⟩
    generalize decision c w.fam.approval who (live c w.fam.approval owner i) = d at h ⊢
    rcases h with ⟨hd,rfl⟩ | ⟨rfl,hdone⟩
    · cases d with
      | execute => exact absurd rfl hd
      | expired => exact pure_ok_iff.2 ⟨rfl,rfl⟩
      | pending => exact pure_ok_iff.2 ⟨rfl,rfl⟩
    · exact (MultisigExecute.commit_ok ..).2 hdone

theorem exec_within (run : Executor x) {fx : Effects} (hf : fx.fam = true)
    (good : ∀ a b, (run a b).Within fx) (c dec fee who owner i hash) :
    (exec run c dec fee who owner i hash).Within fx := by
  have pre : (MultisigApproval.prepare c dec who owner i hash).Within fx :=
    Prog.Within.mono (c := Effects.tables) (c' := fx) (fun _ => hf) (by simp [Effects.tables])
      (by intro e; cases e <;> simp [Effects.tables,Effects.allows]) (MultisigApproval.prepare_within c dec who owner i hash)
  unfold exec
  refine Prog.Within.bind Prog.Within.view (fun w => ?_)
  refine Prog.Within.bind (Prog.Within.lift _ pre) (fun d => ?_)
  cases d
  · exact Prog.Within.pure _
  · exact Prog.Within.pure _
  · exact MultisigExecute.commit_within run hf good _ _ _ _ _

/-- Only the account itself, one of its signatories or a holder of its signatory role votes. -/
theorem authority {run : Executor x} {c dec fee who owner i hash w v}
    (h : (exec run c dec fee who owner i hash).run w = .ok ((),v)) :
    qualified c w.fam.approval w.authz who owner = true :=
  ((exec_ok ..).1 h).1 (qualified c w.fam.approval w.authz who owner,.unauthorized)
    (by simp [MultisigApproval.before,view'])

/-- Anything that dispatches has an unexpired proposal and distinct approvals whose weight, after
this vote, reaches the stored quorum. -/
theorem dispatch_needs_quorum {run : Executor x} {c dec fee who owner i hash w v}
    (h : (exec run c dec fee who owner i hash).run w = .ok ((),v)) :
    (v = recorded c dec who owner i w) ∨
      (let p := live c w.fam.approval owner i
       let spec := (MultisigPropose.spec c w.fam.approval.proposals p.account).spec
       w.fam.approval.proposals.base.now < p.expires ∧
         spec.quorum.toNat ≤ approvedWeight spec (approve who p)) := by
  obtain ⟨_,⟨_,hv⟩ | ⟨hd,_⟩⟩ := (exec_ok ..).1 h
  · exact Or.inl hv
  · refine Or.inr ?_
    simp only [decision] at hd
    split at hd; · cases hd
    split at hd; · cases hd
    exact ⟨UInt64.not_le.mp (by assumption),Nat.le_of_not_gt (by assumption)⟩

/-- A vote without quorum moves no value and changes no permission. -/
theorem quiet_vote {run : Executor x} {c dec fee who owner i hash w v}
    (h : (exec run c dec fee who owner i hash).run w = .ok ((),v))
    (below : decision c w.fam.approval who (live c w.fam.approval owner i) ≠ .execute) :
    v.ledger = w.ledger ∧ v.authz = w.authz := by
  obtain ⟨_,⟨_,rfl⟩ | ⟨hd,_⟩⟩ := (exec_ok ..).1 h
  · exact ⟨rfl,rfl⟩
  · exact absurd hd below

/-- The proposal is terminal, and on the execution stack, before its first inner instruction. -/
theorem consumed_first {run : Executor x} {c dec fee who owner i hash w v}
    (h : (exec run c dec fee who owner i hash).run w = .ok ((),v))
    (reached : decision c w.fam.approval who (live c w.fam.approval owner i) = .execute) :
    let p := approve who (live c w.fam.approval owner i)
    let start := recorded c dec who owner i w
    w.fam.stack.contains (owner,p.id) = false ∧
    ∃ post, MultisigExecute.Dispatch run owner p.body
        {start with fam := MultisigExecute.entering c dec fee owner p start.fam} post ∧
      (MultisigExecute.entering c dec fee owner p start.fam).stack = w.fam.stack ++ [(owner,p.id)] := by
  obtain ⟨_,⟨hd,_⟩ | ⟨_,hg,post,hp,_⟩⟩ := (exec_ok ..).1 h
  · exact absurd reached hd
  · refine ⟨?_,post,hp,rfl⟩
    have := hg (!(recorded c dec who owner i w).fam.stack.contains
      (owner,(approve who (live c w.fam.approval owner i)).id),.policy) (by simp [MultisigExecute.entryGuards])
    simpa [recorded] using this

/-- A reserved occurrence cannot be approved, whatever row its key holds. -/
theorem not_reserved {run : Executor x} {c dec fee who owner i hash w v}
    (h : (exec run c dec fee who owner i hash).run w = .ok ((),v)) :
    Multisig.unreserved c.proposal w.fam.approval.proposals.base i = true :=
  ((exec_ok ..).1 h).1 (Multisig.unreserved c.proposal w.fam.approval.proposals.base i,.verification)
    (by simp [MultisigApproval.before,view',Multisig.Cancel.readGuards])

/-- Totals equal balances after every approval, whatever the inner instructions do. -/
theorem backed {run : Executor x} {c dec fee who owner i hash w v} {ks : List AssetKey}
    (h : (exec run c dec fee who owner i hash).run w = .ok ((),v))
    (covers : ∀ k ∈ touchedKeys ((exec run c dec fee who owner i hash).trace w), k ∈ ks)
    (nd : ks.Nodup) (initial : w.ledger.Backed ks) : v.ledger.Backed ks := run_backed h nd covers initial

isi "iroha.custom" / "Approve" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn execute_approve(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn begin_multisig_deferred_execution(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn store_multisig_approval_outcome(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn maybe_store_terminal_proposal_state(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn store_multisig_proposal_state(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::pub(crate) fn read_sized_proposal_state",
    "crates/iroha_core/src/smartcontracts/isi/multisig/reservations.rs::pub(super) fn ensure_unused(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn approved_weight_by_subject(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn upsert_subject_approval(",
    "crates/iroha_core/src/runtime/deferred_consent.rs::pub(crate) fn check_multisig("]
  model := exec
  characterization := [exec_ok]
  effects := [exec_within]
  authority := [authority, dispatch_needs_quorum]
  conservation := [quiet_vote]
  invariant := [consumed_first, backed, not_reserved]

end Iroha.Isi.Registry.MultisigApprove
