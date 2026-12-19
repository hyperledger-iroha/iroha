import Iroha.Isi.Governance.AnonExec

/-! The signed runtime-upgrade creator and the credential registration. -/

namespace Iroha.Isi.Governance.Anonymous
open Parliament (Body Status Seat)

namespace CreateRuntimeUpgradeAttempt

/-- `AnonymousRuntimeUpgradeRequestV1`; `universal` is false only for a schedule of another root. -/
inductive Input where
  | initial (action : Nat) (universal : Bool) (request : Request)
  | retry (predecessor : Nat) (request : Request)

def canPropose : Perm := ⟨"CanProposeRuntimeChangeSet", []⟩

/-- The creation request a retry rebuilds from its predecessor must carry the stored proposal. -/
def target (s : State) : Input → Request × Nat
  | .initial _ _ r => (r, 0)
  | .retry p r => (r, ((s.attempts p).map (·.sequence + 1)).getD 0)

def inputChecks (a : AccountId) (s : State) : Input → List (Bool × Err)
  | .initial action universal r => [(universal, .policy), (s.admits action, .policy),
      (r.isRuntime && r.operator == some a, .malformed)]
  | .retry p r =>
    let x := s.attempts p
    [(x.isSome, .notFound), (x.all (fun x => retryable x.status), .policy), (x.all (·.isRuntime), .policy),
     (x.all (fun x => x.operator == some a), .unauthorized),
     (x.all (fun x => decide (x.sequence + 1 ≤ u32Max)), .arithmetic),
     (x.all (fun x => r.content == x.content && r.operator == x.operator && r.isRuntime), .malformed)]

def checks (env : Env) (a : AccountId) (tag : Nat) (small : Bool) (i : Input) (w : World State) :
    List (Bool × Err) :=
  [(w.fam.runtimeOriginal == some tag, .unauthorized), (w.fam.globalRoot, .policy),
   (w.authz.holds a canPropose || w.fam.bootstrapProposer == some a, .unauthorized), (small, .malformed)] ++ inputChecks a w.fam i ++
  createChecks env (target w.fam i).1 (target w.fam i).2 w.fam

/-- The one-use original is gone and the attempt is stored. -/
def after (env : Env) (i : Input) (s : State) : State :=
  { created env (target s i).1 (target s i).2 s with runtimeOriginal := none }

def exec (env : Env) (a : AccountId) (tag : Nat) (small : Bool) (i : Input) : Prog State Unit :=
  writes (checks env a tag small i) (fun w => after env i w.fam)

theorem ok_iff (env : Env) (a : AccountId) (tag : Nat) (small : Bool) (i : Input) (w w' : World State) :
    (exec env a tag small i).run w = .ok ((), w') ↔
      (∀ g ∈ checks env a tag small i w, g.1 = true) ∧ w' = { w with fam := after env i w.fam } :=
  writes_ok ..

theorem within (env : Env) (a : AccountId) (tag : Nat) (small : Bool) (i : Input) :
    (exec env a tag small i).Within Effects.tables := writes_within _ _

/-- The recorded operator holds the runtime permission or is the activated bootstrap plan’s proposer. -/
theorem authority {env a tag small i w w'} (h : (exec env a tag small i).run w = .ok ((), w')) :
    (w.authz.holds a canPropose = true ∨ w.fam.bootstrapProposer = some a) ∧ (target w.fam i).1.operator = some a := by
  have hc := ((ok_iff ..).1 h).1
  have permitted := hc (w.authz.holds a canPropose || w.fam.bootstrapProposer == some a, .unauthorized)
    (by simp [checks])
  refine ⟨by simpa using permitted, ?_⟩
  cases i with
  | initial action u r =>
    have := hc (r.isRuntime && r.operator == some a, .malformed) (by simp [checks, inputChecks])
    simp only [Bool.and_eq_true, beq_iff_eq] at this
    exact this.2
  | retry p r =>
    have h₁ := hc ((w.fam.attempts p).isSome, .notFound) (by simp [checks, inputChecks])
    have h₂ := hc ((w.fam.attempts p).all (fun x => x.operator == some a), .unauthorized)
      (by simp [checks, inputChecks])
    have h₃ := hc ((w.fam.attempts p).all (fun x => r.content == x.content && r.operator == x.operator &&
      r.isRuntime), .malformed) (by simp [checks, inputChecks])
    obtain ⟨x, hx⟩ := Option.isSome_iff_exists.1 h₁
    simp only [hx, Option.all_some, Bool.and_eq_true, beq_iff_eq] at h₂ h₃
    exact h₃.1.2.trans h₂

/-- One original signed input creates at most one attempt, and never over an existing one. -/
theorem one_shot {env a tag small i w w'} (h : (exec env a tag small i).run w = .ok ((), w')) :
    w.fam.runtimeOriginal = some tag ∧ w'.fam.runtimeOriginal = none ∧
      w.fam.attempts (env.attemptId (target w.fam i).1.content (target w.fam i).2) = none := by
  obtain ⟨hc, rfl⟩ := (ok_iff ..).1 h
  have h₁ := hc (w.fam.runtimeOriginal == some tag, .unauthorized) (by simp [checks])
  have h₂ := hc ((w.fam.attempts (env.attemptId (target w.fam i).1.content (target w.fam i).2)).isNone,
    .alreadyExists) (by simp [checks, createChecks])
  exact ⟨by simpa using h₁, rfl, by simpa using h₂⟩

theorem initial_capacity {env who tag small i w w'}
    (h : (exec env who tag small i).run w = .ok ((), w')) :
    let a := newAttempt env (target w.fam i).1 (target w.fam i).2 w.fam
    env.initialFrameBytes a ≤ Capacity.maxBytes ∧ ∃ b, a.reservation = some b ∧ b.room = true :=
  CreateAttempt.reserved_creation fun g hg => ((ok_iff ..).1 h).1 g (List.mem_append_right _ hg)

theorem retry_inherits {env who tag small predecessor r w w'}
    (h : (exec env who tag small (.retry predecessor r)).run w = .ok ((), w')) :
    RetryBudget env r (target w.fam (.retry predecessor r)).2 w.fam w'.fam := by
  obtain ⟨hc, rfl⟩ := (ok_iff ..).1 h
  have prior := hc ((w.fam.attempts predecessor).isSome, .notFound)
    (by simp [checks, inputChecks])
  obtain ⟨old, found⟩ := Option.isSome_iff_exists.mp prior
  have retry : (target w.fam (.retry predecessor r)).2 ≠ 0 := by simp [target, found]
  exact retry_budget retry (fun g hg => hc g (List.mem_append_right _ hg))
    (by simp [after, created, store, target])

isi "iroha.governance.parliament.anonymous.runtime_upgrade.create.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/parliament_anonymous/runtime_upgrade.rs::impl Execute for CreateAnonymousRuntimeUpgradeAttemptV1", "crates/iroha_core/src/smartcontracts/isi/parliament_anonymous.rs::fn create_attempt(", "crates/iroha_core/src/state/parliament_runtime.rs::pub(crate) fn consume_direct_parliament_runtime(", "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::pub(crate) fn certified_runtime_proposer(", "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn activated(",
    "crates/iroha_core/src/governance/parliament_anonymous.rs::pub fn try_new(",
    "crates/iroha_core/src/governance/parliament_anonymous.rs::fn validate_bindings(",
    "crates/iroha_core/src/governance/parliament_anonymous/restore.rs::pub(crate) fn validate_restored_retry_v1<",
    "crates/iroha_core/src/governance/parliament_anonymous/capacity.rs::pub(super) fn validate_attempt_capacity(",
    "crates/iroha_core/src/governance/parliament_anonymous/capacity.rs::pub(super) fn generation_room("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [one_shot, initial_capacity, retry_inherits]

end CreateRuntimeUpgradeAttempt

namespace RegisterCredential

/-- The binding body whose active election is named. -/
def bodyOf (a : Attempt) (e : Nat) : Option Body :=
  a.policy.required.find? fun b => (a.active b).any (·.2.id == e)

/-- The credentials World keeps of the election's accepted seats, rebuilt as its ledger. -/
def ledgerOk (s : State) (accepted : List Nat) : Bool :=
  accepted.all (fun i => (s.registrations i).isSome) &&
  decide ((accepted.map (fun i => (s.registrations i).map Credential.commitment)).Nodup)

def checks (env : Env) (who : AccountId) (id e commitment : Nat) (w : World State) (a : Attempt) (b : Body) :
    List (Bool × Err) :=
  let s := w.fam
  let v := invitation a id e b who s.now
  let acc := ((a.active b).map (·.2.accepted)).getD []
  [(s.registration.isSome, .unauthorized), (s.candidatePolicy, .policy), (a.isActive id, .policy),
   (binding b, .policy)] ++ v.1 ++
  [(s.registration.all (fun r => r.height != 0), .malformed), (ledgerOk s acc, .policy),
   (!acc.contains v.2, .alreadyExists),
   (acc.all (fun i => (s.registrations i).all (fun r => r.commitment != commitment)), .alreadyExists),
   (env.verifies e v.2 commitment, .verification)]

/-- The seat is accepted, its credential stored, and the one-use original consumed. -/
def after (who : AccountId) (id e commitment : Nat) (a : Attempt) (b : Body) (s : State) : State :=
  let i := (invitation a id e b who s.now).2
  let c : Option Credential := s.registration.map (⟨commitment, ·⟩)
  { store s id (answered a b i true) with
    registrations := put s.registrations i c
    registration := none }

def exec (env : Env) (who : AccountId) (id e commitment : Nat) : Prog State Unit := do
  let w ← view
  let a ← expect (w.fam.attempts id) .notFound
  let b ← expect (bodyOf a e) .notFound
  checkAll (checks env who id e commitment w a b)
  setFam (after who id e commitment a b w.fam)

theorem ok_iff (env : Env) (who : AccountId) (id e commitment : Nat) (w w' : World State) :
    (exec env who id e commitment).run w = .ok ((), w') ↔
      ∃ a b, w.fam.attempts id = some a ∧ bodyOf a e = some b ∧
        (∀ g ∈ checks env who id e commitment w a b, g.1 = true) ∧
        w' = { w with fam := after who id e commitment a b w.fam } := by
  unfold exec
  simp only [bind_ok_iff, view_ok_iff, expect_ok_iff, checkAll_ok, setFam_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, a, _, ⟨ha, rfl⟩, b, _, ⟨hb, rfl⟩, _, _, ⟨hc, rfl⟩, rfl⟩
    exact ⟨a, b, ha, hb, hc, rfl⟩
  · rintro ⟨a, b, ha, hb, hc, rfl⟩
    exact ⟨_, _, ⟨rfl, rfl⟩, a, _, ⟨ha, rfl⟩, b, _, ⟨hb, rfl⟩, (), _, ⟨hc, rfl⟩, rfl⟩

theorem within (env : Env) (who : AccountId) (id e commitment : Nat) :
    (exec env who id e commitment).Within Effects.tables := by
  unfold exec; effects [checkAll_within]

/-- The signer registers its own drawn seat of a binding jury, under its direct signed original. -/
theorem authority {env who id e commitment w w'} (h : (exec env who id e commitment).run w = .ok ((), w')) :
    ∃ a b, w.fam.attempts id = some a ∧ bodyOf a e = some b ∧ binding b = true ∧
      ((a.active b).bind fun x => (x.2.primaries ++ x.2.alternates).find? (·.member == who)).isSome = true ∧
      w.fam.registration.isSome = true ∧ w'.fam.registration = none := by
  obtain ⟨a, b, ha, hb, hc, rfl⟩ := (ok_iff ..).1 h
  have h₁ := hc (binding b, .policy) (by simp [checks])
  have h₂ := hc (((a.active b).bind fun x => (x.2.primaries ++ x.2.alternates).find?
    (·.member == who)).isSome, .unauthorized) (by simp [checks, invitation])
  have h₃ := hc (w.fam.registration.isSome, .unauthorized) (by simp [checks])
  exact ⟨a, b, ha, hb, h₁, h₂, h₃, rfl⟩

/-- A seat and a commitment register once per election: neither was registered before. -/
theorem once {env who id e commitment w w'} (h : (exec env who id e commitment).run w = .ok ((), w')) :
    ∃ a b, w.fam.attempts id = some a ∧ bodyOf a e = some b ∧
      let acc := ((a.active b).map (·.2.accepted)).getD []
      acc.contains (invitation a id e b who w.fam.now).2 = false ∧
      ∀ i ∈ acc, ∀ r, w.fam.registrations i = some r → r.commitment ≠ commitment := by
  obtain ⟨a, b, ha, hb, hc, rfl⟩ := (ok_iff ..).1 h
  have h₁ := hc (!(((a.active b).map (·.2.accepted)).getD []).contains
    (invitation a id e b who w.fam.now).2, .alreadyExists) (by simp [checks])
  have h₂ := hc ((((a.active b).map (·.2.accepted)).getD []).all (fun i => (w.fam.registrations i).all
    (fun r => r.commitment != commitment)), .alreadyExists) (by simp [checks])
  refine ⟨a, b, ha, hb, by simpa using h₁, fun i hi r hr => ?_⟩
  have := (List.all_eq_true.1 h₂) i hi
  simpa [hr] using this

isi "iroha.governance.parliament.credential.register.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/parliament_anonymous.rs::impl Execute for RegisterParliamentCredentialV1", "crates/iroha_core/src/governance/parliament_anonymous/credentials.rs::pub fn register_credential(", "crates/iroha_core/src/governance/parliament_anonymous/credentials.rs::fn election_ledger(", "crates/iroha_core/src/state/parliament_registration.rs::pub(crate) fn consume_direct_parliament_registration(", "crates/iroha_core/src/governance/parliament_anonymous/election.rs::pub fn invitation("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [once]

end RegisterCredential
end Iroha.Isi.Governance.Anonymous
