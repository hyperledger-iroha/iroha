import Iroha.Isi.Asset.StakingCustody

/-! Native FI registry rows and the typed observations of their canonical frames.
The byte length and canonical codec are explicit. An occupied malformed row remains occupied.
Keys below represent the native key constructors, including their table prefixes and hash inputs.
Account IDs, addresses and digests stand for their canonical values. -/
namespace Iroha.Isi.Asset.Fi

structure Frame (α : Type) where
  size : Nat
  decoded : Option α
  deriving DecidableEq, Inhabited

abbrev Row (α : Type) := Option (Frame α)

def value (r : Row α) : Option α := r.bind Frame.decoded

def validRow (r : Row α) (check : α → Bool) : Bool :=
  r.all (fun f => f.decoded.any check)

def writeRow (size : α → Option Nat) (x : α) : Frame α := ⟨(size x).getD 0, some x⟩

def update [DecidableEq κ] (t : κ → α) (k : κ) (x : α) : κ → α :=
  fun j => if j = k then x else t j

abbrev OwnerKey := AssetDefId × AccountId
abbrev AttKey := AssetDefId × AccountId × AccountId × Nat
abbrev ScopeKey := AssetDefId × Nat

structure Eligibility where
  asset : AssetDefId
  fi : AccountId
  rev : Nat
  enabled : Bool
  deriving DecidableEq, Inhabited

structure Attestation where
  asset : AssetDefId
  wallet : AccountId
  fi : AccountId
  ref : Nat
  rev : Nat
  enabled : Bool
  deriving DecidableEq, Inhabited

structure Link extends Attestation where
  fiRev : Nat
  attRev : Nat
  controller : Option Nat
  waterfall : Bool
  reverseWaterfall : Bool
  deriving DecidableEq, Inhabited

structure Binding where
  asset : AssetDefId
  wallet : AccountId
  uid : Nat
  deriving DecidableEq, Inhabited

structure Policy where
  asset : AssetDefId
  uid : Nat
  rev : Nat
  /-- Elements in the iteration order of the native ordered set. -/
  accounts : List AccountId
  holdingLimit : Option Nat
  jerusalem : Bool
  spendLimit : Option Nat
  outgoingLimit : Option Nat
  deriving DecidableEq, Inhabited

structure Escrow where
  key : Nat
  id : Nat
  asset : AssetDefId
  custody : AccountId
  remaining : Nat
  deriving Inhabited

structure Anchor where
  asset : AssetDefId
  incarnation : Nat
  rev : Nat
  count : Nat
  deriving DecidableEq, Inhabited

/-- `AssetUidEnrollmentV1`: enrollment governs every movement of the asset once this row exists. -/
structure Enrollment where
  asset : AssetDefId
  height : Nat
  deriving DecidableEq, Inhabited

def Eligibility.key (v : Eligibility) : OwnerKey := (v.asset, v.fi)
def Attestation.key (v : Attestation) : AttKey := (v.asset, v.wallet, v.fi, v.ref)
def Link.key (v : Link) : OwnerKey := (v.asset, v.wallet)
def fiValid (k : OwnerKey) (v : Eligibility) := v.key == k && v.rev != 0
def enrollmentValid (d : AssetDefId) (v : Enrollment) := v.asset == d && v.height != 0
def attValid (k : AttKey) (v : Attestation) :=
  v.key == k && v.ref != 0 && v.rev != 0 && v.wallet != v.fi
def linkShape (v : Link) :=
  v.rev != 0 && v.fiRev != 0 && v.attRev != 0 && v.ref != 0 && v.wallet != v.fi &&
    (!(v.waterfall || v.reverseWaterfall) || (v.enabled && v.controller.isSome))
def bindingValid (k : OwnerKey) (v : Binding) :=
  (v.asset, v.wallet) == k && v.uid != 0
def policyShape (v : Policy) :=
  v.uid != 0 && v.rev != 0 && !v.accounts.isEmpty
def nextRevision (old : Option Nat) (n : Nat) :=
  n == old.getD 0 + 1 && n < 2^64

/-- Projections of the native tables used by the four administrative handlers. -/
structure State where
  owner : AssetDefId → AccountId
  global : AssetDefId → Bool
  fi : OwnerKey → Row Eligibility
  att : AttKey → Row Attestation
  links : OwnerKey → Row Link
  binding : OwnerKey → Row Binding
  /-- Every occupied system row, including malformed or revoked rows, blocks FI enrollment. -/
  systemOccupied : OwnerKey → Bool
  policy : (AssetDefId × Nat) → Row Policy
  escrows : List Escrow
  enrollment : AssetDefId → Row Enrollment
  staking : StakingCustody
  incarnation : AssetDefId → Option Nat
  anchors : ScopeKey → Row Anchor
  instanceHash : Nat → Option Nat
  addressForSubject : AccountId → Option Nat
  /-- Hash-to-point derivation from the address. -/
  subjectForAddress : Nat → AccountId
  fiSize : Eligibility → Option Nat
  attSize : Attestation → Option Nat
  linkSize : Link → Option Nat
  anchorSize : Anchor → Option Nat
  scopeKeyEncodes : ScopeKey → Bool

abbrev Checks := List (Bool × Err)

def passed (cs : Checks) := cs.all Prod.fst

def checkAll {σ : Type} : Checks → Prog σ Unit
  | [] => pure ()
  | (b,e) :: cs => do require b e; checkAll cs

theorem checkAll_ok {σ : Type} (cs : Checks) (w w' : World σ) (u : Unit) :
    (checkAll cs).run w = .ok (u,w') ↔ passed cs = true ∧ w' = w := by
  induction cs generalizing w with
  | nil => cases u; simp [checkAll, passed, eq_comm]
  | cons c cs ih =>
    rcases c with ⟨b,e⟩
    isi_ok [checkAll, ih, passed, List.all_cons, Bool.and_eq_true]

theorem checkAll_within {σ : Type} (cs : Checks) (c : Effects) :
    (checkAll (σ := σ) cs).Within c := by
  induction cs with
  | nil => exact Prog.Within.pure _
  | cons p ps ih => cases p; unfold checkAll; effects [ih]

def install {σ : Type} (checks : World σ → Checks) (after : σ → σ) : Prog σ Unit := do
  let w ← view
  checkAll (checks w)
  modifyFam after

theorem install_ok (checks : World σ → Checks) (after : σ → σ) (w w' : World σ) :
    (install checks after).run w = .ok ((), w') ↔
      passed (checks w) = true ∧ w' = {w with fam := after w.fam} := by
  isi_ok [install, checkAll_ok]

theorem install_within (checks : World σ → Checks) (after : σ → σ) :
    (install checks after).Within Effects.tables := by
  unfold install
  effects [checkAll_within]

def observe {σ : Type} (checks : World σ → Checks) : Prog σ Unit := do
  let w ← view
  checkAll (checks w)

theorem observe_ok (checks : World σ → Checks) (w w' : World σ) :
    (observe checks).run w = .ok ((),w') ↔ passed (checks w) = true ∧ w' = w := by
  isi_ok [observe, checkAll_ok]

theorem observe_within (checks : World σ → Checks) : (observe checks).Within Effects.none := by
  unfold observe
  effects [checkAll_within]

end Iroha.Isi.Asset.Fi
