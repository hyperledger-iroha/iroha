import Iroha.Isi.Registry.LifecycleProjection
import Iroha.Isi.Registry.LifecycleDomainObjects
import Iroha.Isi.Registry.LifecycleDomainRetirement

/-! Consensus-world writes in Unregister<Domain>, world.rs:17560–17721. The bounded
enumerations below are finite supports of the typed storage keys in tree order. They
are kept separate from membership so a stale index or a cross-definition entry can be
represented independently of the physical balance map. -/
namespace Iroha.Isi.Registry.LifecycleDomainMutation
open Metadata (Guards checks checks_ok checks_within)
open LifecycleDomainLabels (Domain)
open LifecycleProjection (Slice)

structure Support where
  definitions : List AssetDefId
  balances : List AssetKey
  accounts : List AccountId
  cross : AssetDefId → AssetKey → Bool

structure State where
  quantity : LifecycleRetirement.State
  objects : LifecycleDomainObjects.State
  labels : LifecycleDomainLabels.State
  support : Support

def numeric : Slice State LifecycleRetirement.State where
  get := State.quantity
  set s t := {s with quantity := t}
  readSet _ _ := rfl
  setRead _ := rfl

def index (s : State) (d : Domain) : DomainBalanceIndex.Index where
  definitions := fun _ => s.support.definitions.filter (s.quantity.byDomain d)
  authoritativeDomain := fun id => (s.quantity.domains id).map (fun x => if d == x then 0 else 1)
  definitionAssets := fun id => s.support.balances.filter (fun k =>
    if k.definition == id then s.quantity.definitionAsset k else s.support.cross id k)
  domainAssets := fun _ => s.support.balances.filter (s.quantity.domainAsset d)
  holders := fun id => s.support.accounts.filter (s.quantity.holder id)
  nonzero := fun id => s.support.accounts.filter (s.quantity.nonzeroHolder id)

def indexGuards (w : World State) (d : Domain) : Guards :=
  DomainBalanceIndex.conditions ⟨w.ledger,w.authz,index w.fam d⟩ 0

def plan (s : State) (d : Domain) := ((index s d).definitions 0,(index s d).domainAssets 0)

def postGuards (w : World State) (d : Domain) (defs : List AssetDefId) (keys : List AssetKey) : Guards :=
  let i := index w.fam d
  [((i.domainAssets 0).isEmpty,.policy)] ++ keys.map (fun k => ((w.ledger.bal k).isNone,.policy)) ++
  defs.map (fun id => ((i.definitionAssets id).isEmpty && (i.holders id).isEmpty && (i.nonzero id).isEmpty,.policy))

def objectImage (w : World State) (d : Domain) (defs : List AssetDefId) : World State :=
  let o := {w.fam.objects with perms := w.fam.quantity.perm, space := w.fam.labels.spaceId}
  let v := LifecycleDomainObjects.after ⟨w.ledger,w.authz,o⟩ d defs
  {w with authz := v.authz, fam := {w.fam with
    objects := v.fam, quantity := {w.fam.quantity with perm := v.fam.perms}}}

def clearObjects (d : Domain) (defs : List AssetDefId) : Prog State Unit := do
  let w ← view
  let v := objectImage w d defs
  setAuthz v.authz
  setFam v.fam

theorem objects_ok (d defs) (w v : World State) {u : Unit} :
    (clearObjects d defs).run w = .ok (u,v) ↔ v = objectImage w d defs := by
  cases u
  isi_ok [clearObjects,objectImage]

def erased (w : World State) (ks : List AssetKey) := numeric.inject w.fam
  (LifecycleRetirement.eraseImage ks (numeric.project w))

theorem erase_ok (ks : List AssetKey) (w v : World State) {u : Unit} :
    (numeric.lift (LifecycleRetirement.eraseKeys ks)).run w = .ok (u,v) ↔
      Teardown.CanRemove ks w.ledger ∧ LifecycleRetirement.countsSafe ks (numeric.project w) ∧ v = erased w ks := by
  rw [Slice.lift_ok]
  simp only [LifecycleRetirement.erase_ok]
  change (∃ _, (_ ∧ _ ∧ _) ∧ _) ↔ _
  simp [erased,Slice.project,and_assoc]

def retired (w : World State) (defs : List AssetDefId) := numeric.inject w.fam
  (defs.foldl LifecycleDomainRetirement.image (numeric.project w))

theorem retire_ok (defs : List AssetDefId) (w v : World State) {u : Unit} :
    (numeric.lift (LifecycleDomainRetirement.loop defs)).run w = .ok (u,v) ↔
      LifecycleDomainRetirement.admissible (numeric.project w) defs ∧ v = retired w defs := by
  cases u
  rw [Slice.lift_ok]
  simp [LifecycleDomainRetirement.loop_ok,retired]
  grind

def clearLabels (d : Domain) (accts : List AccountId) : Prog State Unit := do
  let w ← view
  match LifecycleDomainLabels.finish d accts w.fam.labels with
  | .error e => fail e
  | .ok labels => setFam {w.fam with labels}

theorem labels_ok (d accts) (w v : World State) {u : Unit} :
    (clearLabels d accts).run w = .ok (u,v) ↔
      ∃ s, LifecycleDomainLabels.finish d accts w.fam.labels = .ok s ∧ v = {w with fam := {w.fam with labels := s}} := by
  cases u
  cases h : LifecycleDomainLabels.finish d accts w.fam.labels <;> isi_ok [clearLabels,h] <;> simp

def mutate (d : Domain) (accts : List AccountId) (defs : List AssetDefId) (ks : List AssetKey) : Prog State Unit := do
  clearObjects d defs
  numeric.lift (LifecycleRetirement.eraseKeys ks)
  let m ← view
  checks (postGuards m d defs ks)
  numeric.lift (LifecycleDomainRetirement.loop defs)
  clearLabels d accts

def result (w v : World State) (d : Domain) (accts : List AccountId) (defs : List AssetDefId) (ks : List AssetKey) : Prop :=
  let o := objectImage w d defs
  let m := erased o ks
  let r := retired m defs
  Teardown.CanRemove ks o.ledger ∧ LifecycleRetirement.countsSafe ks (numeric.project o) ∧
    (∀ g ∈ postGuards m d defs ks, g.1 = true) ∧ LifecycleDomainRetirement.admissible (numeric.project m) defs ∧
    ∃ labels, LifecycleDomainLabels.finish d accts r.fam.labels = .ok labels ∧ v = {r with fam := {r.fam with labels}}

theorem mutate_ok (d accts defs ks) (w v : World State) : (mutate d accts defs ks).run w = .ok ((),v) ↔
    result w v d accts defs ks := by
  isi_ok [mutate,objects_ok,erase_ok,retire_ok,labels_ok,checks_ok,result]

theorem retirement_within (ds) : (LifecycleDomainRetirement.loop ds).Within LifecycleRetirement.budget := by
  apply Prog.Within.mono _ _ _ (LifecycleDomainRetirement.loop_within ds)
  · simp [LifecycleRetirement.budget]
  · simp [LifecycleRetirement.budget]
  · intro e
    cases e <;> simp [Effects.allows,LifecycleRetirement.budget]

theorem mutate_within (d accts defs ks) : (mutate d accts defs ks).Within LifecycleRetirement.budget := by
  unfold mutate clearObjects clearLabels
  effects [Slice.lift_within,LifecycleRetirement.erase_within,retirement_within,checks_within]

end Iroha.Isi.Registry.LifecycleDomainMutation
