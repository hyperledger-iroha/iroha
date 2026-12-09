import Iroha.Isi.Nexus.FeeValue

/-! `RegisterVerifiedFeeSponsorVaultAllocation`: a relay spend lease over a funded vault. Hashes,
the proof envelope decoder and the FASTPQ verifier are opaque; every comparison with the claim, the
frozen policy, the vault and the stored rows is explicit. -/

namespace Iroha.Isi.Nexus.Fee

/-- One scale unit of an integer amount (`scale() == 0`). -/
@[irreducible] def whole : Nat := 10 ^ 28
@[irreducible] def u128Max : Nat := 2 ^ 128 - 1

structure Binding where
  id : Nat
  source : Nat
  /-- `verified_effect_type == "fee_sponsor_vault_allocation"`. -/
  effect : Bool
  policyCommitment : Nat
  claimDigest : Nat
  asset : Option AssetDefId

structure Envelope where
  source : DataSpaceId
  manifestRoot : Nat
  daCommitment : Bool
  committed : Option Nat
  binding : Option Binding

structure Claim where
  program : ProgramId
  revision : Nat
  asset : AssetDefId
  amount : Nat
  source : DataSpaceId
  sourceHeight : Nat
  sourceRoot : Nat
  expires : Nat
  lease : Nat
  deriving DecidableEq

structure Msg extends Claim where
  manifestRoot : Nat
  payload : Nat
  payloadLen : Nat
  expirySlot : Option Nat

structure Verified where
  slot : Nat
  txSet : Nat
  statement : Nat
  proof : Nat

structure Crypto where
  sourceRoot : ProgramId → Nat → AssetDefId → Nat → DataSpaceId → Nat → Nat
  claimDigest : Claim → Nat
  policyCommitment : Nat → Nat
  payloadHash : Nat → Nat
  payloadLimit : Nat
  decode : Nat → Option Envelope
  verify : Envelope → Option Nat → Option Verified

/-- `same_fee_sponsor_vault_allocation_apart_from_verifier_digests`. -/
def Alloc.same (x y : Alloc) : Bool :=
  { x with statement := 0, proof := 0 } == { y with statement := 0, proof := 0 }

def Alloc.key (r : Alloc) : ProgramId × AssetDefId × Nat := (r.program, r.asset, r.lease)

/-- The lease identifier is free and the route has no other live lease. -/
def Alloc.compatible (x : Alloc) (s : State) (c : Alloc) : Bool :=
  x.same c || (x.lease != c.lease && !(x.program == c.program && x.revision == c.revision &&
    x.asset == c.asset && x.source == c.source && decide (s.height ≤ x.expires)))

namespace Register

def guards (w : W) (a : AccountId) (m : Msg) (p : Program) : Guards :=
  [(manages w a m.program, .unauthorized),
   (p.lifecycle == .active && p.active == some m.revision &&
     (w.fam.revisions.get (m.program, m.revision)).isSome, .policy),
   ((w.ledger.spec m.asset).isSome, .notFound), (w.fam.global m.asset, .policy),
   (m.amount != 0, .malformed)]

def claimGuards (C : Crypto) (s : State) (m : Msg) (v : Nat) : Guards :=
  [(m.sourceHeight != 0 && decide (m.sourceHeight ≤ s.height) && m.sourceRoot != 0 &&
     m.lease != 0, .malformed),
   (m.sourceRoot == C.sourceRoot m.program m.revision m.asset v m.source m.sourceHeight, .policy),
   (decide (s.height ≤ m.expires), .policy), (m.manifestRoot != 0, .malformed),
   ((s.axt.bind fun es => es.find? (fun e => e.1 == m.source)).any (fun e => e.2 == m.manifestRoot),
     .policy),
   (m.payloadLen != 0, .malformed), (decide (m.payloadLen ≤ C.payloadLimit), .malformed),
   (m.expirySlot.all (fun e => decide (s.height ≤ e)), .policy),
   (m.expirySlot == some m.expires, .policy)]

def committedOk (m : Msg) (e : Envelope) : Bool :=
  e.committed.all fun c => m.amount % whole == 0 && decide (m.amount / whole ≤ u128Max) &&
    c == m.amount / whole

def envelopeGuards (m : Msg) (e : Envelope) : Guards :=
  [(e.source == m.source && e.manifestRoot == m.manifestRoot, .verification),
   (!e.daCommitment, .verification), (committedOk m e, .verification)]

def bindingGuards (C : Crypto) (m : Msg) (b : Binding) : Guards :=
  [(b.source == m.source.id && b.effect, .verification),
   (b.policyCommitment == C.policyCommitment m.manifestRoot, .verification),
   (b.claimDigest == C.claimDigest m.toClaim, .verification),
   (b.asset == some m.asset, .verification)]

def candidate (C : Crypto) (s : State) (m : Msg) (b : Binding) : Alloc :=
  { program := m.program, revision := m.revision, asset := m.asset, amount := m.amount
    source := m.source, sourceHeight := m.sourceHeight, sourceRoot := m.sourceRoot
    expires := m.expires, lease := m.lease, payloadHash := C.payloadHash m.payload
    verifiedAt := s.height, manifestRoot := m.manifestRoot, binding := b.id
    statement := 0, proof := 0 }

def stored (s : State) (x : Alloc) (v : Verified) : State :=
  { s with allocs := s.allocs.put x.key { x with statement := v.statement, proof := v.proof } }

/-- The new-lease branch of admission, then verification, then the write. -/
def admit (C : Crypto) (m : Msg) (p : Program) (v : Nat) (e : Envelope) (x : Alloc) :
    Prog State Unit := do
  let w ← view
  require (p.scheduled.all (fun s => decide (x.expires < s.2))) .policy
  let lk ← expect (w.fam.locked m.program m.asset) .policy
  let rq ← expect (checkedAdd lk m.amount) .arithmetic
  require (decide (rq ≤ v)) .policy
  let r ← expect (C.verify e m.expirySlot) .verification
  require (r.slot == m.sourceHeight && r.txSet == C.claimDigest m.toClaim) .verification
  setFam (stored w.fam x r)

def exec (C : Crypto) (a : AccountId) (m : Msg) : Prog State Unit := do
  let w ← view
  require (m.revision != 0) .malformed
  let p ← expect (w.fam.programs.get m.program) .notFound
  checkAll (guards w a m p)
  let v ← expect (w.fam.vaults.get (m.program, m.asset)) .notFound
  checkAll (claimGuards C w.fam m v)
  let e ← expect (C.decode m.payload) .verification
  checkAll (envelopeGuards m e)
  let b ← expect e.binding .verification
  checkAll (bindingGuards C m b)
  require (w.fam.allocs.all fun r => r.2.compatible w.fam (candidate C w.fam m b)) .policy
  match w.fam.allocs.get (candidate C w.fam m b).key with
  | some x => require (x.same (candidate C w.fam m b)) .alreadyExists
  | none => admit C m p v e (candidate C w.fam m b)

/-- What the new-lease branch requires and leaves. -/
def Admitted (C : Crypto) (m : Msg) (p : Program) (v : Nat) (e : Envelope) (x : Alloc)
    (w w' : W) : Prop :=
  p.scheduled.all (fun s => decide (x.expires < s.2)) = true ∧
  ∃ lk, w.fam.locked m.program m.asset = some lk ∧ ∃ rq, checkedAdd lk m.amount = some rq ∧ rq ≤ v ∧
  ∃ r, C.verify e m.expirySlot = some r ∧ r.slot = m.sourceHeight ∧
    r.txSet = C.claimDigest m.toClaim ∧ w' = { w with fam := stored w.fam x r }

/-- What the handler requires before it consults the stored row. -/
def Checked (C : Crypto) (a : AccountId) (m : Msg) (w : W) (p : Program) (v : Nat) (e : Envelope)
    (b : Binding) : Prop :=
  m.revision ≠ 0 ∧ w.fam.programs.get m.program = some p ∧ (guards w a m p).hold ∧
  w.fam.vaults.get (m.program, m.asset) = some v ∧ (claimGuards C w.fam m v).hold ∧
  C.decode m.payload = some e ∧ (envelopeGuards m e).hold ∧ e.binding = some b ∧
  (bindingGuards C m b).hold ∧
  (w.fam.allocs.all fun r => r.2.compatible w.fam (candidate C w.fam m b)) = true

/-- Repeating a recorded lease changes nothing; a new lease is admitted and verified. -/
def Result (C : Crypto) (m : Msg) (p : Program) (v : Nat) (e : Envelope) (x : Alloc)
    (w w' : W) : Prop :=
  match w.fam.allocs.get x.key with
  | some y => y.same x = true ∧ w' = w
  | none => Admitted C m p v e x w w'

theorem admit_ok {C m p v e x} {w w' : W} {u : Unit} :
    (admit C m p v e x).run w = .ok (u, w') ↔ Admitted C m p v e x w w' := by
  cases u
  isi_ok [admit, Admitted]

theorem ok_iff (C : Crypto) (a : AccountId) (m : Msg) (w w' : W) :
    (exec C a m).run w = .ok ((), w') ↔ ∃ p v e b, Checked C a m w p v e b ∧
      Result C m p v e (candidate C w.fam m b) w w' := by
  have hb : ∀ p v e b, (match w.fam.allocs.get (candidate C w.fam m b).key with
      | some x => require (x.same (candidate C w.fam m b)) .alreadyExists
      | none => admit C m p v e (candidate C w.fam m b) : Prog State Unit).run w = .ok ((), w') ↔
      Result C m p v e (candidate C w.fam m b) w w' := by
    intro p v e b
    unfold Result
    split
    · exact require_ok_iff
    · exact admit_ok
  unfold exec Checked
  simp only [bind_ok_iff, view_ok_iff, require_ok_iff, expect_ok_iff, checkAll_ok, bne_iff_ne]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨h1, rfl⟩, p, _, ⟨hp, rfl⟩, _, _, ⟨h2, rfl⟩, v, _, ⟨hv, rfl⟩,
      _, _, ⟨h3, rfl⟩, e, _, ⟨he, rfl⟩, _, _, ⟨h4, rfl⟩, b, _, ⟨hbd, rfl⟩, _, _, ⟨h5, rfl⟩, _, _,
      ⟨h6, rfl⟩, hr⟩
    exact ⟨p, v, e, b, ⟨h1, hp, h2, hv, h3, he, h4, hbd, h5, h6⟩, (hb p v e b).1 hr⟩
  · rintro ⟨p, v, e, b, ⟨h1, hp, h2, hv, h3, he, h4, hbd, h5, h6⟩, hr⟩
    exact ⟨w, w, ⟨rfl, rfl⟩, (), w, ⟨h1, rfl⟩, p, w, ⟨hp, rfl⟩, (), w, ⟨h2, rfl⟩, v, w, ⟨hv, rfl⟩,
      (), w, ⟨h3, rfl⟩, e, w, ⟨he, rfl⟩, (), w, ⟨h4, rfl⟩, b, w, ⟨hbd, rfl⟩, (), w, ⟨h5, rfl⟩, (),
      w, ⟨h6, rfl⟩, (hb p v e b).2 hr⟩

theorem within (C : Crypto) (a : AccountId) (m : Msg) :
    (exec C a m).Within Effects.tables := by
  unfold exec admit; effects [checkAll_within]

theorem authority {C a m w w'} (h : (exec C a m).run w = .ok ((), w')) :
    manages w a m.program = true := by
  obtain ⟨p, v, e, b, hc, _⟩ := (ok_iff ..).1 h
  exact hc.2.2.1.nth 0 rfl

/-- The lease belongs to the exact active revision, and its amount is positive. -/
theorem active {C a m w w'} (h : (exec C a m).run w = .ok ((), w')) : m.amount ≠ 0 ∧
    ∃ p, w.fam.programs.get m.program = some p ∧ p.lifecycle = .active ∧
      p.active = some m.revision := by
  obtain ⟨p, v, e, b, hc, _⟩ := (ok_iff ..).1 h
  have h1 := hc.2.2.1.nth 1 rfl
  have h2 := hc.2.2.1.nth 4 rfl
  simp only [Bool.and_eq_true, beq_iff_eq, bne_iff_ne] at h1 h2
  exact ⟨h2, p, hc.2.1, h1.1.1, h1.1.2⟩

end Register
end Iroha.Isi.Nexus.Fee
