import Iroha.Isi.Kaigi.Types

/-! Tables of the Kaigi family, account-lineage resolution and record storage. The rekey directory and
SNS alias leases belong to other families and are read-only tables here. -/

namespace Iroha.Isi.Kaigi

/-- Account-id rekey continuity, as the handlers read it. -/
structure Lineage where
  /-- The rekey graph of these seeds is well formed and inside its work limit. -/
  graphOk : List AccountId → Bool
  /-- Connected component of an account. -/
  component : AccountId → List AccountId
  /-- Last successor of an account in the persisted graph. -/
  terminal : AccountId → AccountId
  /-- Active SNS lineage resolution; `none` is a failed resolution. -/
  live : AccountId → Option (Option AccountId)
  /-- Domain of the account's domain-qualified primary alias. -/
  home : AccountId → Option Nat
  /-- The primary alias resolves, as an active lease, to the account itself. -/
  aliasActive : AccountId → Bool

structure Verifier where
  registered : Bool
  active : Nat → Bool
  gasSchedule : Bool
  maxBytes : Nat

structure State where
  domains : Nat → Bool
  calls : CallId → Option Record
  relays : Nat → AccountId → Option Relay
  feedback : Nat → AccountId → Option Feedback
  /-- `kaigi_relay_registry`. -/
  registry : List (AccountId × Nat)
  /-- Governance allowlist metadata: absent, malformed, or a list. -/
  allow : Nat → Option (Option (List AccountId))
  /-- `kaigi_account_dependencies`. -/
  deps : AccountId → List Dep
  /-- Calls in the typed tables, which only the relay guard of this family reads. A root that does not
  select typed calls has none. -/
  typed : CallId → Option TypedUse := fun _ => none
  lineage : Lineage
  authVerifier : Option Verifier
  usageVerifier : Option Verifier
  /-- Lengths of the confidential proofs charged to this transaction. -/
  proofs : List Nat
  metadataLimit : Nat

structure Ctx where
  network : Nat
  height : Nat
  now : Nat
  pure_ : Pure
  /-- The confidential quota admits one more proof of this length. -/
  quota : List Nat → Nat → Bool

/-! ## Lineage -/

/-- `resolve_persisted_kaigi_rekey_successor`; the outer `none` is a rejection. -/
def persisted (g : Lineage) (l : Ledger) (a : AccountId) : Option (Option AccountId) :=
  let reg := (g.component a).eraseDups.filter fun x => l.account x
  if reg.isEmpty then some none
  else if reg = [g.terminal a] then some (some (g.terminal a)) else none

/-- `resolve_active_kaigi_account_with_graph`. -/
def active (g : Lineage) (l : Ledger) (a : AccountId) : Option (Option AccountId) :=
  (g.live a).bind fun lv => (persisted g l a).bind fun ps =>
    match lv, ps with
    | some x, some y => if x = y then some (some x) else none
    | some x, none => some (some x)
    | none, y => some y

/-- `accounts_share_active_lineage_with_graph`. -/
def shares (g : Lineage) (l : Ledger) (a b : AccountId) : Option Bool :=
  (active g l a).bind fun x => (active g l b).map fun y => x.isSome && x == y

/-- The same with its own graph. -/
def sharesFresh (g : Lineage) (l : Ledger) (a b : AccountId) : Option Bool :=
  if g.graphOk [a, b] = true then shares g l a b else none

/-- The lineage as the graph of one seed shows it: an account of another component stands alone, so an
ID that somebody else gave up is not recognized as such. -/
def Lineage.seeded (g : Lineage) (seed : AccountId) : Lineage :=
  { g with
    component := fun a => if (g.component seed).contains a then g.component a else [a]
    terminal := fun a => if (g.component seed).contains a then g.terminal a else a }

/-- `relay_domain_with_graph`: the active subject's active, domain-qualified home. -/
def relayDomain (f : State) (l : Ledger) (a : AccountId) : Option Nat :=
  (active f.lineage l a).bind fun s => s.bind fun x =>
    if l.account x = true ∧ f.lineage.aliasActive x = true then
      (f.lineage.home x).filter f.domains else none

/-- `relay_domain_from_persisted_graph`: no active lease is required. -/
def persistedDomain (f : State) (l : Ledger) (a : AccountId) : Option Nat :=
  (persisted f.lineage l a).bind fun s => s.bind fun x =>
    if l.account x = true then (f.lineage.home x).filter f.domains else none

/-- `record_participant_indexes_in_active_lineage`: at most one stored identity, still active. -/
def memberIn (g : Lineage) (l : Ledger) (r : Record) (a : AccountId) : Option (Option AccountId) :=
  match r.participants.filter fun x => (g.component a).contains x with
  | [] => some none
  | [x] => (shares g l x a).bind fun ok => if ok then some (some x) else none
  | _ => none

/-- `record_has_participant_in_active_lineage`. -/
def associated (g : Lineage) (l : Ledger) (r : Record) (a : AccountId) : Option Bool :=
  if r.isPrivate then
    match r.seats.filter fun s => (g.component a).contains s.account with
    | [] => some false
    | [s] => if s.active.isSome then shares g l s.account a else some false
    | _ => none
  else (memberIn g l r a).map (·.isSome)

/-! ## Dependency index -/

/-- `ensure_kaigi_account_dependency_replacement`. -/
def depsConsistent (f : State) (d : Dep) (old new : List AccountId) : Bool :=
  (old ++ new).all fun a => (f.deps a).contains d == old.contains a

/-- `apply_kaigi_account_dependency_replacement`. -/
def replaceDeps (deps : AccountId → List Dep) (d : Dep) (old new : List AccountId) :
    AccountId → List Dep := fun a =>
  if new.contains a then (if (deps a).contains d then deps a else deps a ++ [d])
  else if old.contains a then (deps a).filter (· != d) else deps a

/-! ## Records -/

/-- Compact JSON ban, including the separator. -/
def banJsonBytes : Nat := 91

private def firstEvictionCredit : List Nat → Nat
  | [] => reservedBytes
  | x :: xs => xs.foldl min x

/-- `storage_reservation_v1::eviction_growth`. Each transparent seat releases its
quoted ID. Only the smallest surplus is guaranteed when creating the host map.
A private eviction releases the seat's entire departure reservation. -/
def evictionGrowth (owner : Nat) (literals : List Nat) : Nat :=
  (literals.map (fun n => banJsonBytes - n)).sum +
    (owner - (firstEvictionCredit literals - banJsonBytes))

private theorem foldMin_le (xs : List Nat) (n : Nat) : xs.foldl min n ≤ n := by
  induction xs generalizing n with
  | nil => exact Nat.le_refl _
  | cons x xs ih => exact Nat.le_trans (ih (min n x)) (Nat.min_le_left _ _)

/-- Removing any transparent seat pays for the first ban and leaves the other
seats' reservations intact. The host map is present after this eviction. -/
theorem evictionGrowth_transparent (owner quoted : Nat) (before after : List Nat) :
    owner + banJsonBytes + evictionGrowth 0 (before ++ after) ≤
      evictionGrowth owner (before ++ quoted :: after) + quoted := by
  have credit : firstEvictionCredit (before ++ quoted :: after) ≤ quoted := by
    cases before with
    | nil => exact foldMin_le after quoted
    | cons x xs =>
      simp only [List.cons_append, firstEvictionCredit, List.foldl_append, List.foldl_cons]
      exact Nat.le_trans (foldMin_le after _) (Nat.min_le_right _ _)
  simp only [evictionGrowth, List.map_append, List.map_cons, List.sum_append, List.sum_cons,
    Nat.zero_sub, Nat.add_zero]
  omega

/-- A private eviction releases one departure reservation even when no
transparent account literal is removed. -/
theorem evictionGrowth_private (owner : Nat) :
    owner + banJsonBytes + evictionGrowth 0 [] ≤ evictionGrowth owner [] + reservedBytes := by
  simp [evictionGrowth, firstEvictionCredit, reservedBytes, banJsonBytes]
  omega

/-- The fast path may ignore every reclaimed literal and overestimate the host key. -/
theorem evictionGrowth_upper (owner bound : Nat) (literals : List Nat) (h : owner ≤ bound) :
    evictionGrowth owner literals ≤ literals.length * banJsonBytes + bound := by
  apply Nat.add_le_add _ (Nat.le_trans (Nat.sub_le _ _) h)
  induction literals with
  | nil => simp
  | cons x xs ih =>
    simp only [List.map_cons, List.sum_cons, List.length_cons, Nat.add_mul, Nat.one_mul]
    omega

def Record.evictionBytes (p : Pure) (r : Record) : Nat :=
  if r.evictionSlots == 0 then 0 else
    let owner := if r.noted.contains r.host || r.hostEntries != 0 then 0 else p.literalBytes r.host + 3
    evictionGrowth owner (r.participants.map p.literalBytes)

/-- `storage_reservation_v1::enforce`. -/
def reservationOk (ctx : Ctx) (f : State) (r : Record) : Bool :=
  decide (ctx.pure_.size r +
    (if !r.ended then (r.roster.length + 1) * reservedBytes else 0) + r.evictionBytes ctx.pure_ ≤
      min maxRecordJson f.metadataLimit)

def storeGuards (ctx : Ctx) (f : State) (old : List AccountId) (r : Record) : Guards :=
  [ (r.valid ctx.pure_, .policy),
    (decide (ctx.pure_.size r ≤ maxRecordJson ∧ ctx.pure_.size r ≤ f.metadataLimit), .policy),
    (reservationOk ctx f r, .policy),
    (depsConsistent f (.call r.id) old r.dependents, .policy),
    (f.domains r.id.domain, .notFound) ]

def withRecord (f : State) (old : List AccountId) (r : Record) : State :=
  { f with
    calls := put f.calls r.id (some r)
    deps := replaceDeps f.deps (.call r.id) old r.dependents }

def store (ctx : Ctx) (old : List AccountId) (r : Record) : Prog State Unit := do
  let w ← view
  checkAll (storeGuards ctx w.fam old r)
  setFam (withRecord w.fam old r)

theorem store_ok {ctx : Ctx} {old : List AccountId} {r : Record} {w w' : World State} {u : Unit} :
    (store ctx old r).run w = .ok (u, w') ↔
      Passed (storeGuards ctx w.fam old r) ∧ w' = { w with fam := withRecord w.fam old r } := by
  isi_ok [store, checkAll_ok]

theorem store_within (ctx : Ctx) (old : List AccountId) (r : Record) :
    (store ctx old r).Within Effects.tables :=
  .bind .view fun _ => .bind (checkAll_within _) fun _ => .setFam rfl _

attribute [irreducible] store

/-- `decode_stored_kaigi_record`: the stored value is well formed. -/
def stored (ctx : Ctx) (f : State) (id : CallId) : Option Record :=
  (f.calls id).filter fun r => r.id == id && r.valid ctx.pure_ && decide (ctx.pure_.size r ≤ maxRecordJson) &&
    r.manifest.all (·.valid ctx.pure_)

theorem stored_eq {ctx : Ctx} {f : State} {id : CallId} {r : Record}
    (h : stored ctx f id = some r) : f.calls id = some r ∧ r.id = id ∧ r.valid ctx.pure_ = true := by
  unfold stored at h
  simp only [Option.filter_eq_some_iff, Bool.and_eq_true, beq_iff_eq] at h
  exact ⟨h.1, h.2.1.1.1, h.2.1.1.2⟩

/-! ## Proof verification -/

/-- `validate_configured_verifier`, the proof quota and the bound proof relation. -/
def verifierOk (ctx : Ctx) (v : Option Verifier) (used : List Nat) (p : ProofBytes) : Bool :=
  v.any fun x => x.registered && x.active ctx.height && x.gasSchedule && x.maxBytes != 0 &&
    decide (p.length ≤ x.maxBytes) && p.length != 0 && ctx.quota used p.length

/-- `verify_authorization`: complete artifacts, stored commitment, current root, proof. -/
def authorized (ctx : Ctx) (f : State) (a : Artifacts) (x : AuthContext) (expected : Option Nat) :
    Bool :=
  match a.commitment, a.nullifier, a.root, a.proof with
  | some c, some n, some r, some p =>
    expected.all (· == c) && r == x.root && verifierOk ctx f.authVerifier f.proofs p &&
      ctx.pure_.verifyAuth p x c n
  | _, _, _, _ => false

/-- `ensure_action_capacity_v1`: every live leave and the host end stay reserved. -/
def capacityOk (nullifiers live : Nat) (a : Action) : Bool :=
  match a with
  | .create => decide (nullifiers = 0 ∧ live = 0) && decide (2 ≤ maxNullifiers)
  | .join => decide (nullifiers + 1 + (live + 2) ≤ maxNullifiers)
  | .leave => decide (0 < live) && decide (nullifiers + 1 + live ≤ maxNullifiers)
  | .finish => decide (nullifiers + 1 ≤ maxNullifiers)

def charge (f : State) (a : Artifacts) : State :=
  { f with proofs := f.proofs ++ a.proof.elim [] fun p => [p.length] }

end Iroha.Isi.Kaigi
