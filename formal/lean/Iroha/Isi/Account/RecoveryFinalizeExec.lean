import Iroha.Isi.Account.ControllerReplaceFacts
import Iroha.Isi.Account.RecoveryFinalize

/-! FinalizeAccountRecovery: quorum, timelock and lineage checks on the recovery view of the
shared alias tables, invalidation of every outstanding proposal, the complete controller
replacement, and the terminal request. The instruction demands no authority of its signer. -/
namespace Iroha.Isi.Account.Recovery.Finalize
open Iroha.Isi.Account.Rekey (Whole.State Whole.Codec)
open Iroha.Isi.Account.Alias (Label put)

structure Full where
  whole : Whole.State
  policies : Name → Option Policy
  requests : Name → Option Request

structure Codec where
  rekey : Whole.Codec
  /-- An account identity is its canonical controller. -/
  controller : AccountId → Rekey.Admission.Controller

def toLabel (n : Name) : Label := ⟨n.label,n.domain,n.space⟩
def toName (l : Label) : Name := ⟨l.name,l.domain,l.space⟩

def wholeLens : Lens Full Whole.State where
  get := Full.whole
  put s w := {s with whole := w}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def proposalLens : Lens Full ProposalTables where
  get s := s.whole.proposals
  put s p := {s with whole := {s.whole with proposals := p}}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

/-- Recovery reads the authoritative primary label, binding, lease and continuity rows. -/
def recoveryView (w : World Full) : World Recovery.State :=
  let b := w.fam.whole.dir.bindings
  ⟨w.ledger,w.authz,⟨b.directory,w.fam.whole.roles.genesis,fun a => (b.primaryLabel a).map toName,
    fun n => b.owner (toLabel n),
    fun n => (b.history (toLabel n)).map fun h => ⟨toName h.label,h.active,h.previous,h.provenance⟩,
    w.fam.policies,w.fam.requests⟩⟩

def ready (n : Name) (gen : Nat) : Prog Full Ready := do
  let w ← view
  match (prepare n gen).run (recoveryView w) with
  | .error e => fail e
  | .ok (r,_) => pure r

theorem ready_ok (n gen) (r : Ready) (w v : World Full) :
    (ready n gen).run w = .ok (r,v) ↔ Eligible (recoveryView w) n gen r ∧ v = w := by
  simp only [ready,run_bind,run_view]
  cases h : (prepare n gen).run (recoveryView w) with
  | error e =>
    have no : ¬ Eligible (recoveryView w) n gen r := fun good => by
      have := (prepare_ok n gen r (recoveryView w) _).2 ⟨good,rfl⟩
      rw [h] at this; cases this
    simp [no]
  | ok x =>
    obtain ⟨s,m⟩ := x
    have hs := (prepare_ok ..).1 h
    constructor
    · intro ok
      cases ok
      exact ⟨hs.1,rfl⟩
    · rintro ⟨good,rfl⟩
      have := (prepare_ok n gen r (recoveryView v) _).2 ⟨good,rfl⟩
      rw [h] at this; cases this; rfl

def record (n : Name) (r : Request) (ids : List Nat) (s : Full) : Full :=
  {s with requests := put s.requests n (some (terminal r ids))
          whole := {s.whole with dir := Rekey.Directory.axt s.whole.dir}}

def exec (c : Codec) (who : AccountId) (n : Name) (gen : Nat) : Prog Full Unit := do
  let r ← ready n gen
  let ids ← (invalidate c.rekey.multisig r.owner).lift proposalLens
  let _ ← (Rekey.Whole.replaceController c.rekey who r.owner (c.controller r.request.candidate)).lift wholeLens
  modifyFam (record n r.request ids)

open Iroha.Isi.Registry.Multisig in
/-- Every outstanding proposal of the recovered account is decodable and closed. -/
structure Invalidated (c : Whole.Codec) (a : AccountId) (w m : World Full) (ids : List Nat) : Prop where
  rows : ∀ g ∈ (candidates c.multisig a w.fam.whole.proposals).flatMap (rowGuards c.multisig), g.1 = true
  batch : BatchOK c.multisig a (proposals c.multisig a w.fam.whole.proposals) w.fam.whole.proposals
  ids_eq : ids = (proposals c.multisig a w.fam.whole.proposals).map (·.id)
  next : m = {w with fam := {w.fam with whole := {w.fam.whole with
    proposals := batchAfter c.multisig a (proposals c.multisig a w.fam.whole.proposals) w.fam.whole.proposals}}}

theorem invalidate_lifted (c : Whole.Codec) (a : AccountId) (ids : List Nat) (w m : World Full) :
    ((invalidate c.multisig a).lift proposalLens).run w = .ok (ids,m) ↔ Invalidated c a w m ids := by
  rw [Rekey.Whole.lift_ok]
  constructor
  · rintro ⟨n,hn,rfl⟩
    obtain ⟨x,y,z,rfl⟩ := (invalidate_ok ..).1 hn
    exact ⟨x,y,z,rfl⟩
  · rintro ⟨x,y,z,rfl⟩
    exact ⟨_,(invalidate_ok ..).2 ⟨x,y,z,rfl⟩,rfl⟩

/-- Exact condition and result. -/
def Finalized (c : Codec) (who : AccountId) (n : Name) (gen : Nat) (w v : World Full) : Prop :=
  ∃ r, Eligible (recoveryView w) n gen r ∧ ∃ ids m, Invalidated c.rekey r.owner w m ids ∧
  ∃ x, Rekey.Whole.Replaced c.rekey who r.owner (c.controller r.request.candidate)
      (Rekey.Whole.sub wholeLens m) x ∧
    v = ⟨x.ledger,x.authz,record n r.request ids ⟨x.fam,m.fam.policies,m.fam.requests⟩⟩

theorem exec_ok (c who n gen) (w v : World Full) :
    (exec c who n gen).run w = .ok ((),v) ↔ Finalized c who n gen w v := by
  simp only [exec,bind_ok_iff,ready_ok,Rekey.Whole.lift_ok,
    Rekey.Whole.replaceController_ok,modifyFam_ok_iff,Finalized]
  constructor
  · rintro ⟨r,_,⟨hr,rfl⟩,ids,m,hm,_,_,⟨x,⟨rfl,hx⟩,rfl⟩,rfl⟩
    exact ⟨r,hr,ids,m,(invalidate_lifted ..).1 (Rekey.Whole.lift_ok.2 hm),x,hx,rfl⟩
  · rintro ⟨r,hr,ids,m,hm,x,hx,rfl⟩
    exact ⟨r,_,⟨hr,rfl⟩,ids,m,Rekey.Whole.lift_ok.1 ((invalidate_lifted ..).2 hm),_,_,
      ⟨x,⟨rfl,hx⟩,rfl⟩,rfl⟩

theorem exec_within (c who n gen) : (exec c who n gen).Within Rekey.Whole.bounds := by
  unfold exec ready
  refine Prog.Within.bind ?_ (fun r => ?_)
  · refine Prog.Within.bind Prog.Within.view (fun w => ?_)
    split <;> effects
  · refine Prog.Within.bind (Rekey.Whole.tables_within (Prog.Within.lift _ (invalidate_within _ _))) (fun _ => ?_)
    refine Prog.Within.bind (Prog.Within.lift _ (Rekey.Whole.replaceController_within _ _ _ _)) (fun _ => ?_)
    exact Prog.Within.modifyFam rfl _

end Iroha.Isi.Account.Recovery.Finalize
