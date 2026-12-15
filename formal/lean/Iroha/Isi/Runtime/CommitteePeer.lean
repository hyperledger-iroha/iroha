import Iroha.Isi.Runtime.ConsensusKeyHandlers

/-! RegisterCommitteePeerWithPop: the non-voting participant-lane peer and its committee key.
The Initial executor admits it in the initial genesis context or with CanManagePeers. -/

namespace Iroha.Isi.Runtime.ConsensusKeys

def managePeers : Perm := ⟨"CanManagePeers", []⟩

/-- `is_initial_genesis_context`. -/
def initialGenesis (s : State) : Bool := s.height == 1 && s.noHistory

structure Registration where
  peer : Nat
  pop : Pop
  activation : Option Nat

def expectedActivation (s : State) : Nat := if s.height = 1 then s.height else satAdd s.height s.lead

/-- The exact record prepared for the peer. -/
def committeeKey (c : Crypto) (s : State) (r : Registration) : Key :=
  scheduled s ⟨c.committeeId r.peer, r.peer, some r.pop, r.activation.getD (expectedActivation s),
    none, none, .active⟩

def exactDuplicate (s : State) (k : Key) : Bool :=
  (s.keys k.id).any fun old =>
    old.pub == k.pub && old.pop == k.pop && old.activation == k.activation &&
    old.expiry == k.expiry && old.status == k.status

def admission (a : AccountId) (w : World State) : Guards :=
  if initialGenesis w.fam then [] else
    [(w.ledger.account a, .notFound), (w.authz.holds a managePeers, .unauthorized)]

def batchOk (c : Crypto) (peer cap : Nat) : Bool :=
  c.algorithm peer != some .blsNormal || decide (0 < cap)

def validatorSuite (c : Crypto) (peer : Nat) : Bool :=
  c.algorithm peer == some .blsNormal || c.algorithm peer == some .mlDsa

def prepared (c : Crypto) (r : Registration) (s : State) : Guards :=
  let k := committeeKey c s r
  [(batchOk c r.peer s.batchCap, .policy), (validatorSuite c r.peer, .policy),
   (c.popConsensus r.peer r.pop, .verification), (decide (s.height ≤ k.activation), .policy),
   (k.activation == expectedActivation s || (s.height == 1 && k.activation == s.height), .policy)] ++
  (if r.peer ∈ s.peers then [(s.height == 1, .alreadyExists), (exactDuplicate s k, .policy)]
   else [((ids s r.peer).all (· == k.id), .policy), ((s.keys k.id).all (·.pub == r.peer), .policy)] ++
     validity c s k none (s.height == 1))

def committeeAfter (c : Crypto) (r : Registration) (s : State) : State :=
  if r.peer ∈ s.peers then s
  else { upsert s (committeeKey c s r) with peers := s.peers ++ [r.peer] }

def registerCommittee (c : Crypto) (a : AccountId) (r : Registration) : Prog State Unit :=
  update (fun w => admission a w ++ prepared c r w.fam) (fun w => committeeAfter c r w.fam)

structure CommitteeOk (c : Crypto) (a : AccountId) (r : Registration) (w : World State) : Prop where
  admitted : initialGenesis w.fam = true ∨
    (w.ledger.account a = true ∧ w.authz.holds a managePeers = true)
  cap : batchOk c r.peer w.fam.batchCap = true
  algorithm : validatorSuite c r.peer = true
  proved : c.popConsensus r.peer r.pop = true
  future : w.fam.height ≤ (committeeKey c w.fam r).activation
  exact : (committeeKey c w.fam r).activation = expectedActivation w.fam ∨
    (w.fam.height = 1 ∧ (committeeKey c w.fam r).activation = w.fam.height)
  duplicate : r.peer ∈ w.fam.peers →
    w.fam.height = 1 ∧ exactDuplicate w.fam (committeeKey c w.fam r) = true
  fresh : r.peer ∉ w.fam.peers →
    (∀ i ∈ ids w.fam r.peer, i = c.committeeId r.peer) ∧
    (∀ k, w.fam.keys (c.committeeId r.peer) = some k → k.pub = r.peer) ∧
    ∀ g ∈ validity c w.fam (committeeKey c w.fam r) none (w.fam.height == 1), g.1 = true

theorem admission_ok {a : AccountId} {w : World State} :
    (∀ g ∈ admission a w, g.1 = true) ↔ (initialGenesis w.fam = true ∨
      (w.ledger.account a = true ∧ w.authz.holds a managePeers = true)) := by
  unfold admission
  cases h : initialGenesis w.fam <;> simp

theorem registerCommittee_ok (c a r) (w w' : World State) :
    (registerCommittee c a r).run w = .ok ((), w') ↔
      CommitteeOk c a r w ∧ w' = { w with fam := committeeAfter c r w.fam } := by
  rw [registerCommittee, update_ok]
  simp only [List.forall_mem_append, admission_ok, prepared, List.forall_mem_cons, List.not_mem_nil,
    false_implies, implies_true, and_true, decide_eq_true_eq, beq_iff_eq, Bool.or_eq_true,
    Bool.and_eq_true]
  have hid : (committeeKey c w.fam r).id = c.committeeId r.peer := rfl
  constructor
  · rintro ⟨⟨h1, ⟨h2, h3, h4, h5, h6⟩, h7⟩, rfl⟩
    refine ⟨⟨h1, h2, h3, h4, h5, h6, ?_, ?_⟩, rfl⟩
    · intro hp; simpa [hp] using h7
    · intro hp
      simp only [if_neg hp, List.forall_mem_append, List.forall_mem_cons, List.not_mem_nil,
        false_implies, implies_true, and_true, List.all_eq_true, beq_iff_eq, hid,
        Option.all_eq_true] at h7
      exact ⟨h7.1.1, h7.1.2, h7.2⟩
  · rintro ⟨ok, rfl⟩
    refine ⟨⟨ok.admitted, ⟨ok.cap, ok.algorithm, ok.proved, ok.future, ok.exact⟩, ?_⟩, rfl⟩
    by_cases hp : r.peer ∈ w.fam.peers
    · simpa [hp] using ok.duplicate hp
    · simp only [if_neg hp, List.forall_mem_append, List.forall_mem_cons, List.not_mem_nil,
        false_implies, implies_true, and_true, List.all_eq_true, beq_iff_eq, hid, Option.all_eq_true]
      exact ⟨⟨(ok.fresh hp).1, (ok.fresh hp).2.1⟩, (ok.fresh hp).2.2⟩

theorem registerCommittee_within (c a r) : (registerCommittee c a r).Within Effects.tables :=
  update_within _ _

theorem registerCommittee_authority {c a r} {w w' : World State}
    (h : (registerCommittee c a r).run w = .ok ((), w')) : initialGenesis w.fam = true ∨
      (w.ledger.account a = true ∧ w.authz.holds a managePeers = true) :=
  ((registerCommittee_ok ..).1 h).1.admitted

/-- A successful registration proved possession of exactly the stored key, outside genesis its
activation is exactly the lead after the executing height, and the peer is in the peer list. -/
theorem registerCommittee_proved {c a r} {w w' : World State}
    (h : (registerCommittee c a r).run w = .ok ((), w')) :
    c.popConsensus r.peer r.pop = true ∧ r.peer ∈ w'.fam.peers ∧
      (w.fam.height ≠ 1 → (committeeKey c w.fam r).activation = satAdd w.fam.height w.fam.lead) := by
  obtain ⟨ok, rfl⟩ := (registerCommittee_ok ..).1 h
  refine ⟨ok.proved, ?_, ?_⟩
  · simp only [committeeAfter]; split <;> simp_all
  · intro hg
    rcases ok.exact with e | ⟨e, _⟩
    · simpa [expectedActivation, hg] using e
    · exact absurd e hg

/-- `Unregister<Peer>` on the key tables (registered by another family): the peer leaves the list
and every indexed row is disabled in place. The index always contains a registered peer here. -/
def evict (s : State) (p : Nat) : State :=
  { s with
    peers := s.peers.erase p
    keys := fun i => if i ∈ ids s p then (s.keys i).map
      (fun k => if k.status = .disabled then k else disabledRow s k) else s.keys i }

end Iroha.Isi.Runtime.ConsensusKeys
