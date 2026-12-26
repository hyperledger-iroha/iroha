import Iroha.Isi.Runtime.ObligationTypes

/-! ProposeCurrentBindingMultisigV1: a multisig proposal whose deferred instructions follow the
bindings current at execution. Proposal identity and instruction hashing, nonce checking, signatory
roles and canonical encoding are parameters. -/

namespace Iroha.Isi.Runtime.MultisigCurrent
open Obligation (Selection Def hostProfiles)

/-- The committed specification of a multisig account. -/
structure Spec where
  members : List AccountId
  /-- Every signatory is a single-key account. -/
  single : Bool
  ttl : Nat
  home : Option Nat

structure Proposal where
  owner : AccountId
  nonce : Nat
  id : Nat
  bodyHash : Nat
  ttl : Option Nat
  proposedMs : Nat
  expiresMs : Nat
  approvals : List AccountId
  deriving DecidableEq

structure Consent where
  authority : AccountId
  executable : Nat
  currentBindings : Bool
  deriving DecidableEq

structure State where
  network : Nat
  nowMs : Nat
  canonical : Selection
  executing : Selection
  defs : Nat → Option Def
  spec : AccountId → Option Spec
  /-- Live and terminal proposals by owner and identity (`smart_contract_state` rows). -/
  live : AccountId × Nat → Option Proposal
  terminal : AccountId × Nat → Option Nat
  consents : AccountId × Nat → Option Consent
  /-- Occupied `multisig/reservation/{id}` rows of the Taira checkpoint. No instruction writes them. -/
  reserved : Nat → Bool

structure Env where
  consentService : Nat → Option Bool
  nonceOk : Nat → Bool
  derive : Nat → AccountId → Nat → Nat
  bodyHash : Nat → Nat
  role : Option Nat → AccountId → RoleId
  ironwood : Selection → Nat → Bool
  encodes : Proposal → Bool

structure Args where
  owner : AccountId
  nonce : Nat
  body : Nat
  /-- `Option<NonZeroU64>`. -/
  ttl : Option Nat

def currentExecution (s : State) : Bool :=
  s.canonical.kernel == s.executing.kernel && s.canonical.commitment == s.executing.commitment &&
    s.canonical.services == s.executing.services && s.canonical.bindings == s.executing.bindings &&
    hostProfiles s.defs s.canonical == hostProfiles s.defs s.executing

def enabled (e : Env) (s : State) : Guards :=
  [(e.consentService s.canonical.services == some true, .closed), (currentExecution s, .policy)]

/-- The multisig subject itself, a signatory, or either direction of the signatory role. -/
def qualified (e : Env) (w : World State) (a owner : AccountId) (p : Spec) : Bool :=
  a == owner || p.members.contains a || (w.authz.roles a).contains (e.role p.home owner) ||
    (w.authz.roles owner).contains (e.role p.home a)

def duration (p : Spec) (x : Args) : Nat := x.ttl.getD p.ttl

def proposal (e : Env) (a : AccountId) (x : Args) (p : Spec) (s : State) : Proposal :=
  ⟨x.owner, x.nonce, e.derive s.network x.owner x.nonce, e.bodyHash x.body, x.ttl, s.nowMs,
   s.nowMs + duration p x, [a]⟩

def key (e : Env) (x : Args) (s : State) : AccountId × Nat := (x.owner, e.derive s.network x.owner x.nonce)

def specGuards (e : Env) (a : AccountId) (x : Args) (p : Spec) (w : World State) : Guards :=
  let s := w.fam
  [(p.single, .policy), (qualified e w a x.owner p, .unauthorized),
   (x.ttl.all (fun t => decide (t ≤ p.ttl)), .policy),
   (!s.reserved (key e x s).2 && (s.live (key e x s)).isNone && (s.terminal (key e x s)).isNone, .alreadyExists),
   (decide (s.nowMs + duration p x ≤ u64Max), .arithmetic),
   (e.consentService s.canonical.services == some true && currentExecution s, .policy),
   (e.encodes (proposal e a x p s), .malformed)]

def guards (e : Env) (a : AccountId) (x : Args) (w : World State) : Guards :=
  let s := w.fam
  enabled e s ++ [(e.nonceOk x.nonce, .malformed)] ++ enabled e s ++
  [(e.ironwood s.executing x.body, .policy), (w.ledger.account x.owner, .notFound), ((s.spec x.owner).isSome, .notFound)] ++
  match s.spec x.owner with
  | some p => specGuards e a x p w
  | none => []

def after (e : Env) (a : AccountId) (x : Args) (p : Spec) (s : State) : State :=
  { s with live := put s.live (key e x s) (some (proposal e a x p s))
           consents := put s.consents (key e x s) (some ⟨x.owner, e.bodyHash x.body, true⟩) }

def propose (e : Env) (a : AccountId) (x : Args) : Prog State Unit :=
  update (guards e a x) fun w => match w.fam.spec x.owner with
    | some p => after e a x p w.fam
    | none => w.fam

structure ProposeOk (e : Env) (a : AccountId) (x : Args) (p : Spec) (w : World State) : Prop where
  service : e.consentService w.fam.canonical.services = some true
  context : currentExecution w.fam = true
  nonce : e.nonceOk x.nonce = true
  ironwood : e.ironwood w.fam.executing x.body = true
  account : w.ledger.account x.owner = true
  spec : w.fam.spec x.owner = some p
  single : p.single = true
  qualified : qualified e w a x.owner p = true
  ttl : ∀ t, x.ttl = some t → t ≤ p.ttl
  unreserved : w.fam.reserved (key e x w.fam).2 = false
  unused : w.fam.live (key e x w.fam) = none ∧ w.fam.terminal (key e x w.fam) = none
  deadline : w.fam.nowMs + duration p x ≤ u64Max
  encodes : e.encodes (proposal e a x p w.fam) = true

theorem propose_ok (e a x) (w w' : World State) :
    (propose e a x).run w = .ok ((), w') ↔
      ∃ p, ProposeOk e a x p w ∧ w' = { w with fam := after e a x p w.fam } := by
  rw [propose, update_ok]
  simp only [guards, enabled, List.forall_mem_append, List.forall_mem_cons, List.not_mem_nil,
    false_implies, implies_true, and_true, beq_iff_eq, and_assoc]
  cases hs : w.fam.spec x.owner with
  | none =>
    simp only [Option.isSome_none, Bool.false_eq_true, false_and, and_false, false_iff, not_exists]
    rintro p ⟨ok, _⟩; have := ok.spec; rw [hs] at this; cases this
  | some p =>
    simp only [specGuards, List.forall_mem_cons, List.not_mem_nil, false_implies, implies_true,
      and_true, Option.all_eq_true, decide_eq_true_eq, Bool.and_eq_true, beq_iff_eq,
      Bool.not_eq_true', Option.isNone_iff_eq_none, Option.isSome_some, true_and]
    constructor
    · rintro ⟨h1, h2, h3, _, _, h4, h5, ⟨h6, h7, h8, ⟨⟨h9, h10⟩, h11⟩, h12, _, h13⟩, rfl⟩
      exact ⟨p, ⟨h1, h2, h3, h4, h5, hs, h6, h7, h8, h9, ⟨h10, h11⟩, h12, h13⟩, rfl⟩
    · rintro ⟨p', ok, rfl⟩
      have q : p' = p := by have := ok.spec; rw [hs] at this; cases this; rfl
      subst q
      exact ⟨ok.service, ok.context, ok.nonce, ok.service, ok.context, ok.ironwood, ok.account,
        ⟨ok.single, ok.qualified, ok.ttl, ⟨⟨ok.unreserved, ok.unused.1⟩, ok.unused.2⟩, ok.deadline, ⟨ok.service, ok.context⟩, ok.encodes⟩, rfl⟩

theorem propose_within (e a x) : (propose e a x).Within Effects.tables := update_within _ _

theorem propose_authority {e a x} {w w' : World State} (h : (propose e a x).run w = .ok ((), w')) :
    ∃ p, w.fam.spec x.owner = some p ∧ (a = x.owner ∨ a ∈ p.members ∨
      e.role p.home x.owner ∈ w.authz.roles a ∨ e.role p.home a ∈ w.authz.roles x.owner) := by
  obtain ⟨p, ok, _⟩ := (propose_ok ..).1 h
  refine ⟨p, ok.spec, ?_⟩
  have q := ok.qualified
  simp only [qualified, Bool.or_eq_true, beq_iff_eq, List.contains_iff_mem, or_assoc] at q
  exact q

/-- The proposer is the only approval; the deadline respects the account's limit; the stored consent
belongs to the multisig account and follows current bindings. -/
theorem propose_record {e a x} {w w' : World State} (h : (propose e a x).run w = .ok ((), w')) :
    ∃ p q, w.fam.spec x.owner = some p ∧ w'.fam.live (key e x w.fam) = some q ∧ q.approvals = [a] ∧
      q.expiresMs ≤ w.fam.nowMs + p.ttl ∧
      w'.fam.consents (key e x w.fam) = some ⟨x.owner, e.bodyHash x.body, true⟩ := by
  obtain ⟨p, ok, rfl⟩ := (propose_ok ..).1 h
  refine ⟨p, proposal e a x p w.fam, ok.spec, put_self _ _ _, rfl, ?_, put_self _ _ _⟩
  simp only [proposal, duration]
  cases ht : x.ttl with
  | none => simp
  | some t => have := ok.ttl t ht; simp only [Option.getD_some]; omega

/-- A nonce whose occurrence the Taira checkpoint reserved cannot be proposed again. -/
theorem propose_unreserved {e a x} {w w' : World State} (h : (propose e a x).run w = .ok ((), w')) :
    w.fam.reserved (e.derive w.fam.network x.owner x.nonce) = false := by
  obtain ⟨_, ok, _⟩ := (propose_ok ..).1 h
  exact ok.unreserved

/-- An occurrence key is used at most once while its live or terminal record is kept. -/
theorem propose_once {e a x} {w w' : World State} (h : (propose e a x).run w = .ok ((), w'))
    (b : AccountId) (y : Args) (owner : y.owner = x.owner) (nonce : y.nonce = x.nonce) (w2 : World State) :
    (propose e b y).run w' ≠ .ok ((), w2) := by
  obtain ⟨p, ok, rfl⟩ := (propose_ok ..).1 h
  intro h2
  obtain ⟨p2, ok2, _⟩ := (propose_ok ..).1 h2
  have u := ok2.unused.1
  have k : key e y (after e a x p w.fam) = key e x w.fam := by simp [key, after, owner, nonce]
  rw [k] at u
  have v : (after e a x p w.fam).live (key e x w.fam) = some (proposal e a x p w.fam) := put_self _ _ _
  rw [v] at u; cases u

inductive Step (e : Env) : World State → World State → Prop
  | propose {w w' a x} : (propose e a x).run w = .ok ((), w') → Step e w w'
  /-- Later blocks, and terminal transitions: a live key may leave only into the terminal table. -/
  | other {w : World State} {t} : (∀ k, (w.fam.live k).isSome = true ∨ (w.fam.terminal k).isSome = true →
        (t.live k).isSome = true ∨ (t.terminal k).isSome = true) → Step e w { w with fam := t }

def Used (k : AccountId × Nat) (w : World State) : Prop :=
  (w.fam.live k).isSome = true ∨ (w.fam.terminal k).isSome = true

theorem step_used {e : Env} {k} {w w' : World State} (u : Used k w) (st : Step e w w') : Used k w' := by
  cases st with
  | @propose w' a x h =>
    obtain ⟨p, _, rfl⟩ := (propose_ok ..).1 h
    rcases u with u | u
    · left
      show (put w.fam.live (key e x w.fam) _ k).isSome = true
      by_cases q : k = key e x w.fam
      · rw [q, put_self]; rfl
      · rw [put_ne q]; exact u
    · exact Or.inr u
  | other h => exact h k u

theorem reach_used {e : Env} {k} {w w' : World State} (h : Reach (Step e) w w') (u : Used k w) : Used k w' :=
  h.invariant (P := Used k) step_used u

theorem propose_used {e a x} {w w' : World State} (h : (propose e a x).run w = .ok ((), w')) :
    Used (key e x w.fam) w' := by
  obtain ⟨p, _, rfl⟩ := (propose_ok ..).1 h
  exact Or.inl (by simp [after])

isi "iroha.runtime.consent.multisig.current.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/runtime_deferred.rs::impl Execute for ProposeCurrentBindingMultisigV1 {",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::pub(crate) fn execute_propose_current(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn execute_propose_with_consent(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn store_multisig_proposal_state(",
    "crates/iroha_core/src/smartcontracts/isi/multisig_fee_proposal.rs::pub fn fee_proposal_key_is_unused",
    "crates/iroha_core/src/smartcontracts/isi/multisig/reservations.rs::pub(super) fn ensure_unused(",
    "crates/iroha_core/src/runtime/deferred_consent.rs::pub(crate) fn prepare_multisig("]
  model := propose
  characterization := [propose_ok]
  effects := [propose_within]
  authority := [propose_authority]
  invariant := [propose_once, propose_used, propose_unreserved]
  property := [propose_record]

end Iroha.Isi.Runtime.MultisigCurrent
