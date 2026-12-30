import Iroha.Isi.Nexus.Base

/-!
# RAM-LFE program policies and identifier claims: tables

`smartcontracts/isi/{ram_lfe,identifier}.rs`. Identifiers and digests are numbers.
A zero digest is the all-zero `Hash`. Whole records are stored, including the authority keys.
-/

namespace Iroha.Isi.Identity
open Iroha.Isi.Nexus

inductive Backend where | hkdf | bfvAffine | bfvProgrammed
  deriving DecidableEq, Repr

/-- `RamLfeBackend::require_production_support`. -/
def Backend.production : Backend → Bool
  | .hkdf => true
  | _ => false

/-- Observations of the exact committed public parameters, independent of the policy tags.
Norito decoding, cryptographic validation and digest construction remain abstract.
The programmed decoder validates the encryption profile, evaluation keys and proof metadata. -/
inductive BfvMaterial where
  | invalid
  | affine (canonical validated digests : Bool)
  | programmed (validated signed canonical : Bool)
  deriving DecidableEq, Repr

/-- Backend-specific success of the material checks in `taira_bfv_parameter_digests`. -/
def BfvMaterial.matchesBackend : BfvMaterial → Backend → Bool
  | .affine canonical validated digests, .bfvAffine => canonical && validated && digests
  | .programmed validated signed canonical, .bfvProgrammed => validated && signed && canonical
  | _, _ => false

/-- An exact public-key identity and the outcome of `require_attestation_key` on that key.
`mlDsa87` includes structural admission. Key parsing and cryptography remain abstract. -/
structure AttestationKey where
  identity : Nat
  mlDsa87 : Bool
  deriving DecidableEq, Repr

/-- `RamLfeProgramPolicy`; `proofMode` is `RamLfeVerificationMode::Proof`. -/
structure Program where
  id : Nat
  owner : AccountId
  backend : Backend
  proofMode : Bool
  commitmentBackend : Backend
  commitment : Nat
  publicParameters : BfvMaterial
  resolver : AttestationKey
  opener : AttestationKey
  active : Bool
  note : Nat
  deriving DecidableEq, Repr

/-- `IdentifierPolicy`. `phoneKind` is `kind == "phone"`, `retailRule` is `business_rule == "retail"`. -/
structure Policy where
  id : Nat
  phoneKind : Bool
  retailRule : Bool
  owner : AccountId
  /-- `IdentifierNormalization::PhoneE164`. -/
  e164 : Bool
  program : Nat
  attestor : Option AttestationKey
  active : Bool
  note : Nat
  deriving DecidableEq, Repr

def Policy.phoneRetail (p : Policy) : Bool := p.phoneKind && p.retailRule

/-- `IdentifierClaimRecord`. -/
structure Claim where
  policy : Nat
  opaqueId : Nat
  receiptHash : Nat
  nullifier : Option Nat
  uaid : Nat
  account : AccountId
  verifiedAt : Nat
  expires : Option Nat
  deriving DecidableEq, Repr

/-- The account fields of this family. -/
structure Account where
  uaid : Option Nat
  opaques : List Nat
  deriving DecidableEq, Repr

structure State where
  nowMs : Nat
  network : Nat
  /-- Exact `is_taira_testnet` predicate on the transaction's trusted chain ID. -/
  isTaira : Bool
  /-- The program identifier whose text is `phone_retail`. -/
  phoneProgram : Nat
  accounts : AccountId → Option Account
  programs : Table Nat Program
  policies : Table Nat Policy
  claims : Table Nat Claim
  opaqueUaids : Table Nat Nat

abbrev W := World State

def State.setAccount (s : State) (a : AccountId) (r : Account) : State :=
  { s with accounts := fun b => if b = a then some r else s.accounts b }

/-! ## RAM-LFE program policies -/

/-- `validate_policy_header` checks both authorities and the signed mode on every chain. -/
def Program.header (p : Program) (isTaira : Bool) : Bool :=
  p.backend == p.commitmentBackend && !p.proofMode &&
    ((isTaira || p.backend.production) && p.resolver.mlDsa87 && p.opener.mlDsa87)

/-- `validate_program_policy` always uses the production header for identifier claims. -/
def Program.valid (p : Program) : Bool := p.header false

/-- `validate_program_policy_for_chain` rechecks BFV material on registration and activation. -/
def Program.validForChain (p : Program) (isTaira : Bool) : Bool :=
  p.header isTaira && (p.backend == .hkdf || p.publicParameters.matchesBackend p.backend)

/-- A successful dispatch requires either HKDF or matching, validated Taira BFV material. -/
def Program.Admitted (p : Program) (isTaira : Bool) : Prop :=
  p.backend = p.commitmentBackend ∧ p.proofMode = false ∧
  p.resolver.mlDsa87 = true ∧ p.opener.mlDsa87 = true ∧
  (p.backend = .hkdf ∨ isTaira = true ∧ p.publicParameters.matchesBackend p.backend = true)

theorem Program.admitted_iff (p : Program) (isTaira : Bool) :
    p.validForChain isTaira = true ↔ p.Admitted isTaira := by
  cases hb : p.backend <;>
    simp [validForChain, header, Admitted, hb, Backend.production, and_assoc, and_left_comm, and_comm]

theorem Program.production_iff (p : Program) : p.validForChain false = p.valid := by
  cases hb : p.backend <;> simp [validForChain, valid, header, hb, Backend.production]

theorem Program.admitted_keys {p : Program} (h : p.valid = true) :
    p.resolver.mlDsa87 = true ∧ p.opener.mlDsa87 = true := by
  simp only [valid, header, Bool.and_eq_true] at h
  exact ⟨h.2.1.2, h.2.2⟩

def RegisterProgram.guards (a : AccountId) (p : Program) (s : State) : Guards :=
  [(a == p.owner, .unauthorized), ((s.programs.get p.id).isNone, .alreadyExists),
   (p.validForChain s.isTaira, .policy)]

/-- `RegisterRamLfeProgramPolicy`. -/
def RegisterProgram.exec (a : AccountId) (p : Program) : Prog State Unit := do
  let w ← view
  checkAll (RegisterProgram.guards a p w.fam)
  setFam { w.fam with programs := w.fam.programs.put p.id p }

theorem RegisterProgram.ok_iff (a : AccountId) (p : Program) (w w' : W) :
    (RegisterProgram.exec a p).run w = .ok ((), w') ↔ (RegisterProgram.guards a p w.fam).hold ∧
      w' = { w with fam := { w.fam with programs := w.fam.programs.put p.id p } } := by
  isi_ok [RegisterProgram.exec, checkAll_ok]

theorem RegisterProgram.within (a : AccountId) (p : Program) :
    (RegisterProgram.exec a p).Within Effects.tables := by
  unfold RegisterProgram.exec; effects [checkAll_within]

theorem RegisterProgram.authority {a p} {w w' : W}
    (h : (RegisterProgram.exec a p).run w = .ok ((), w')) : a = p.owner := by
  simpa using ((ok_iff ..).1 h).1.nth 0 rfl

/-- A registered program is fresh and satisfies all admission rules of its serving chain. -/
theorem RegisterProgram.sound {a p} {w w' : W}
    (h : (RegisterProgram.exec a p).run w = .ok ((), w')) : w.fam.programs.get p.id = none ∧
      w'.fam.programs.get p.id = some p ∧ p.Admitted w.fam.isTaira := by
  obtain ⟨hg, rfl⟩ := (ok_iff ..).1 h
  exact ⟨by simpa using hg.nth 1 rfl, by simp, (p.admitted_iff _).1 (hg.nth 2 rfl)⟩

/-- Every ordinary chain retains the production-only backend requirement. -/
theorem RegisterProgram.production {a p} {w w' : W} (hc : w.fam.isTaira = false)
    (h : (RegisterProgram.exec a p).run w = .ok ((), w')) :
    p.proofMode = false ∧ p.backend = .hkdf ∧ p.resolver.mlDsa87 = true ∧ p.opener.mlDsa87 = true := by
  obtain ⟨_, _, _, hp, hr, ho, hb⟩ := sound h
  exact ⟨hp, by simpa [hc] using hb, hr, ho⟩

/-- Registration needs no permission: for a fresh identifier any account may become the owner. -/
theorem RegisterProgram.permissionless (a : AccountId) (p : Program) (w : W) (ho : p.owner = a)
    (hf : w.fam.programs.get p.id = none) (hv : p.validForChain w.fam.isTaira = true) :
    (RegisterProgram.exec a p).run w =
      .ok ((), { w with fam := { w.fam with programs := w.fam.programs.put p.id p } }) := by
  refine (ok_iff ..).2 ⟨?_, rfl⟩
  intro g hg
  simp only [guards, List.mem_cons, List.not_mem_nil, or_false] at hg
  rcases hg with rfl | rfl | rfl <;> simp [ho, hf, hv]

/-- Owner-only change of the `active` flag. -/
def setProgram (a : AccountId) (id : Nat) (on : Bool) (check : Program → Bool → Bool) : Prog State Unit := do
  let w ← view
  let p ← expect (w.fam.programs.get id) .notFound
  checkAll [(a == p.owner, .unauthorized), (p.active == !on, .policy), (check p w.fam.isTaira, .policy)]
  setFam { w.fam with programs := w.fam.programs.put id { p with active := on } }

theorem setProgram_ok {a id on check} {w w' : W} :
    (setProgram a id on check).run w = .ok ((), w') ↔ ∃ p, w.fam.programs.get id = some p ∧
      Guards.hold [(a == p.owner, .unauthorized), (p.active == !on, .policy),
        (check p w.fam.isTaira, .policy)] ∧
      w' = { w with fam := { w.fam with programs := w.fam.programs.put id { p with active := on } } } := by
  isi_ok [setProgram, checkAll_ok]

theorem setProgram_within {a id on check} :
    (setProgram a id on check).Within Effects.tables := by
  unfold setProgram; effects [checkAll_within]

/-- `ActivateRamLfeProgramPolicy` revalidates the stored program. -/
def ActivateProgram.exec (a : AccountId) (id : Nat) : Prog State Unit :=
  setProgram a id true Program.validForChain

theorem ActivateProgram.ok_iff (a : AccountId) (id : Nat) (w w' : W) :
    (ActivateProgram.exec a id).run w = .ok ((), w') ↔ ∃ p, w.fam.programs.get id = some p ∧
      Guards.hold [(a == p.owner, .unauthorized), (p.active == !true, .policy),
        (p.validForChain w.fam.isTaira, .policy)] ∧
      w' = { w with fam := { w.fam with
        programs := w.fam.programs.put id { p with active := true } } } := setProgram_ok

theorem ActivateProgram.within (a : AccountId) (id : Nat) :
    (ActivateProgram.exec a id).Within Effects.tables := setProgram_within

/-- Activation revalidates the stored commitment against the current chain. -/
theorem ActivateProgram.sound {a id} {w w' : W}
    (h : (ActivateProgram.exec a id).run w = .ok ((), w')) :
    ∃ p, w.fam.programs.get id = some p ∧ p.Admitted w.fam.isTaira := by
  obtain ⟨p, hp, hg, _⟩ := (ok_iff ..).1 h
  exact ⟨p, hp, (p.admitted_iff _).1 (hg.nth 2 rfl)⟩

/-- `DeactivateRamLfeProgramPolicy`. -/
def DeactivateProgram.exec (a : AccountId) (id : Nat) : Prog State Unit :=
  setProgram a id false (fun _ _ => true)

theorem DeactivateProgram.ok_iff (a : AccountId) (id : Nat) (w w' : W) :
    (DeactivateProgram.exec a id).run w = .ok ((), w') ↔ ∃ p, w.fam.programs.get id = some p ∧
      Guards.hold [(a == p.owner, .unauthorized), (p.active == !false, .policy), (true, .policy)] ∧
      w' = { w with fam := { w.fam with
        programs := w.fam.programs.put id { p with active := false } } } := setProgram_ok

theorem DeactivateProgram.within (a : AccountId) (id : Nat) :
    (DeactivateProgram.exec a id).Within Effects.tables := setProgram_within

theorem ActivateProgram.authority {a id} {w w' : W}
    (h : (ActivateProgram.exec a id).run w = .ok ((), w')) :
    ∃ p, w.fam.programs.get id = some p ∧ p.owner = a ∧ p.active = false ∧
      w'.fam.programs.get id = some { p with active := true } := by
  obtain ⟨p, hp, hg, rfl⟩ := (ok_iff ..).1 h
  have h0 := hg.nth 0 rfl
  have h1 := hg.nth 1 rfl
  simp at h0 h1
  exact ⟨p, hp, h0.symm, h1, by simp⟩

theorem DeactivateProgram.authority {a id} {w w' : W}
    (h : (DeactivateProgram.exec a id).run w = .ok ((), w')) :
    ∃ p, w.fam.programs.get id = some p ∧ p.owner = a ∧ p.active = true ∧
      w'.fam.programs.get id = some { p with active := false } := by
  obtain ⟨p, hp, hg, rfl⟩ := (ok_iff ..).1 h
  have h0 := hg.nth 0 rfl
  have h1 := hg.nth 1 rfl
  simp at h0 h1
  exact ⟨p, hp, h0.symm, h1, by simp⟩

end Iroha.Isi.Identity
