import Iroha.Isi.Account.RekeyFrames

/-! `replace_account_controller` and its direct instruction. The same routine runs after a
recovery quorum. Canonical account derivation, key algorithms and encodings are inputs; the
ControllerReplaced event is omitted except for its refresh of the AXT policy cache. -/
namespace Iroha.Isi.Account.Rekey.Whole
open Iroha.Isi.Account.Alias (Check check readResult readResult_ok readResult_within)
open Iroha.Isi.Registry (Multisig.candidates)

def nativeWorld (w : World State) : World Native.State := ⟨w.ledger,w.authz,w.fam.native⟩

/-- Refusals before the native record is read: live proposals, the controller policy of the
original parameter cut, an unchanged identity, and an occupied successor. -/
def admit (c : Codec) (old : AccountId) (target : Admission.Controller) : Prog State Unit := do
  let w ← view
  require (Multisig.candidates c.multisig old w.fam.proposals).isEmpty .unauthorized
  let policy ← expect (Admission.cutPolicy w.fam.admission) .policy
  require (Admission.allAdmitted c.members.toCodec policy target) .policy
  require (c.members.account target != old) .malformed
  require (!w.ledger.account (c.members.account target)) .alreadyExists

structure Admitted (c : Codec) (old : AccountId) (target : Admission.Controller) (w : World State) : Prop where
  quiet : Multisig.candidates c.multisig old w.fam.proposals = []
  policy : ∃ p, Admission.cutPolicy w.fam.admission = some p ∧
    Admission.allAdmitted c.members.toCodec p target = true
  changes : c.members.account target ≠ old
  fresh : w.ledger.account (c.members.account target) = false

theorem admit_ok (c old target) (w v : World State) {u : Unit} :
    (admit c old target).run w = .ok (u,v) ↔ Admitted c old target w ∧ v = w := by
  cases u
  isi_ok [admit,bne_iff_ne,List.isEmpty_iff]
  constructor
  · rintro ⟨h,p,hp,ha,hn,hf,rfl⟩
    exact ⟨⟨h,⟨p,hp,ha⟩,hn,hf⟩,rfl⟩
  · rintro ⟨⟨h,⟨p,hp,ha⟩,hn,hf⟩,rfl⟩
    exact ⟨h,p,hp,ha,hn,hf,rfl⟩

/-- A multisig controller must have its canonical native row; a single key need not. -/
def Prior (c : Codec) (old : AccountId) (w : World State) (r : Option Native.Record) : Prop :=
  Native.read c.members.toNativeCodec (nativeWorld w) old = .ok r ∧
    ((c.members.single old).isSome = true ∨ r.isSome = true)

def prior (c : Codec) (old : AccountId) : Prog State (Option Native.Record) := do
  let w ← view
  let r ← readResult (Native.read c.members.toNativeCodec (nativeWorld w) old)
  require ((c.members.single old).isSome || r.isSome) .policy
  return r

theorem prior_ok (c old) (w v : World State) (r) :
    (prior c old).run w = .ok (r,v) ↔ Prior c old w r ∧ v = w := by
  isi_ok [prior,Prior,readResult_ok]
  grind

/-- Native record, signatory accounts, memberships and roles of the successor. -/
def settleMembers (c : Codec) (who old new : AccountId) (r : Option Native.Record)
    (target : Admission.Controller) : Prog State Unit := do
  modifyFam (refreshSigners c)
  (Members.finish c.members who old new r target).lift membersLens
  let v ← view
  setFam (absorbSigners v.ledger v.fam)

def refreshed (c : Codec) (w : World State) : World State := {w with fam := refreshSigners c w.fam}

def MembersSettled (c : Codec) (who old new : AccountId) (r : Option Native.Record)
    (target : Admission.Controller) (w v : World State) : Prop :=
  ∃ n, (Members.finish c.members who old new r target).run (sub membersLens (refreshed c w)) = .ok ((),n) ∧
    v = ⟨n.ledger,n.authz,absorbSigners n.ledger (membersLens.put (refreshed c w).fam n.fam)⟩

theorem settleMembers_ok (c who old new r target) (w v : World State) {u : Unit} :
    (settleMembers c who old new r target).run w = .ok (u,v) ↔ MembersSettled c who old new r target w v := by
  cases u
  simp only [settleMembers,bind_ok_iff,modifyFam_ok_iff,lift_ok,view_ok_iff,setFam_ok_iff]
  constructor
  · rintro ⟨⟨⟩,_,rfl,⟨⟩,_,⟨n,hn,rfl⟩,_,_,⟨rfl,rfl⟩,rfl⟩
    exact ⟨n,hn,rfl⟩
  · rintro ⟨n,hn,rfl⟩
    exact ⟨(),_,rfl,(),_,⟨n,hn,rfl⟩,_,_,⟨rfl,rfl⟩,rfl⟩

def replaceController (c : Codec) (who old : AccountId) (target : Admission.Controller) :
    Prog State AccountId := do
  admit c old target
  let r ← prior c old
  rekey c old (c.members.account target) (r.bind (·.home))
  settleMembers c who old (c.members.account target) r target
  return c.members.account target

/-- Exact condition and result of the shared replacement routine. -/
def Replaced (c : Codec) (who old : AccountId) (target : Admission.Controller) (w v : World State) : Prop :=
  Admitted c old target w ∧ ∃ r, Prior c old w r ∧
  ∃ m, Rekeyed c old (c.members.account target) (r.bind (·.home)) w m ∧
    MembersSettled c who old (c.members.account target) r target m v

theorem replaceController_ok (c who old target) (w v : World State) (new : AccountId) :
    (replaceController c who old target).run w = .ok (new,v) ↔
      new = c.members.account target ∧ Replaced c who old target w v := by
  simp only [replaceController,bind_ok_iff,admit_ok,prior_ok,rekey_ok,settleMembers_ok,pure_ok_iff,Replaced]
  constructor
  · rintro ⟨⟨⟩,_,⟨ha,rfl⟩,r,_,⟨hr,rfl⟩,⟨⟩,m,hm,⟨⟩,_,hs,rfl,rfl⟩
    exact ⟨rfl,ha,r,hr,m,hm,hs⟩
  · rintro ⟨rfl,ha,r,hr,m,hm,hs⟩
    exact ⟨(),_,⟨ha,rfl⟩,r,_,⟨hr,rfl⟩,(),m,hm,(),_,hs,rfl,rfl⟩

theorem members_bounds {p : Prog σ α} (h : p.Within Members.bounds) : p.Within bounds :=
  Prog.Within.mono (c := Members.bounds) (c' := bounds) (fun _ => rfl) (fun _ => rfl)
    (by intro e; cases e <;> simp [Members.bounds,bounds,Effects.allows]) h

theorem replaceController_within (c who old target) : (replaceController c who old target).Within bounds := by
  have a : (admit c old target).Within bounds := by unfold admit; effects
  have p : (prior c old).Within bounds := by unfold prior; effects [readResult_within]
  have s (r) : (settleMembers c who old (c.members.account target) r target).Within bounds := by
    unfold settleMembers
    refine Prog.Within.bind (Prog.Within.modifyFam rfl _) (fun _ => ?_)
    refine Prog.Within.bind (members_bounds (Prog.Within.lift _ (Members.finish_within _ _ _ _ _ _))) (fun _ => ?_)
    exact Prog.Within.bind Prog.Within.view (fun _ => Prog.Within.setFam rfl _)
  exact Prog.Within.bind a (fun _ => Prog.Within.bind p (fun r => Prog.Within.bind (rekey_within _ _ _ _)
    (fun _ => Prog.Within.bind (s r) (fun _ => Prog.Within.pure _))))

/-- The direct instruction: Initial authority, the existence read for the event, replacement,
and the AXT refresh performed by the ControllerReplaced notification. -/
def replace (c : Codec) (who old : AccountId) (target : Admission.Controller) : Prog State Unit := do
  let w ← view
  Admission.authorize w.fam.roles.genesis who old
  require (w.ledger.account old) .notFound
  let _ ← replaceController c who old target
  modifyFam (fun s => {s with dir := Directory.axt s.dir})

def Authority (w : World State) (who old : AccountId) : Prop :=
  w.fam.roles.genesis = true ∨ who = old ∨
    (w.ledger.account who = true ∧ w.authz.holds who (Admission.token old) = true)

theorem replace_ok (c who old target) (w v : World State) :
    (replace c who old target).run w = .ok ((),v) ↔
      Authority w who old ∧ w.ledger.account old = true ∧
      ∃ m, Replaced c who old target w m ∧ v = {m with fam := {m.fam with dir := Directory.axt m.fam.dir}} := by
  simp only [replace,bind_ok_iff,view_ok_iff,Admission.authorize_ok,require_ok_iff,replaceController_ok,
    modifyFam_ok_iff,Authority]
  constructor
  · rintro ⟨_,_,⟨rfl,rfl⟩,⟨⟩,_,⟨ha,rfl⟩,⟨⟩,_,⟨he,rfl⟩,_,m,⟨rfl,hm⟩,rfl⟩
    exact ⟨ha,he,m,hm,rfl⟩
  · rintro ⟨ha,he,m,hm,rfl⟩
    exact ⟨_,_,⟨rfl,rfl⟩,(),_,⟨ha,rfl⟩,(),_,⟨he,rfl⟩,_,m,⟨rfl,hm⟩,rfl⟩

theorem replace_within (c who old target) : (replace c who old target).Within bounds := by
  unfold replace Admission.authorize
  effects [replaceController_within]

end Iroha.Isi.Account.Rekey.Whole
