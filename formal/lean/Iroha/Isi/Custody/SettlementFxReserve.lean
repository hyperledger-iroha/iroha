import Iroha.Isi.Custody.SettlementFxAsset
import Iroha.Isi.Custody.SettlementWorld
import Iroha.Isi.Custody.EscrowState

/-! Exact owner reserve funding and disabled-policy refunds. The constructor obtains the same
policy again after account admission and binds the precise corridor, revision, scoped keys and
quantity into the authorization transcript. The register-account path emits no ISI event. -/
namespace Iroha.Isi.Custody.Settlement.Fx.Reserve
open Combined (project sync localLens assetLens)
abbrev Full := Combined Fx.State

structure Codec where
  identity : EscrowNumeric.Codec
  encode : Nat → UInt64 → Corridor → AssetKey → AssetKey → Nat → Option (List UInt8)

def legs (mode : ReserveAction) (s : Fx.State) (p : Policy) (q : Nat) : Leg :=
  let owner : AssetKey := ⟨p.owner,p.destinationAsset,.dataspace p.destinationSpace⟩
  let reserve : AssetKey := {owner with account := escrow s p}
  if mode == .fund then ⟨owner,reserve,q⟩ else ⟨reserve,owner,q⟩

def owned (m : ReserveAction) (i : ReserveInstruction) (a : AccountId) (w : World State) (p : Policy) : Prop :=
  ∃ r, getRegistry w.fam = some r ∧ r.policies i.policyId = some p ∧ entityChecks p w ∧ a = p.owner ∧
    i.revision = p.revision ∧ i.asset = p.destinationAsset ∧ ¬ (m = .refund ∧ p.enabled = true) ∧
    i.amount ≠ 0 ∧ ∃ sp, w.ledger.spec i.asset = some sp ∧ sp.admits i.amount

theorem preflight_ok (m i a w v p) : (reservePreflight m i a).run w = .ok (p,v) ↔ owned m i a w p ∧ v = w := by
  isi_ok [reservePreflight,owned,bne_iff_ne]
  grind

def admit : ReserveAction → AccountId → Prog Full Unit
  | .refund, _ => pure ()
  | .fund, a => do
    let w ← view
    let allowed ← Iroha.Isi.Asset.readResult w.fam.numeric.admission.allowedAlgorithms
    require (allowed.contains 0) .policy
    if !w.ledger.account a then ledger (.account a true)

def Admitted (m : ReserveAction) (a : AccountId) (w v : World Full) : Prop :=
  match m with
  | .fund => (∃ allowed, w.fam.numeric.admission.allowedAlgorithms = .ok allowed ∧ 0 ∈ allowed) ∧
      v = {w with ledger := Escrow.withAccount w.ledger a}
  | .refund => v = w

theorem admit_ok (m a w v) {u : Unit} : (admit m a).run w = .ok (u,v) ↔ Admitted m a w v := by
  cases u
  cases m with
  | refund => simp [admit,Admitted,eq_comm]
  | fund =>
    cases ha : w.ledger.account a <;>
      isi_ok [admit,Admitted,Iroha.Isi.Asset.readResult_ok,Escrow.withAccount,ha,LedgerEvent.apply,Escrow.put]
    all_goals simp [LedgerEvent.apply]
    all_goals exact ⟨fun ⟨xs,hx,hm,he⟩ => ⟨⟨xs,hx,hm⟩,he.symm⟩,
      fun ⟨⟨xs,hx,hm⟩,he⟩ => ⟨xs,hx,hm,he.symm⟩⟩

def mode : ReserveAction → Asset.Mode | .fund => .deposit | .refund => .refund

def movement (c : Codec) (m : ReserveAction) (p : Policy) (a : AccountId) (q : Nat) : Prog Full Unit := do
  let w ← view
  let cx := w.fam.localState
  let r ← expect (getRegistry cx) .malformed
  let current ← expect (r.policies p.policyId) .notFound
  require (current == p) .policy
  require (w.ledger.account (escrow cx p)) .notFound
  require (a == p.owner && !(m == .refund && p.enabled)) .unauthorized
  let l := legs m cx p q
  let bs ← expect (c.encode p.policyId p.revision p.toCorridor l.source l.destination q) .malformed
  (Asset.single (mode m) cx a l ⟨c.identity,bs⟩).lift assetLens

def Movement (c : Codec) (m : ReserveAction) (p : Policy) (a : AccountId) (q : Nat)
    (w v : World Full) : Prop :=
  let cx := w.fam.localState
  let l := legs m cx p q
  ∃ r, getRegistry cx = some r ∧ r.policies p.policyId = some p ∧ w.ledger.account (escrow cx p) ∧
  a = p.owner ∧ ¬ (m = .refund ∧ p.enabled = true) ∧
  ∃ bs, c.encode p.policyId p.revision p.toCorridor l.source l.destination q = some bs ∧
  ∃ n, Asset.Single (mode m) cx a l ⟨c.identity,bs⟩ (project assetLens w) n ∧ v = sync assetLens w n

theorem movement_ok (c m p a q w v) {u : Unit} : (movement c m p a q).run w = .ok (u,v) ↔
    Movement c m p a q w v := by
  cases u
  isi_ok [movement,Movement,Combined.lifted_ok,Asset.single_ok]
  grind

def exec (c : Codec) (m : ReserveAction) (a : AccountId) (i : ReserveInstruction) : Prog Full Unit := do
  let p ← (reservePreflight m i a).lift localLens
  let w ← view
  admit m (escrow w.fam.localState p)
  movement c m p a i.amount

def Success (c : Codec) (m : ReserveAction) (a : AccountId) (i : ReserveInstruction) (w v : World Full) : Prop :=
  ∃ p, owned m i a (project localLens w) p ∧ ∃ n, Admitted m (escrow w.fam.localState p) w n ∧
    Movement c m p a i.amount n v

theorem ok (c m a i w v) : (exec c m a i).run w = .ok ((),v) ↔ Success c m a i w v := by
  isi_ok [exec,Success,Combined.lifted_ok,preflight_ok,admit_ok,movement_ok,project,sync,localLens]

def effectsOf : ReserveAction → Effects
  | .fund => {Effects.transfers with registers := true}
  | .refund => Effects.transfers

theorem within (c m a i) : (exec c m a i).Within (effectsOf m) := by
  have prep (γ : Effects) : (reservePreflight m i a).Within γ := by unfold reservePreflight; effects
  have ad (b) : (admit m b).Within (effectsOf m) := by
    cases m with
    | fund => unfold admit; effects [Iroha.Isi.Asset.readResult_within,Prog.Within.ledger (.account _ true) rfl]
    | refund => exact Prog.Within.pure _
  have mv (p) : (movement c m p a i.amount).Within (effectsOf m) := by
    unfold movement
    cases m <;> effects [Prog.Within.lift assetLens (Asset.single_within _ rfl rfl ..)]
  unfold exec
  effects [Prog.Within.lift localLens (prep _),ad,mv]

theorem authority (h : (exec c m a i).run w = .ok ((),v)) :
    ∃ r p, getRegistry w.fam.localState = some r ∧ r.policies i.policyId = some p ∧
    a = p.owner ∧ i.revision = p.revision ∧ (m = .refund → p.enabled = false) := by
  obtain ⟨p,⟨r,hr,hp,_,ha,rev,_,disabled,_⟩,_⟩ := (ok ..).1 h
  exact ⟨r,p,hr,hp,ha,rev,by grind⟩

theorem conservation (h : (exec c m a i).run w = .ok ((),v)) : v.ledger.supply = w.ledger.supply := by
  cases m <;> exact (within ..).supply_eq rfl rfl rfl h

end Iroha.Isi.Custody.Settlement.Fx.Reserve
