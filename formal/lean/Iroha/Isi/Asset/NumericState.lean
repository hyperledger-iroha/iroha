import Iroha.Isi.Asset.NumericGuards
import Iroha.Isi.Asset.Admission
import Iroha.Isi.Asset.Controls
import Iroha.Isi.Asset.IssuerUsage
import Iroha.Isi.Asset.FiReceipt
import Iroha.Isi.Asset.NumericTranscript

/-! Common numeric asset tables and their typed views. Immutable context fields shared by
several readers (in particular the block clock, account attributes and owner indexes) must
be populated from the same Rust World. -/
namespace Iroha.Isi.Asset.Numeric

structure State where
  maintenance : Maintenance.State
  admission : Admission.State
  uid : Uid.State
  activity : Uid.ActivityState
  retail : RetailDay.Tables
  custody : Custody
  routing : Routing.State
  issuerUsage : IssuerUsage.State
  payment : Payment.State
  fi : Fi.Observation
  callHash : Option Nat
  /-- Subject index iteration order. Used only if the exact payer/sink account is absent. -/
  sameSubject : AccountId → List AccountId
  privacy : AssetDefId → Privacy
  mintability : AssetDefId → Mintability
  mintCache : AssetDefId → Option Mintability
  lastMint : Option (AssetDefId × Mintability)
  /-- Canonical encoding and domain-separated typed-purpose transaction identity. -/
  admissionBinding : AccountId → AssetKey → AssetKey → Nat → Option Nat
  linkedBinding : Fi.Leg → Option Nat
  transcript : Transcript.State

abbrev W := World State

def transcriptLens : Lens State Transcript.State where
  get := State.transcript
  put s x := {s with transcript := x}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def Plan.toTranscript (p : Plan) : Transcript.Delta :=
  ⟨p.source.account,p.destination.account,p.source.definition,p.amount,p.delta.beforeSource,
    p.delta.afterSource,p.delta.beforeDestination,p.delta.afterDestination,0,0⟩

def maintenanceLens : Lens State Maintenance.State where
  get := State.maintenance
  put s x := {s with maintenance := x}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def admissionLens : Lens State Admission.State where
  get := State.admission
  put s x := {s with admission := x}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def fiLens : Lens State Fi.Observation where
  get := State.fi
  put s x := {s with fi := x}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def mw (w : W) : World Maintenance.State := ⟨w.ledger,w.authz,w.fam.maintenance⟩
def settle (k : AssetKey) := (Maintenance.settle k).lift maintenanceLens

def read (f : W → Except Err α) : Prog State α := .view (fun w => readResult (f w))

theorem read_ok {f : W → Except Err α} {w w' a} :
    (read f).run w = .ok (a,w') ↔ f w = .ok a ∧ w' = w := readResult_ok

theorem read_within (c : Effects) (f : W → Except Err α) : (read f).Within c :=
  fun _ => readResult_within _ _

def mutate (f : W → Except Err State) : Prog State Unit := do setFam (← read f)

theorem mutate_ok {f : W → Except Err State} {w w'} :
    (mutate f).run w = .ok ((),w') ↔ ∃ s, f w = .ok s ∧ w' = {w with fam := s} := by
  isi_ok [mutate,read_ok]

theorem mutate_within (c : Effects) (hc : c.fam = true) (f : W → Except Err State) :
    (mutate f).Within c := Prog.Within.bind (read_within c f) (Prog.Within.setFam hc)

def observe (k : AssetKey) : Prog State Unit := mutate fun w => do
  let s := w.fam.maintenance
  let some r ← s.wallets k.account | return w.fam
  let ps ← s.registry
  if !((ps.bind List.getLast?).any (fun p => p.definition == k.definition)) then return w.fam
  let b := w.ledger.amount k
  check (b % Maintenance.minorUnit == 0 && b / Maintenance.minorUnit < 2^64) .arithmetic
  let s ← Maintenance.writeWallet s {r with balance := b / Maintenance.minorUnit}
  return {w.fam with maintenance := s}

def updateControl (k : AssetKey) (r : Controls.Record) : Prog State Unit := do
  let w ← view
  settle (w.fam.maintenance.amx.paymentAsset k.account r.definition)
  mutate fun w => do
    let m ← Controls.persisted (mw w) k.account r
    return {w.fam with maintenance := m}

def putRetail (u : RetailDay.UsageUpdate) : Prog State Unit := mutate fun w => do
  let r ← RetailDay.writeUsage w.fam.retail u
  return {w.fam with retail := r}

def usePolicy (w : W) (d : AssetDefId) (ks : List AssetKey) (q : Nat) : Except Err Unit :=
  IssuerUsage.checkAccounts w.fam.issuerUsage w.fam.routing w.ledger d
    (ks.map (fun k => (k.account,Routing.assetHint w.fam.routing k))) (some q)

def tokenKey (k : AssetKey) : List Nat :=
  [k.account.id,k.definition.id] ++ (match k.scope with | .global => [] | .dataspace d => [d.id])

def sourceAuthority (w : W) (a : AccountId) (k : AssetKey) : Bool :=
  let exact : Perm := ⟨"CanTransferAsset",tokenKey k⟩
  let definition : Perm := ⟨"CanTransferAssetWithDefinition",[k.definition.id]⟩
  let has := fun (ps : List Perm) => ps.contains exact || ps.contains definition
  a == k.account || (w.ledger.account a && has (w.authz.direct a)) ||
    (w.authz.roles a).any (fun r => (w.authz.rolePerms r).any has)

def supplyAuthority (w : W) (a : AccountId) (k : AssetKey) (issue : Bool) : Bool :=
  w.fam.maintenance.controls.genesis || (!issue && k.account == a) ||
  w.fam.maintenance.controls.owner k.definition == some a ||
  (w.ledger.account a && if issue then
    w.authz.holds a ⟨"CanMintAssetWithDefinition",[k.definition.id]⟩ ||
    w.authz.holds a ⟨"CanMintAssetToAccount",[k.definition.id,k.account.id]⟩
   else w.authz.holds a ⟨"CanBurnAsset",tokenKey k⟩ ||
    w.authz.holds a ⟨"CanBurnAssetWithDefinition",[k.definition.id]⟩)

def ordinaryRetail (w : W) (k : AssetKey) : Except Err Unit := do
  check (← RetailDay.installedForSource w.ledger w.fam.retail k).isNone

def noPrivate (w : W) (k : AssetKey) : Except Err Unit := do
  check (!(← Maintenance.reserved k (w.fam.maintenance.reserve k)))

def txTime (s : State) := s.retail.nowMs.toNat

def holdIndex (s : State) (l : Ledger) (k : AssetKey) (existed : Bool) (next : Nat) : State :=
  {s with maintenance := {s.maintenance with
    indices := Maintenance.touched s.maintenance.indices l k existed next}}

/-- Lift effects of a maintenance settlement to a containing effect class. -/
theorem settle_within (c : Effects) (hf : c.fam = true) (hm : c.moves = true) (k : AssetKey) :
    (settle k).Within c := by
  apply Prog.Within.lift
  apply (Maintenance.settle_within k).mono (fun _ => hf) (by simp [Effects.transfers])
  intro e h
  cases e <;> simp_all [Effects.allows,Effects.transfers]

end Iroha.Isi.Asset.Numeric
