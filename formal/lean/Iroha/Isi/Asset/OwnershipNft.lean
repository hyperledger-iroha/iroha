import Iroha.Isi.Asset.Ownership
import Iroha.Isi.Asset.Admission

/-! Native NFT transfer. The executor's authority check (`can_transfer_nft`) runs first. In the
handler, receiving-account admission runs before reading domain ownership and direct permissions. The admission-fee implementation is supplied by the embedding; this characterization
retains the fee run and its intermediate world. The value-moving effects of that fee are explicit.
NFT OwnerChanged, account creation and role-grant events are omitted. -/
namespace Iroha.Isi.Asset.Ownership.Nft

abbrev Id := Nat × Nat  -- domain and NFT identifier

structure State (σ : Type) where
  ownership : Owners Id
  byDomain : Id → Bool
  domainOwner : Nat → Option AccountId
  custodyByNft : Id → Bool
  custody : AccountId → Bool
  feeState : σ

def feeLens : Lens (State σ) σ where
  get := State.feeState
  put s f := {s with feeState := f}
  get_put _ _ := rfl
  put_put _ _ _ := rfl
  put_get _ := rfl

def admissionLens (L : Lens σ Admission.State) : Lens (State σ) Admission.State where
  get s := L.get s.feeState
  put s a := {s with feeState := L.put s.feeState a}
  get_put s a := L.get_put s.feeState a
  put_put s a b := by simp [L.put_put]
  put_get s := by simp [L.put_get]

def perm (id : Id) : Perm := ⟨"CanTransferNft", [id.1,id.2]⟩

def after (s : State σ) (id : Id) (src dst : AccountId) : State σ :=
  {s with ownership := replace s.ownership id src dst
          byDomain := Iroha.Isi.Asset.replace s.byDomain id true}

/-- The executor's `can_transfer_nft`, before the handler: the source itself, the owner of the NFT's
domain (an unknown domain is not found) or a holder of the exact grant. -/
def precheck (id : Id) (actor src : AccountId) : Prog (State σ) Unit := do
  let w ← view
  if actor == src then pure () else
    let domainOwner ← expect (w.fam.domainOwner id.1) .notFound
    if domainOwner == actor then pure () else
      -- The grant lookup reads the actor's account.
      require (w.ledger.account actor) .notFound
      require (w.authz.holds actor (perm id)) .unauthorized

/-- The executor admits the transfer. -/
def Permitted (w : World (State σ)) (id : Id) (actor src : AccountId) : Prop :=
  actor = src ∨ ∃ dom, w.fam.domainOwner id.1 = some dom ∧
    (dom = actor ∨ (w.ledger.account actor ∧ w.authz.holds actor (perm id)))

theorem precheck_ok (id actor src) (w w' : World (State σ)) :
    (precheck id actor src).run w = .ok ((),w') ↔ Permitted w id actor src ∧ w' = w := by
  unfold precheck Permitted
  by_cases same : actor = src
  · subst same; simp; exact eq_comm
  · have : (actor == src) = false := by simpa using same
    cases hd : w.fam.domainOwner id.1 <;> simp [this, hd, same] <;> grind

/-- The handler repeats the check after admission; its refusal is an invariant violation. -/
def assign (id : Id) (actor src dst : AccountId) : Prog (State σ) Unit := do
  let w ← view
  let domainOwner ← expect (w.fam.domainOwner id.1) .notFound
  require (w.ledger.account actor) .notFound
  require (actor == src || domainOwner == actor || w.authz.holds actor (perm id)) .policy
  let owner ← expect (w.fam.ownership.owner id) .notFound
  require (owner == src) .policy
  setFam (after w.fam id src dst)

theorem assign_ok (id actor src dst) (w w' : World (State σ)) :
    (assign id actor src dst).run w = .ok ((),w') ↔
    (∃ dom, w.fam.domainOwner id.1 = some dom ∧
      (actor = src ∨ dom = actor ∨ w.authz.holds actor (perm id))) ∧
      w.ledger.account actor ∧ w.fam.ownership.owner id = some src ∧
      w' = {w with fam := after w.fam id src dst} := by
  isi_ok [assign]
  grind

def exec (L : Lens σ Admission.State) (charge : Admission.Fee → Prog (State σ) Unit) (id : Id) (actor src dst : AccountId) :
    Prog (State σ) Unit := do
  precheck id actor src
  let w ← view
  require (!w.fam.custodyByNft id) .policy
  require (!w.fam.custody dst) .policy
  require (w.ledger.account src) .notFound
  Admission.exec (admissionLens L) actor dst none charge
  assign id actor src dst

def admitted (L : Lens σ Admission.State) (charge : Admission.Fee → Prog (State σ) Unit) (w m : World (State σ))
    (dst : AccountId) : Prop :=
  if w.ledger.account dst then m = w else
    ∃ p f, Admission.prepare (L.get w.fam.feeState) w.authz dst none = .ok p ∧
      Admission.feeResult charge p.fee w f ∧ Admission.grantCheck (L.get f.fam.feeState) f.authz dst p.role = .ok () ∧
      m = Admission.successor (admissionLens L) f dst p.role

theorem ok_iff (L : Lens σ Admission.State) (charge id actor src dst) (w w' : World (State σ)) :
    (exec L charge id actor src dst).run w = .ok ((),w') ↔
    Permitted w id actor src ∧
    w.fam.custodyByNft id = false ∧ w.fam.custody dst = false ∧ w.ledger.account src ∧
    ∃ m, admitted L charge w m dst ∧
      (∃ dom, m.fam.domainOwner id.1 = some dom ∧
        (actor = src ∨ dom = actor ∨ m.authz.holds actor (perm id))) ∧
      m.ledger.account actor ∧ m.fam.ownership.owner id = some src ∧
      w' = {m with fam := after m.fam id src dst} := by
  have had (u : Unit) (m : World (State σ)) :
      (Admission.exec (admissionLens L) actor dst none charge).run w = .ok (u,m) ↔ admitted L charge w m dst := by
    cases u
    exact Admission.exec_ok_iff ..
  have hp (u : Unit) (m : World (State σ)) :
      (precheck id actor src).run w = .ok (u,m) ↔ Permitted w id actor src ∧ m = w := by
    cases u
    exact precheck_ok ..
  isi_ok [exec, hp, assign_ok, had]

theorem within (L : Lens σ Admission.State) (charge : Admission.Fee → Prog (State σ) Unit) (id actor src dst)
    (hc : ∀ f, (charge f).Within Admission.effectClass) :
    (exec L charge id actor src dst).Within Admission.effectClass := by
  unfold exec precheck assign
  effects [fun a d => Admission.exec_within (admissionLens L) a d none charge Admission.effectClass rfl rfl rfl hc]

theorem authority (L : Lens σ Admission.State) (charge id actor src dst) (w w' : World (State σ))
    (h : (exec L charge id actor src dst).run w = .ok ((),w')) :
    ∃ m, admitted L charge w m dst ∧
      (actor = src ∨ m.fam.domainOwner id.1 = some actor ∨ m.authz.holds actor (perm id)) := by
  obtain ⟨_,_,_,_,m,hm,⟨dom,hd,ha⟩,_⟩ := (ok_iff ..).mp h
  exact ⟨m,hm,by grind⟩

theorem destination_owns (L : Lens σ Admission.State) (charge id actor src dst) (w w' : World (State σ))
    (h : (exec L charge id actor src dst).run w = .ok ((),w')) :
    w'.fam.ownership.owner id = some dst ∧ w'.fam.ownership.index dst id ∧ w'.fam.byDomain id := by
  obtain ⟨_,_,_,_,_,_,_,_,_,rfl⟩ := (ok_iff ..).mp h
  simp [after, Ownership.replace, Iroha.Isi.Asset.replace]

/-- Issuance is outside the admission fee's effect class. Its burns account for the whole change. -/
theorem conservation (L : Lens σ Admission.State) (charge : Admission.Fee → Prog (State σ) Unit) (id actor src dst)
    (hc : ∀ f, (charge f).Within Admission.effectClass) (w w')
    (h : (exec L charge id actor src dst).run w = .ok ((),w')) (d) :
    w'.ledger.supply d + burnedBy d ((exec L charge id actor src dst).trace w) = w.ledger.supply d := by
  let p := exec L charge id actor src dst
  have allows := (within L charge id actor src dst hc).trace_allows w
  have hr : ∀ e ∈ p.trace w, e.retires d = false := by
    intro e he
    have hh := allows e he
    cases e <;> simp_all [LedgerEvent.retires, Effects.allows, Admission.effectClass]
  have hm : ∀ e ∈ p.trace w, e.minted d = 0 := by
    intro e he
    have hh := allows e he
    cases e <;> simp_all [LedgerEvent.minted, Effects.allows, Admission.effectClass]
  have zero (es : List LedgerEvent) (h : ∀ e ∈ es, e.minted d = 0) : mintedBy d es = 0 := by
    induction es with
    | nil => rfl
    | cons e es ih =>
      obtain ⟨head,tail⟩ := List.forall_mem_cons.mp h
      simp only [mintedBy,List.map_cons,List.sum_cons,head,Nat.zero_add]
      exact ih tail
  simpa [p, zero _ hm] using (run_supply h d hr)

end Iroha.Isi.Asset.Ownership.Nft
