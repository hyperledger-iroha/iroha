import Iroha.Isi.SorafsMarket.Common

/-!
# Provider admission: signed-genesis initialization

`InitializeSorafsProviderAdmissionV1` installs the council policy and the admitted providers from the
exact direct signed genesis instruction, establishes their owners and grants each owner the repair
permission of its provider. Canonical material, its projection and the council binding are opaque.
-/

namespace Iroha.Isi.SorafsMarket.Admission

def maxProviders : Nat := 4096
def maxRevisions : Nat := 1024

/-- One provider of the genesis instruction with its decoded projection. -/
structure Entry where
  provider : Nat
  owner : AccountId
  issued : Nat
  retention : Nat
  /-- The material decodes and projects onto this network and council policy. -/
  projects : Bool
  material : Nat
  deriving DecidableEq, Repr

/-- `AdmissionHistoryRecordV1`. -/
structure Head where
  revision : Nat
  height : Nat
  at_ : Nat
  owner : Option AccountId
  revoked : Bool
  material : Nat
  genesis : Bool
  deriving DecidableEq, Repr

structure Council where
  /-- `bind` onto this network succeeds and the bound policy validates at revision one without a
  predecessor. -/
  binds : Bool
  material : Nat
  deriving DecidableEq, Repr

structure Init where
  council : Council
  entries : List Entry
  bytes : Nat

structure State where
  /-- Any path below the provider-admission prefix exists outside these tables. -/
  foreign : Bool
  council : Option Head
  heads : Table Nat Head
  records : Table (Option Nat × Nat) Head
  count : Nat
  historyBytes : Nat
  historyMax : Nat
  /-- Encoded length of one retained record. -/
  frameLen : Head → Nat
  owners : Table Nat AccountId
  /-- Musubi location projections, and their refresh for one provider. -/
  musubi : Nat
  refresh : Nat → Table Nat AccountId → Nat → Option Nat

/-- Initial genesis block context of one direct instruction. -/
structure Ctx extends Block where
  /-- `current_direct_sorafs_admission_initialization`. -/
  direct : Bool
  /-- `is_initial_genesis_context`. -/
  genesis : Bool
  /-- The direct entrypoint index is available. -/
  indexed : Bool
  /-- `PROVIDER_ADMISSION_GENESIS_MAX_PROVIDERS_V1` and the byte bound. -/
  maxEntries : Nat
  maxBytes : Nat

def State.vacant (s : State) : Bool :=
  !s.foreign && s.council.isNone && s.heads.isEmpty && s.records.isEmpty && s.count == 0 &&
  s.historyBytes == 0

/-- Sorted unique providers, currently valid, with registered and unconflicted owners. -/
def entriesOk (l : Ledger) (s : State) (now : Nat) : Option Nat → List Entry → Bool
  | _, [] => true
  | prev, e :: t => e.projects && prev.all (fun p => decide (p < e.provider)) &&
    decide (e.issued ≤ now) && decide (now < e.retention) && l.account e.owner &&
    (s.owners.get e.provider).all (· == e.owner) && entriesOk l s now (some e.provider) t

def repairPerm (p : Nat) : Perm := ⟨"CanOperateSorafsRepair", [p]⟩

/-- `grant_repair_worker_permission`. -/
def grant (z : Authz) (a : AccountId) (p : Perm) : Authz :=
  { z with direct := fun x => if x = a then (if (z.direct x).contains p then z.direct x
      else p :: z.direct x) else z.direct x }

/-- Retained history bytes after one record. -/
def State.charge (s : State) (h : Head) : Option Nat := do
  let n ← addMax u64Max s.historyBytes (2 * s.frameLen h + 64)
  chk (n ≤ s.historyMax)
  some n

/-- `apply_inner` on the genesis council. -/
def State.installCouncil (x : Ctx) (s : State) (c : Council) : Option State := do
  let h : Head := ⟨1, x.height, x.nowMs, none, false, c.material, true⟩
  chk c.binds
  chk (s.council.isNone && (s.records.get (none, 1)).isNone)
  let n ← s.charge h
  some { s with council := some h, records := s.records.put (none, 1) h, historyBytes := n }

/-- `apply_governed_provider_owner_action(Establish)`, when the provider has no owner yet. -/
def State.establish (l : Ledger) (s : State) (z : Authz) (e : Entry) : Option (State × Authz) :=
  match s.owners.get e.provider with
  | some _ => some (s, z)
  | none => do
    chk (e.provider != 0 && l.account e.owner)
    let m ← s.refresh s.musubi (s.owners.put e.provider e.owner) e.provider
    some ({ s with owners := s.owners.put e.provider e.owner, musubi := m },
      grant z e.owner (repairPerm e.provider))

/-- `apply_inner(Admit)` with the genesis origin. -/
def State.admit (x : Ctx) (s : State) (e : Entry) : Option State := do
  let o ← s.owners.get e.provider
  chk (s.council.isSome && (s.heads.get e.provider).isNone)
  chk ((s.records.get (some e.provider, 1)).isNone)
  let c ← addMax maxProviders s.count 1
  let h : Head := ⟨1, x.height, x.nowMs, some o, false, e.material, true⟩
  let n ← s.charge h
  some { s with
    heads := s.heads.put e.provider h
    records := s.records.put (some e.provider, 1) h
    count := c
    historyBytes := n }

def State.admitAll (x : Ctx) (l : Ledger) : State → Authz → List Entry → Option (State × Authz)
  | s, z, [] => some (s, z)
  | s, z, e :: t => do
    let r ← s.establish l z e
    let s' ← State.admit x r.1 e
    State.admitAll x l s' r.2 t

def Init.run (i : Init) (x : Ctx) (l : Ledger) (s : State) (z : Authz) : Option (State × Authz) := do
  let s1 ← s.installCouncil x i.council
  State.admitAll x l s1 z i.entries

def Initialize.exec (x : Ctx) (_a : AccountId) (i : Init) : Prog State Unit := do
  require (x.direct && x.genesis) .unauthorized
  let w ← view
  require (w.fam.vacant && decide (i.entries.length ≤ x.maxEntries) && decide (i.bytes ≤ x.maxBytes))
    .alreadyExists
  require i.council.binds .malformed
  require (x.nowMs != 0 && x.nowMs != u64Max && x.indexed) .policy
  require (entriesOk w.ledger w.fam x.now none i.entries) .policy
  let r ← expect (i.run x w.ledger w.fam w.authz) .policy
  setAuthz r.2
  setFam r.1

theorem Initialize.ok_iff (x a i w w') : (Initialize.exec x a i).run w = .ok ((), w') ↔
    x.direct = true ∧ x.genesis = true ∧ w.fam.vacant = true ∧ i.entries.length ≤ x.maxEntries ∧
    i.bytes ≤ x.maxBytes ∧ i.council.binds = true ∧ (x.nowMs != 0) = true ∧
    (x.nowMs != u64Max) = true ∧ x.indexed = true ∧
    entriesOk w.ledger w.fam x.now none i.entries = true ∧
    ∃ r, i.run x w.ledger w.fam w.authz = some r ∧ w' = ⟨w.ledger, r.2, r.1⟩ := by
  isi_ok [Initialize.exec]

/-- Family tables and the owners' repair permissions. -/
def Grants : Effects := { fam := true, authz := true }

theorem Initialize.within (x a i) : (Initialize.exec x a i).Within Grants := by
  unfold Initialize.exec; effects

/-- Only the exact direct signed genesis instruction initializes admission; no account can. -/
theorem Initialize.authority {x a i w w'} (h : (Initialize.exec x a i).run w = .ok ((), w')) :
    x.direct = true ∧ x.genesis = true := by
  obtain ⟨h1, h2, _⟩ := (Initialize.ok_iff ..).1 h
  exact ⟨h1, h2⟩

theorem installCouncil_council {x s c s'} (h : State.installCouncil x s c = some s') :
    s'.council.isSome = true := by
  simp only [State.installCouncil, Option.bind_eq_bind, Option.bind_eq_some_iff,
    Option.some.injEq] at h
  obtain ⟨_, _, _, _, n, _, rfl⟩ := h
  rfl

theorem establish_spec {l s z e r} (h : State.establish l s z e = some r) :
    r.1.council = s.council ∧ r.1.heads = s.heads ∧
    (r.2 = z ∨ r.2 = grant z e.owner (repairPerm e.provider)) := by
  unfold State.establish at h
  split at h
  · cases h; exact ⟨rfl, rfl, Or.inl rfl⟩
  · simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at h
    obtain ⟨_, _, m, _, rfl⟩ := h
    exact ⟨rfl, rfl, Or.inr rfl⟩

theorem admit_spec {x s e s'} (h : State.admit x s e = some s') :
    s'.council = s.council ∧ s.heads.get e.provider = none ∧
    s'.heads = s.heads.put e.provider
      ⟨1, x.height, x.nowMs, s.owners.get e.provider, false, e.material, true⟩ := by
  simp only [State.admit, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq, Bool.and_eq_true, Option.isNone_iff_eq_none] at h
  obtain ⟨o, ho, _, ⟨_, hn⟩, _, _, c, _, n, _, rfl⟩ := h
  exact ⟨rfl, hn, by rw [ho]⟩

theorem admitAll_council {x l} : ∀ {es s z r}, State.admitAll x l s z es = some r →
    r.1.council = s.council
  | [], s, z, r, h => by simp only [State.admitAll, Option.some.injEq] at h; rw [← h]
  | e :: t, s, z, r, h => by
    simp only [State.admitAll, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
    obtain ⟨q, h1, s', h2, h3⟩ := h
    rw [admitAll_council h3, (admit_spec h2).1, (establish_spec h1).1]

/-- Initialization happens once: afterwards the journal is occupied. -/
theorem Initialize.once {x a i w w'} (h : (Initialize.exec x a i).run w = .ok ((), w'))
    (x' : Ctx) (a' : AccountId) (i' : Init) (w'' : World State) :
    (Initialize.exec x' a' i').run w' ≠ .ok ((), w'') := by
  obtain ⟨_, _, _, _, _, _, _, _, _, _, r, hr, rfl⟩ := (Initialize.ok_iff ..).1 h
  simp only [Init.run, Option.bind_eq_bind, Option.bind_eq_some_iff] at hr
  obtain ⟨s1, h1, h2⟩ := hr
  intro h'
  obtain ⟨_, _, hv, _⟩ := (Initialize.ok_iff ..).1 h'
  have hc : r.1.council.isSome = true := by
    rw [admitAll_council h2]; exact installCouncil_council h1
  simp only [State.vacant, Bool.and_eq_true, Option.isNone_iff_eq_none] at hv
  have hn : r.1.council = none := hv.1.1.1.1.2
  rw [hn] at hc; cases hc

/-- The only permissions granted are the repair permissions of listed providers, to their listed
owners. -/
theorem admitAll_grants {x l} : ∀ {es s z r}, State.admitAll x l s z es = some r →
    r.2.roles = z.roles ∧ r.2.rolePerms = z.rolePerms ∧
    ∀ a p, p ∈ r.2.direct a → p ∈ z.direct a ∨
      ∃ e ∈ es, a = e.owner ∧ p = repairPerm e.provider
  | [], s, z, r, h => by
    simp only [State.admitAll, Option.some.injEq] at h
    subst h
    exact ⟨rfl, rfl, fun _ _ hp => Or.inl hp⟩
  | e :: t, s, z, r, h => by
    simp only [State.admitAll, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
    obtain ⟨q, h1, s', _, h3⟩ := h
    obtain ⟨g1, g2, g3⟩ := admitAll_grants h3
    rcases (establish_spec h1).2.2 with hz | hz
    · rw [hz] at g1 g2 g3
      refine ⟨g1, g2, fun a p hp => ?_⟩
      rcases g3 a p hp with h | ⟨e', he, h⟩
      · exact Or.inl h
      · exact Or.inr ⟨e', List.mem_cons_of_mem _ he, h⟩
    · rw [hz] at g1 g2 g3
      refine ⟨g1, g2, fun a p hp => ?_⟩
      rcases g3 a p hp with h | ⟨e', he, h⟩
      · simp only [grant] at h
        split at h
        · rename_i ha
          split at h
          · exact Or.inl h
          · rcases List.mem_cons.1 h with rfl | h
            · exact Or.inr ⟨e, List.mem_cons_self, ha, rfl⟩
            · exact Or.inl h
        · exact Or.inl h
      · exact Or.inr ⟨e', List.mem_cons_of_mem _ he, h⟩

theorem Initialize.no_escalation {x a i w w'}
    (h : (Initialize.exec x a i).run w = .ok ((), w')) :
    w'.authz.roles = w.authz.roles ∧ w'.authz.rolePerms = w.authz.rolePerms ∧
    ∀ b p, p ∈ w'.authz.direct b → p ∈ w.authz.direct b ∨
      ∃ e ∈ i.entries, b = e.owner ∧ p = repairPerm e.provider := by
  obtain ⟨_, _, _, _, _, _, _, _, _, _, r, hr, rfl⟩ := (Initialize.ok_iff ..).1 h
  simp only [Init.run, Option.bind_eq_bind, Option.bind_eq_some_iff] at hr
  obtain ⟨s1, _, h2⟩ := hr
  exact admitAll_grants h2

/-- Reachability: genesis runs at most once, so after any number of attempts the journal holds the
records of exactly one initialization. -/
inductive Reach (init : World State) : World State → Prop where
  | init : Reach init init
  | step {w w'} (x a i) : Reach init w → (Initialize.exec x a i).run w = .ok ((), w') →
      Reach init w'

theorem reachable_once {init w : World State} (h : Reach init w) : w = init ∨
    ∃ x a i, (Initialize.exec x a i).run init = .ok ((), w) := by
  induction h with
  | init => exact Or.inl rfl
  | step x a i _ hs ih =>
    rcases ih with rfl | ⟨x', a', i', h'⟩
    · exact Or.inr ⟨x, a, i, hs⟩
    · exact absurd hs (Initialize.once h' x a i _)

isi "iroha.sorafs.v1.provider_admission.initialize" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_provider_admission/genesis.rs::impl Execute for InitializeSorafsProviderAdmissionV1",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_provider_admission.rs::fn apply_inner(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::pub(super) fn apply_governed_provider_owner_action(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn grant_repair_worker_permission(",
    "crates/iroha_core/src/state.rs::pub fn add_account_permission(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn refresh_provider_musubi_locations("]
  model := Initialize.exec
  characterization := [Initialize.ok_iff]
  effects := [Initialize.within]
  authority := [Initialize.authority]
  invariant := [Initialize.once, Initialize.no_escalation]

end Iroha.Isi.SorafsMarket.Admission
