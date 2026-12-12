import Iroha.Isi.SorafsPin.CapacityTelemetry

/-!
# Governed SoraFS reliability selection — pin and telemetry rules

The earlier selection keeps its original instruction characterizations. These projections
apply after the root selects the entire reliability bundle. Capacity metadata decoding,
signature validation, committed index equality on activation and the absence of an external
Musubi dependency are premises. A digest identifies one canonical prepaid deadline.
-/

namespace Iroha.Isi.SorafsPin.Reliability

/-- Count the rebound entries after verifying each owner against the compiled catalog. -/
def selection (count total : Nat) (oneOwner : Bool) : Option Bool :=
  if count = 0 then some false else if count = total ∧ oneOwner then some true else none

theorem complete_binding {count total same} (h : selection count total same = some true) :
    count = total ∧ same = true := by
  unfold selection at h
  split at h
  · contradiction
  · split at h
    · assumption
    · contradiction

/-- At the transition boundary the predecessor must have drained settlement custody. -/
def transition (before after : Bool) (orders channels : Nat) (indexChecked : Bool) : Bool :=
  if before then after else !after || (orders == 0 && channels == 0 && indexChecked)

theorem activate_drained {a b checked} (h : transition false true a b checked = true) :
    a = 0 ∧ b = 0 ∧ checked = true := by
  simpa [transition, and_assoc] using h

theorem no_downgrade (a b : Nat) (checked : Bool) : transition true false a b checked = false := rfl

/-- A retained slot consumes its existing charge. New slots consume the actual content bytes. -/
def reserve (used bytes capacityGiB : Nat) (retained : Bool) : Option Nat :=
  let next := used + if retained then 0 else bytes
  if next ≤ capacityGiB * 1073741824 ∧ next ≤ u64Max then some next else none

theorem reserve_exact {u b cap next retained} (h : reserve u b cap retained = some next) :
    next = u + (if retained then 0 else b) ∧ next ≤ cap * 1073741824 ∧ next ≤ u64Max := by
  let charge := u + if retained then 0 else b
  change (if charge ≤ cap * 1073741824 ∧ charge ≤ u64Max then some charge else none) = some next at h
  split at h
  · rename_i hcap
    have eq := Option.some.inj h
    rw [← eq]
    exact ⟨rfl, hcap⟩
  · contradiction

/-- Prepaid bytes are multiplied by replicas and the full window before rounding. -/
def byteSeconds (size copies start stop window : Nat) : Option Nat :=
  let raw := max size 1 * copies * max (stop - start) window
  if 0 < copies ∧ start < stop ∧ raw ≤ Pricing.u128Max then some raw else none

def roundUp (amount denominator : Nat) : Nat := (amount + denominator - 1) / denominator

/-- After validating the pricing tier and its fixed-point representation. -/
def byteFee (rate size copies start stop window : Nat) : Option Nat := do
  let work ← byteSeconds size copies start stop window
  let units := roundUp (rate * work) (Pricing.gib * Pricing.month * Pricing.nano)
  Pricing.canonical (units * Pricing.nano)

/-- The fee covers the exact rational charge and the excess is less than one billing unit. -/
theorem one_rounding (n d : Nat) (denom : 0 < d) :
    n ≤ roundUp n d * d ∧ roundUp n d * d < n + d := by
  have bounded := Nat.mod_lt (n + d - 1) denom
  have balance := Nat.mod_add_div (n + d - 1) d
  unfold roundUp
  rw [Nat.mul_comm (_ / _) d]
  omega

theorem small_pin_exact :
    byteSeconds 512 3 100 200 60 = some 153600 := by decide

structure Candidate where
  provider : Nat
  owner : AccountId
  signer : AccountId
  pool : Nat
  domain : Option Nat
  validUntil : Nat

def independent (x y : Candidate) : Prop :=
  x.owner ≠ y.owner ∧ x.signer ≠ y.signer ∧ x.owner ≠ y.signer ∧ x.signer ≠ y.owner ∧
  x.pool ≠ y.pool ∧ (y.domain = none ∨ x.domain ≠ y.domain)

/-- A successful insertion into the greedy ranked scan. -/
inductive Placement (termEnd : Nat) : List Candidate → Prop where
  | empty : Placement termEnd []
  | add {prior : List Candidate} {c : Candidate} : Placement termEnd prior → termEnd ≤ c.validUntil →
      (∀ p ∈ prior, independent p c) → Placement termEnd (c :: prior)

/-- All selected replicas cover the prepaid term and use distinct custody and stake pools. -/
theorem placement_sound {t selected} (h : Placement t selected) :
    (∀ c ∈ selected, t ≤ c.validUntil) ∧
    selected.Pairwise (fun y x => independent x y) := by
  induction h with
  | empty => simp
  | add _ term sep ih =>
    exact ⟨by simpa using And.intro term ih.1, List.pairwise_cons.mpr ⟨sep, ih.2⟩⟩

def releaseCount (u : Pin.Usage) : Pin.Usage := { u with count := u.count - 1 }

/-- The index is checked on activation and restore. A nonempty direct edge forces a charge. -/
def edgesCharged (s : Pin.State) : Prop :=
  ∀ d l, s.lineage d = some l → ∀ key p, s.pins.get key = some p →
    p.successorOf = some d → 0 < l.successors

def removeLeaf (s : Pin.State) (d : Nat) (p : Pin.Pin) (g u : Pin.Usage) : Pin.State :=
  { s with
    pins := s.pins.del d
    orders := s.orders.del (Pin.autoId d)
    marker := fun l k => if l = .retired ∧ k = d then none else s.marker l k
    globalUsage := some (releaseCount g)
    usage := Pin.upd s.usage p.submitter (if u.count = 1 then none else some (releaseCount u))
    lineage := fun k => if k = d then none else if p.successorOf = some k then
      (s.lineage k).map (fun a => { a with successors := a.successors - 1 }) else s.lineage k }

/-- One previously retired row visited by the block-start sweep. `unreferenced` also covers
the manual-order, Musubi and alias protections. -/
structure Reclaims (s : Pin.State) (d : Nat) (p : Pin.Pin) (g u : Pin.Usage)
    (unreferenced : Bool) (s' : Pin.State) : Prop where
  found : s.pins.get d = some p
  retired : ∃ e, p.status = .retired e ∧ e ≤ s.epoch
  elapsed : p.retention ≤ s.epoch
  leaf : ∃ l, s.lineage d = some l ∧ l.successors = 0
  clear : unreferenced = true
  closed : ∀ o, s.orders.get (Pin.autoId d) = some o → o.status ≠ .pending
  global : s.globalUsage = some g ∧ 0 < g.count
  localUsage : s.usage p.submitter = some u ∧ 0 < u.count
  last : u.count = 1 → u.bytes = 0
  after : s' = removeLeaf s d p g u

variable {s s' : Pin.State} {d : Nat} {p : Pin.Pin} {g u : Pin.Usage} {free : Bool}

theorem no_orphan (edges : edgesCharged s) (h : Reclaims s d p g u free s') :
    ∀ k child, s'.pins.get k = some child → child.successorOf ≠ some d := by
  obtain ⟨l, hl, zero⟩ := h.leaf
  intro k child hc parent
  rw [h.after] at hc
  simp only [removeLeaf, Table.get_del] at hc
  split at hc
  · contradiction
  · have pos := edges d l hl k child hc parent
    omega

theorem reclaimed_counts (h : Reclaims s d p g u free s') :
    s'.pins.get d = none ∧ s'.orders.get (Pin.autoId d) = none ∧ s'.lineage d = none ∧
    (s'.globalUsage.getD ⟨0, 0⟩).count + 1 = g.count ∧
    (s'.globalUsage.getD ⟨0, 0⟩).bytes = g.bytes ∧
    (s'.usage p.submitter |>.getD ⟨0, 0⟩).count + 1 = u.count ∧
    (s'.usage p.submitter |>.getD ⟨0, 0⟩).bytes = u.bytes := by
  have h₁ := h.global.2
  have h₂ := h.localUsage.2
  by_cases hu : u.count = 1
  · have z := h.last hu
    simp [h.after, removeLeaf, hu, releaseCount, z]
    omega
  · simp [h.after, removeLeaf, hu, releaseCount]
    omega

theorem no_readmission (h : Reclaims s d p g u free s') (later : Nat) (time : s.epoch ≤ later) :
    ¬ later < p.retention := Nat.not_lt_of_ge (Nat.le_trans h.elapsed time)

theorem sweep_bound (keys : List Nat) : (keys.take 16).length ≤ 16 := by
  rw [List.length_take]
  exact Nat.min_le_left _ _

open Capacity

/-- Report checks specific to the independently metered selection. -/
structure Metered (state : Capacity.State) (meter owner : AccountId) (signer : Option AccountId)
    (r : Report) (row : Pin.Capacity) (permitted : Bool) : Prop where
  permission : permitted = true
  allowed : state.cfg.submitterOk meter r.provider = true
  bound : state.pin.owners r.provider = some owner
  other : meter ≠ owner
  independentSigner : signer ≠ some meter
  current : state.pin.capacity.get r.provider = some row
  fresh : (state.ledger r.provider).nonce < r.nonce
  sequence : follows state.cfg r (state.ledger r.provider) = true
  window : row.validFrom ≤ r.windowStart ∧ r.windowStart < r.windowEnd ∧
    r.windowEnd ≤ row.validUntil ∧ r.windowEnd ≤ state.pin.epoch
  committed : r.declared = row.committed
  load : r.utilised ≤ r.effective ∧ r.effective ≤ r.declared
  health : r.uptimeBps ≤ 10000 ∧ r.porBps ≤ 10000

theorem signed_measurement {st meter owner signer r row perm}
    (h : Metered st meter owner signer r row perm) :
    perm = true ∧ meter ≠ owner ∧ signer ≠ some meter ∧
    r.windowEnd ≤ st.pin.epoch ∧ r.utilised ≤ row.committed := by
  refine ⟨h.permission, h.other, h.independentSigner, h.window.2.2.2, ?_⟩
  rw [← h.committed]
  exact Nat.le_trans h.load.1 h.load.2

/-- The existing fee/credit transition with only the demand floor disabled. -/
def meteringState (st : Capacity.State) : Capacity.State :=
  { st with cfg := { st.cfg with utilFloor := 0 } }

theorem no_repeat_meter {st meter owner signer r row perm k x}
    (paid : settle (meteringState st) k r = some x) :
    ¬ Metered (recorded st r x) meter owner signer r row perm := by
  obtain ⟨f, _, l, hl, _, _, _, _, _, _, _, nonce, _⟩ := settle_some paid
  obtain ⟨_, eq, _⟩ := accrue_some hl
  intro repeated
  have newer := repeated.fresh
  simp [recorded, State.ledger, nonce, eq] at newer

theorem healthy_idle_no_strike (cfg : Config) (r : Report) (c : Credit)
    (pdp : r.pdpFailures ≤ cfg.maxPdp) (potr : r.potrBreaches ≤ cfg.maxPotr)
    (up : min cfg.uptimeFloor 10000 ≤ r.uptimeBps) (por : min cfg.porFloor 10000 ≤ r.porBps) :
    strike { cfg with utilFloor := 0 } r c = some { c with strikes := 0 } := by
  simp [strike, Config.underDelivered, Config.proofFailure, Nat.not_lt.mpr pdp,
    Nat.not_lt.mpr potr, Nat.not_lt.mpr up, Nat.not_lt.mpr por]

end Iroha.Isi.SorafsPin.Reliability
