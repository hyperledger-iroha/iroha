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

/-- `validate_program_policy`: proof mode and the diagnostic BFV backends are refused, so the BFV
parameter branches are unreachable. -/
def Program.valid (p : Program) : Bool :=
  p.backend == p.commitmentBackend && !p.proofMode &&
    (p.backend.production && p.resolver.mlDsa87 && p.opener.mlDsa87)

theorem Program.admitted_keys {p : Program} (h : p.valid = true) :
    p.resolver.mlDsa87 = true ∧ p.opener.mlDsa87 = true := by
  simp only [valid, Bool.and_eq_true] at h
  exact ⟨h.2.1.2, h.2.2⟩

def RegisterProgram.guards (a : AccountId) (p : Program) (s : State) : Guards :=
  [(a == p.owner, .unauthorized), ((s.programs.get p.id).isNone, .alreadyExists), (p.valid, .policy)]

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

/-- A registered program is new and uses the production backend with two ML-DSA-87 roles. -/
theorem RegisterProgram.sound {a p} {w w' : W}
    (h : (RegisterProgram.exec a p).run w = .ok ((), w')) : w.fam.programs.get p.id = none ∧
      w'.fam.programs.get p.id = some p ∧ p.proofMode = false ∧ p.backend = .hkdf ∧
      p.resolver.mlDsa87 = true ∧ p.opener.mlDsa87 = true := by
  obtain ⟨hg, rfl⟩ := (ok_iff ..).1 h
  have h1 := hg.nth 1 rfl
  have h2 := hg.nth 2 rfl
  simp only [Option.isNone_iff_eq_none, Program.valid, Bool.and_eq_true, Bool.not_eq_true'] at h1 h2
  refine ⟨h1, by simp, h2.1.2, ?_, h2.2.1.2, h2.2.2⟩
  cases hb : p.backend
  · rfl
  · rw [hb] at h2; simp [Backend.production] at h2
  · rw [hb] at h2; simp [Backend.production] at h2

/-- Registration needs no permission: for a fresh identifier any account may become the owner. -/
theorem RegisterProgram.permissionless (a : AccountId) (p : Program) (w : W) (ho : p.owner = a)
    (hf : w.fam.programs.get p.id = none) (hv : p.valid = true) :
    (RegisterProgram.exec a p).run w =
      .ok ((), { w with fam := { w.fam with programs := w.fam.programs.put p.id p } }) := by
  refine (ok_iff ..).2 ⟨?_, rfl⟩
  intro g hg
  simp only [guards, List.mem_cons, List.not_mem_nil, or_false] at hg
  rcases hg with rfl | rfl | rfl <;> simp [ho, hf, hv]

/-- Owner-only change of the `active` flag. -/
def setProgram (a : AccountId) (id : Nat) (on : Bool) (check : Program → Bool) : Prog State Unit := do
  let w ← view
  let p ← expect (w.fam.programs.get id) .notFound
  checkAll [(a == p.owner, .unauthorized), (p.active == !on, .policy), (check p, .policy)]
  setFam { w.fam with programs := w.fam.programs.put id { p with active := on } }

theorem setProgram_ok {a id on check} {w w' : W} :
    (setProgram a id on check).run w = .ok ((), w') ↔ ∃ p, w.fam.programs.get id = some p ∧
      Guards.hold [(a == p.owner, .unauthorized), (p.active == !on, .policy), (check p, .policy)] ∧
      w' = { w with fam := { w.fam with programs := w.fam.programs.put id { p with active := on } } } := by
  isi_ok [setProgram, checkAll_ok]

theorem setProgram_within {a id on check} :
    (setProgram a id on check).Within Effects.tables := by
  unfold setProgram; effects [checkAll_within]

/-- `ActivateRamLfeProgramPolicy` revalidates the stored program. -/
def ActivateProgram.exec (a : AccountId) (id : Nat) : Prog State Unit :=
  setProgram a id true Program.valid

theorem ActivateProgram.ok_iff (a : AccountId) (id : Nat) (w w' : W) :
    (ActivateProgram.exec a id).run w = .ok ((), w') ↔ ∃ p, w.fam.programs.get id = some p ∧
      Guards.hold [(a == p.owner, .unauthorized), (p.active == !true, .policy),
        (p.valid, .policy)] ∧
      w' = { w with fam := { w.fam with
        programs := w.fam.programs.put id { p with active := true } } } := setProgram_ok

theorem ActivateProgram.within (a : AccountId) (id : Nat) :
    (ActivateProgram.exec a id).Within Effects.tables := setProgram_within

/-- `DeactivateRamLfeProgramPolicy`. -/
def DeactivateProgram.exec (a : AccountId) (id : Nat) : Prog State Unit :=
  setProgram a id false (fun _ => true)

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
