import Iroha.Isi.SorafsMarket.Common

/-!
# SoraFS proof outcomes: records, signer policies and the event journal

Signatures, key encodings and canonical digests are opaque Booleans and functions. Revisions,
validity windows, status and proof-presence rules, permissions and the journal are exact.
-/

namespace Iroha.Isi.SorafsMarket.Outcome

structure Policy where
  version : Nat
  provider : Nat
  revision : Nat
  predecessor : Option Nat
  admission : Nat
  pdpKey : Nat
  potrKey : Nat
  gatewayKey : Nat
  start : Nat
  stop : Nat
  deriving DecidableEq, Repr

/-- `validate_signer_policy`; `keysOk` is the decoding of the three public keys. -/
def Policy.valid (keysOk : Policy → Bool) (p : Policy) : Bool :=
  p.version == 1 && p.provider != 0 && p.revision != 0 && p.admission != 0 && p.start != 0 &&
  decide (p.start ≤ p.stop) && ((p.revision == 1) == p.predecessor.isNone) &&
  p.predecessor != some 0 && keysOk p

structure PolicyRec where
  policy : Policy
  digest : Nat
  by_ : AccountId
  at_ : Nat
  deriving DecidableEq, Repr

inductive Kind where | pdp | potr deriving DecidableEq, Repr

/-- `PdpTerminalDecisionV1`. -/
inductive Decision where
  | accepted | late | future | invalidProof | expired | other (n : Nat)
  deriving DecidableEq, Repr

/-- `PdpGovernanceArchiveV1`. The proof carries the provider's signature; nothing signs the archive
itself. -/
structure Archive where
  version : Nat
  sequence : Nat
  challenge : Nat
  commitment : Nat
  manifest : Nat
  provider : Nat
  epoch : Nat
  admission : Nat
  issued : Nat
  deadline : Nat
  decided : Nat
  decision : Decision
  /-- The provider-signed proof: digest, signer key, challenge it answers and its own binding. -/
  proof : Option (Nat × Nat × Nat × Bool)
  segments : Nat
  leaves : Nat
  bytes : Nat
  /-- The embedded challenge decodes, is well formed and matches the archive's identity fields. -/
  challengeOk : Bool
  deriving DecidableEq, Repr

/-- A decision that must carry a proof, and one that may. -/
def Decision.requires : Decision → Bool
  | .accepted | .late | .future => true
  | _ => false
def Decision.allows : Decision → Bool
  | .accepted | .late | .future | .invalidProof => true
  | _ => false

/-- `PdpGovernanceArchiveV1::validate`; `signed d k` is the provider signature over a proof digest. -/
def Archive.valid (signed : Nat → Nat → Bool) (a : Archive) : Bool :=
  a.version == 1 && a.sequence != 0 && a.challenge != 0 && a.commitment != 0 && a.manifest != 0 &&
  a.provider != 0 && a.epoch != 0 && a.admission != 0 && a.issued != 0 &&
  decide (a.issued < a.deadline) && decide (a.issued ≤ a.decided) && a.challengeOk &&
  a.segments != 0 && a.leaves != 0 &&
  (match a.decision with
   | .accepted => a.proof.isSome && a.bytes != 0 && decide (a.decided ≤ a.deadline)
   | d => (!d.requires || a.proof.isSome) && (d.allows || a.proof.isNone) && a.bytes == 0 &&
     (!(d == .expired || d == .late) || decide (a.deadline < a.decided))) &&
  (match a.proof with
   | none => true
   | some (d, k, c, full) => signed d k && c == a.challenge && (a.decision != .accepted || full))

/-- `PotrReceiptV1` after its own validation. -/
structure Receipt where
  scope : Nat
  digest : Nat
  provider : Nat
  manifest : Nat
  gatewayKey : Nat
  providerKey : Nat
  requestedMs : Nat
  recordedMs : Nat
  status : Nat
  valid : Bool
  deriving DecidableEq, Repr

/-- `PreparedOutcome`. -/
structure Prepared where
  kind : Kind
  id : Nat
  digest : Nat
  provider : Nat
  manifest : Nat
  admission : Nat
  decision : Nat
  /-- First and last instant the governed policy must cover, in seconds. -/
  from_ : Nat
  until_ : Nat
  /-- Signing keys that must match the policy. -/
  pdpKey : Option Nat
  potrKeys : Option (Nat × Nat)
  hasProof : Bool
  deriving DecidableEq, Repr

structure Record where
  body : Prepared
  by_ : AccountId
  at_ : Nat
  deriving DecidableEq, Repr

structure Event where
  seq : Nat
  height : Nat
  index : Nat
  record : Record
  deriving DecidableEq, Repr

structure Head where
  seq : Nat
  height : Nat
  index : Nat
  deriving DecidableEq, Repr

structure State where
  keysOk : Policy → Bool
  digest : Policy → Nat
  /-- Provider signature over a proof digest. -/
  signed : Nat → Nat → Bool
  archiveDigest : Archive → Nat
  /-- `validate_outcome_record`: canonical re-verification of the stored material. -/
  recordOk : Record → Bool
  owners : Table Nat AccountId
  policies : Table Nat PolicyRec
  outcomes : Table (Kind × Nat) Record
  events : Table Nat Event
  head : Option Head

def manages : Perm := unit "CanManageSorafsProofOutcomePolicy"
def records (p : Nat) : Perm := ⟨"CanRecordSorafsProofOutcome", [p]⟩

/-- Genesis bootstraps without the token. -/
def may (b : Block) (z : Authz) (a : AccountId) (p : Perm) : Bool := b.height == 1 || z.holds a p

/-- `read_signer_policy`. -/
def State.policy (s : State) (pid : Nat) : Option PolicyRec := do
  let r ← s.policies.get pid
  chk (r.policy.valid s.keysOk && r.policy.provider == pid && r.digest != 0 &&
    r.digest == s.digest r.policy && r.at_ != 0)
  some r

/-! ## Signer policy -/

/-- A stored policy is either replayed exactly or extended by one revision. -/
def State.extends (s : State) (p : Policy) : Bool :=
  match s.policies.get p.provider with
  | none => p.revision == 1 && p.predecessor.isNone
  | some _ => (s.policy p.provider).any (fun c =>
      c.digest == s.digest p && c.policy == p ||
      decide (c.policy.revision + 1 ≤ u64Max) && p.revision == c.policy.revision + 1 &&
        p.predecessor == some c.digest)

def State.replays (s : State) (p : Policy) : Bool :=
  (s.policy p.provider).any (fun c => c.digest == s.digest p && c.policy == p)

def SetPolicy.after (b : Block) (a : AccountId) (p : Policy) (s : State) : State :=
  if s.replays p then s
  else { s with policies := s.policies.put p.provider ⟨p, s.digest p, a, b.nowMs⟩ }

def SetPolicy.exec (b : Block) (a : AccountId) (p : Policy) : Prog State Unit := do
  let w ← view
  require (may b w.authz a manages) .unauthorized
  require (w.ledger.account a) .notFound
  require (p.valid w.fam.keysOk) .malformed
  require (w.fam.owners.get p.provider).isSome .notFound
  require (b.nowMs != 0) .policy
  require (b.now ≤ p.stop) .policy
  require (w.fam.extends p) .policy
  if w.fam.replays p then pure ()
  else setFam { w.fam with policies := w.fam.policies.put p.provider ⟨p, w.fam.digest p, a, b.nowMs⟩ }

theorem SetPolicy.ok_iff (b a p w w') : (SetPolicy.exec b a p).run w = .ok ((), w') ↔
    may b w.authz a manages = true ∧ w.ledger.account a = true ∧ p.valid w.fam.keysOk = true ∧
    (w.fam.owners.get p.provider).isSome = true ∧ (b.nowMs != 0) = true ∧ b.now ≤ p.stop ∧
    w.fam.extends p = true ∧ w' = { w with fam := SetPolicy.after b a p w.fam } := by
  cases h : w.fam.replays p
  · isi_ok [SetPolicy.exec, SetPolicy.after, h, if_false, Bool.false_eq_true]
  · isi_ok [SetPolicy.exec, SetPolicy.after, h, if_true]

theorem SetPolicy.within (b a p) : (SetPolicy.exec b a p).Within Effects.tables := by
  unfold SetPolicy.exec; effects

theorem SetPolicy.authority {b a p w w'} (h : (SetPolicy.exec b a p).run w = .ok ((), w')) :
    b.height = 1 ∨ w.authz.holds a manages = true := by
  simpa [may] using ((SetPolicy.ok_iff ..).1 h).1

/-- A changed policy is the exact revision successor bound to the active digest. -/
theorem SetPolicy.revision {b a p w w' c} (hc : w.fam.policy p.provider = some c)
    (h : (SetPolicy.exec b a p).run w = .ok ((), w')) :
    p = c.policy ∨ (p.revision = c.policy.revision + 1 ∧ p.predecessor = some c.digest) := by
  obtain ⟨_, _, _, _, _, _, he, _⟩ := (SetPolicy.ok_iff ..).1 h
  have hg : (w.fam.policies.get p.provider).isSome = true := by
    simp only [State.policy, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨r, hr, _⟩ := hc
    rw [hr]; rfl
  unfold State.extends at he
  cases hp : w.fam.policies.get p.provider with
  | none => rw [hp] at hg; cases hg
  | some r =>
    rw [hp] at he
    simp only [hc, Option.any_some, Bool.or_eq_true, Bool.and_eq_true, beq_iff_eq] at he
    rcases he with ⟨_, e⟩ | ⟨⟨_, e1⟩, e2⟩
    · exact Or.inl e.symm
    · exact Or.inr ⟨e1, e2⟩

/-! ## Journal -/

def State.journalOk (s : State) : Bool :=
  match s.head with
  | none => s.events.isEmpty
  | some h => h.seq != 0 && h.height != 0 &&
    (s.events.get h.seq).any (fun e => e.seq == h.seq && e.height == h.height && e.index == h.index &&
      s.recordOk e.record && e.record.at_ != 0) &&
    (s.events.get 1).isSome && s.events.all (fun e => decide (1 ≤ e.1 ∧ e.1 ≤ h.seq))

def State.slot (b : Block) (s : State) : Option (Nat × Nat) :=
  match s.head with
  | none => some (1, 0)
  | some h => do
    let q ← addMax u64Max h.seq 1
    if h.height < b.height then some (q, 0)
    else if h.height == b.height then (addMax u32Max h.index 1).map (fun i => (q, i))
    else none

/-- `append_event_journal` on the state that already stores the outcome. -/
def State.append (b : Block) (s : State) (r : Record) : Option State := do
  let t ← addMax u64Max b.parents 1
  chk (t == b.height)
  chk s.journalOk
  let n ← s.slot b
  chk (s.events.get n.1).isNone
  chk (s.recordOk r && r.at_ != 0)
  chk (s.outcomes.get (r.body.kind, r.body.id) == some r)
  some { s with events := s.events.put n.1 ⟨n.1, t, n.2, r⟩, head := some ⟨n.1, t, n.2⟩ }

theorem append_spec {b s r s'} (h : State.append b s r = some s') :
    ∃ e h', s' = { s with events := s.events.put h'.seq e, head := some h' } ∧
      s.events.get h'.seq = none ∧
      (match s.head with | none => h'.seq = 1 | some x => h'.seq = x.seq + 1) := by
  simp only [State.append, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, addMax_some,
    Option.some.injEq, Option.isNone_iff_eq_none] at h
  obtain ⟨t, ⟨_, rfl⟩, _, _, _, _, n, hn, _, hfree, _, _, _, _, rfl⟩ := h
  refine ⟨_, ⟨n.1, b.parents + 1, n.2⟩, rfl, hfree, ?_⟩
  cases hh : s.head with
  | none => simp only [State.slot, hh, Option.some.injEq] at hn; rw [← hn]
  | some x =>
    simp only [State.slot, hh, Option.bind_eq_bind, Option.bind_eq_some_iff, addMax_some] at hn
    obtain ⟨q, ⟨_, rfl⟩, hn⟩ := hn
    by_cases h1 : x.height < b.height
    · rw [if_pos h1] at hn; cases hn; rfl
    · by_cases h2 : x.height = b.height
      · simp only [h2, Nat.lt_irrefl, if_false, beq_self_eq_true, if_true,
          Option.map_eq_some_iff] at hn
        obtain ⟨_, _, rfl⟩ := hn
        rfl
      · simp [h1, h2] at hn

isi "iroha.instruction.v1::sorafs::SetSorafsProofOutcomeSignerPolicy" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_proof_outcome.rs::impl Execute for SetSorafsProofOutcomeSignerPolicy",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_proof_outcome.rs::fn has_policy_permission(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_proof_outcome.rs::fn validate_signer_policy(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_proof_outcome.rs::fn read_signer_policy("]
  model := SetPolicy.exec
  characterization := [SetPolicy.ok_iff]
  effects := [SetPolicy.within]
  authority := [SetPolicy.authority]
  invariant := [SetPolicy.revision]

end Iroha.Isi.SorafsMarket.Outcome
