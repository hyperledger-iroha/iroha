import Iroha.Isi.Identity.Policy

/-! `ClaimIdentifier`. The opened output, the signatures and the digests are opaque; every equality,
window and lease comparison of the receipt is explicit. -/

namespace Iroha.Isi.Identity
open Iroha.Isi.Nexus

structure Execution where
  program : Nat
  backend : Backend
  proofMode : Bool
  digests : Nat × Nat × Nat
  associated : Nat
  input : Nat
  output : Nat
  outputCiphertext : Nat
  executedAt : Nat
  expires : Option Nat
  deriving DecidableEq

structure Opening where
  program : Nat
  input : Nat
  outputCiphertext : Nat
  parameterDigest : Nat
  evaluationDigest : Nat
  opened : Nat
  openedAt : Nat
  expires : Option Nat
  signature : Nat
  deriving DecidableEq

/-- `phone_retail_canonicality`. -/
structure Phone where
  network : Nat
  policy : Nat
  program : Nat
  input : Nat
  outputCiphertext : Nat
  opened : Nat
  uaid : Nat
  account : AccountId
  nullifier : Nat
  issuedAt : Nat
  expires : Nat
  signature : Nat
  deriving DecidableEq

structure Receipt where
  network : Nat
  policy : Nat
  account : AccountId
  uaid : Nat
  opaqueId : Nat
  receiptHash : Nat
  execution : Execution
  opening : Opening
  phone : Option Phone
  /-- `RamLfeReceiptAttestation::Signed`. -/
  signed : Bool
  attestation : Nat
  deriving DecidableEq

structure Crypto where
  /-- `hkdf_identifier_execution_metadata_v1`. -/
  metadata : Nat → Option (Nat × Nat × Nat)
  programHash : Nat → Nat
  /-- `identifier_hashes_from_output_hash`: opaque identifier and receipt hash. -/
  hashes : Nat → Nat → Nat × Nat
  /-- ML-DSA-87 verification over the complete V1 opening transcript. -/
  openingOk : AttestationKey → Opening → Bool
  /-- ML-DSA-87 verification over the complete V1 phone canonicality transcript. -/
  phoneOk : AttestationKey → Phone → Bool
  /-- ML-DSA-87 verification over the complete V1 identifier resolution transcript. -/
  receiptOk : AttestationKey → Receipt → Bool

/-- `validate_identifier_receipt_metadata`. -/
def metadataGuards (r : Receipt) : Guards :=
  [(r.execution.expires.all (fun e => decide (r.execution.executedAt < e)), .malformed),
   (r.receiptHash != 0, .malformed)]

/-- `expires - opened_at <= 120_000` over an open window at `now`. -/
def leaseOk (now opened : Nat) (expires : Option Nat) : Bool :=
  expires.any fun e => now != 0 && opened != 0 && decide (opened ≤ now) && decide (now < e) &&
    decide (opened < e) && decide (e - opened ≤ 120000)

/-- `validate_output_opening`. -/
def openingGuards (C : Crypto) (r : Receipt) (g : Program) : Guards :=
  let o := r.opening
  let x := r.execution
  [(o.program == x.program && o.input == x.input && o.outputCiphertext == x.outputCiphertext &&
     o.parameterDigest == x.digests.2.1 && o.evaluationDigest == x.digests.2.2, .policy),
   (o.opened != 0, .malformed), (o.expires.all (fun e => decide (o.openedAt < e)), .malformed),
   (C.openingOk g.opener o, .verification)]

/-- `validate_phone_retail_canonicality`. -/
def phoneCheck (C : Crypto) (s : State) (r : Receipt) (p : Policy) (g : Program) : Bool :=
  if !p.phoneRetail then r.phone.isNone
  else match r.phone, p.attestor with
    | some t, some k =>
      t.network == s.network && t.policy == p.id && t.program == p.program && t.program == g.id &&
      t.input == r.execution.input && t.outputCiphertext == r.execution.outputCiphertext &&
      t.opened == r.opening.opened && t.uaid == r.uaid && t.account == r.account &&
      k != g.resolver && k != g.opener && t.nullifier == r.opening.opened &&
      t.issuedAt == r.opening.openedAt && some t.expires == r.opening.expires && t.nullifier != 0 &&
      decide (t.issuedAt ≤ s.nowMs) && decide (s.nowMs < t.expires) &&
      decide (t.issuedAt < t.expires) && C.phoneOk k t
    | _, _ => false

/-- The hash the opaque identifier is derived from. -/
def Receipt.output (r : Receipt) (p : Policy) : Nat :=
  if p.phoneRetail then (r.phone.map (fun t => t.nullifier)).getD r.opening.opened else r.opening.opened

/-- `validate_program_receipt`. -/
def receiptGuards (C : Crypto) (s : State) (r : Receipt) (p : Policy) (g : Program) : Guards :=
  let x := r.execution
  [(g.backend.production && g.commitmentBackend.production && g.valid, .policy),
   (r.network == s.network && r.policy == p.id && p.owner == g.owner && p.program == g.id &&
     x.program == p.program && x.backend == .hkdf && x.backend == g.backend && !x.proofMode, .policy),
   (C.metadata g.commitment == some x.digests && x.associated == C.programHash g.id &&
     x.input != 0 && x.output != 0 && x.output == x.outputCiphertext, .policy),
   (leaseOk s.nowMs r.opening.openedAt r.opening.expires && x.executedAt == r.opening.openedAt &&
     x.expires == r.opening.expires && r.opening.opened == x.output, .policy)]
  ++ openingGuards C r g ++
  [(phoneCheck C s r p g, .verification),
   (r.opaqueId == (C.hashes p.program (r.output p)).1 &&
     r.receiptHash == (C.hashes p.program (r.output p)).2, .policy),
   (r.signed, .verification), (C.receiptOk g.resolver r, .verification)]

/-! ## The private binding transition -/

/-- `evict_expired_identifier_binding`. -/
def State.evict (s : State) (o : Nat) : Option State :=
  match s.claims.get o with
  | none => some s
  | some c =>
    if c.expires.any (fun e => decide (e ≤ s.nowMs)) then
      (s.accounts c.account).map (s.unbind o c.account)
    else some s

def bindGuards (s : State) (b : AccountId) (u : Nat) (r : Receipt) : Guards :=
  [(r.account == b, .policy), (r.uaid == u, .policy),
   (decide (r.execution.executedAt ≤ s.nowMs), .policy), (decide (r.opening.openedAt ≤ s.nowMs), .policy),
   (r.execution.expires.all (fun e => decide (s.nowMs < e)), .policy),
   (r.opening.expires.all (fun e => decide (s.nowMs < e)), .policy)]

/-- The identifier is free, or it is bound to this very account under this policy. -/
def freeGuards (s : State) (b : AccountId) (u : Nat) (r : Receipt) : Guards :=
  [((s.opaqueUaids.get r.opaqueId).all (· == u), .policy),
   ((s.claims.get r.opaqueId).all (fun c => c.policy == r.policy && c.uaid == u && c.account == b), .policy)]

def Receipt.claim (r : Receipt) (b : AccountId) (u : Nat) : Claim :=
  { policy := r.policy, opaqueId := r.opaqueId, receiptHash := r.receiptHash
    nullifier := r.phone.map (fun t => t.nullifier), uaid := u, account := b
    verifiedAt := r.execution.executedAt, expires := r.execution.expires }

def Account.add (q : Account) (o : Nat) : Account :=
  if q.opaques.contains o then q else { q with opaques := q.opaques ++ [o] }

def State.bindId (s : State) (b : AccountId) (q : Account) (u : Nat) (r : Receipt) : State :=
  { s.setAccount b (q.add r.opaqueId) with
    opaqueUaids := s.opaqueUaids.put r.opaqueId u
    claims := s.claims.put r.opaqueId (r.claim b u) }

/-- `apply_verified_identifier_claim`. -/
def applyClaim (b : AccountId) (r : Receipt) : Prog State Unit := do
  let w ← view
  let q ← expect (w.fam.accounts b) .notFound
  let u ← expect q.uaid .policy
  checkAll (bindGuards w.fam b u r)
  let s ← expect (w.fam.evict r.opaqueId) .notFound
  checkAll (freeGuards s b u r)
  let q' ← expect (s.accounts b) .notFound
  setFam (s.bindId b q' u r)

def claimGuards (C : Crypto) (a b : AccountId) (r : Receipt) (s : State) (p : Policy) (g : Program) :
    Guards :=
  [(p.phoneOk s, .policy), (p.allows a b, .unauthorized), (p.active, .policy), (g.active, .policy)]
  ++ metadataGuards r ++ receiptGuards C s r p g

/-- `ClaimIdentifier { account: b, receipt: r }`. -/
def ClaimId.exec (C : Crypto) (a b : AccountId) (r : Receipt) : Prog State Unit := do
  let w ← view
  let p ← expect (w.fam.policies.get r.policy) .notFound
  let g ← expect (w.fam.programs.get p.program) .notFound
  checkAll (claimGuards C a b r w.fam p g)
  applyClaim b r

/-- What the binding transition requires and leaves. -/
def Bound (b : AccountId) (r : Receipt) (w w' : W) : Prop :=
  ∃ q, w.fam.accounts b = some q ∧ ∃ u, q.uaid = some u ∧ (bindGuards w.fam b u r).hold ∧
  ∃ s, w.fam.evict r.opaqueId = some s ∧ (freeGuards s b u r).hold ∧
  ∃ q', s.accounts b = some q' ∧ w' = { w with fam := s.bindId b q' u r }

theorem applyClaim_ok {b r} {w w' : W} {x : Unit} :
    (applyClaim b r).run w = .ok (x, w') ↔ Bound b r w w' := by
  cases x
  isi_ok [applyClaim, checkAll_ok, Bound]

theorem ClaimId.ok_iff (C : Crypto) (a b : AccountId) (r : Receipt) (w w' : W) :
    (ClaimId.exec C a b r).run w = .ok ((), w') ↔ ∃ p, w.fam.policies.get r.policy = some p ∧
      ∃ g, w.fam.programs.get p.program = some g ∧ (claimGuards C a b r w.fam p g).hold ∧
        Bound b r w w' := by
  isi_ok [ClaimId.exec, checkAll_ok, applyClaim_ok]

theorem ClaimId.within (C : Crypto) (a b : AccountId) (r : Receipt) :
    (ClaimId.exec C a b r).Within Effects.tables := by
  unfold ClaimId.exec applyClaim; effects [checkAll_within]

/-- The policy owner or the claiming account submits, under an active policy and program. -/
theorem ClaimId.authority {C a b r} {w w' : W} (h : (ClaimId.exec C a b r).run w = .ok ((), w')) :
    ∃ p g, w.fam.policies.get r.policy = some p ∧ w.fam.programs.get p.program = some g ∧
      (a = p.owner ∨ a = b) ∧ p.active = true ∧ g.active = true ∧ p.owner = g.owner := by
  obtain ⟨p, hp, g, hg, hc, _⟩ := (ok_iff ..).1 h
  have h1 := hc.nth 1 rfl
  have h7 := hc.nth 7 rfl
  simp only [Policy.allows, Bool.or_eq_true, beq_iff_eq, Bool.and_eq_true] at h1 h7
  exact ⟨p, g, hp, hg, h1, hc.nth 2 rfl, hc.nth 3 rfl, h7.1.1.1.1.1.2⟩

/-- The receipt was issued to this account, opened at most two minutes ago and still valid. -/
theorem ClaimId.lease {C a b r} {w w' : W} (h : (ClaimId.exec C a b r).run w = .ok ((), w')) :
    r.account = b ∧ ∃ e, r.execution.expires = some e ∧ w.fam.nowMs < e ∧
      e ≤ r.execution.executedAt + 120000 := by
  obtain ⟨p, hp, g, hg, hc, q, hq, u, hu, hb, _⟩ := (ok_iff ..).1 h
  have h9 := hc.nth 9 rfl
  simp only [Bool.and_eq_true, beq_iff_eq] at h9
  obtain ⟨⟨⟨h1, h2⟩, h3⟩, _⟩ := h9
  unfold leaseOk at h1
  cases he : r.opening.expires with
  | none => rw [he] at h1; cases h1
  | some e =>
    rw [he] at h1
    simp only [Option.any_some, Bool.and_eq_true, decide_eq_true_eq] at h1
    have h0 := hb.nth 0 rfl
    simp only [beq_iff_eq] at h0
    exact ⟨h0, e, h3.trans he, h1.1.1.2, by rw [h2]; omega⟩

end Iroha.Isi.Identity
