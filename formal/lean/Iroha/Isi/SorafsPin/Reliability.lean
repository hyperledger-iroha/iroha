import Iroha.Isi.SorafsPin.CapacityTelemetry

/-!
# Governed SoraFS reliability selection — pin and telemetry rules

The earlier selection keeps its original instruction characterizations. These projections
apply after the root selects the entire reliability bundle. Capacity metadata decoding,
signature validation, committed index equality on activation and the absence of an external
Musubi dependency are premises. A digest identifies one canonical prepaid deadline.

For telemetry, the root's binding count and common implementation are computed against a
valid compiled catalog. `pin.capacity` and `decls` project the same declaration. The latter
exists only for canonical owner metadata. `completionSigner` projects the optional ingest
authority's signer without filtering by validity. The meter is the authenticated sender and
unit permissions include direct and role grants with a null payload. Report fields and
epochs are in the Rust unsigned ranges. The model proves admission and accounting in the
projected tables. It omits diagnostics, proof-health events and specific refusal messages.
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

/-- The parts of a provider's native admission that can change after the transition that stored
it. `honoured` says that every later council revision preserved the admissions made before it.
Decoding, predecessor digests and the original signatures are premises. -/
structure Admission where
  owner : AccountId
  revoked : Bool
  issuedAt : Nat
  retention : Nat
  honoured : Bool

/-- Read at the deterministic time of the executing block. A missing record admits nobody. -/
def admitted (record : Option Admission) (owner : AccountId) (now : Nat) : Bool :=
  match record with
  | none => false
  | some a => !a.revoked && decide (a.owner = owner) && decide (a.issuedAt ≤ now) &&
      decide (now < a.retention) && a.honoured

theorem admitted_current {r owner now} (h : admitted r owner now = true) :
    ∃ a, r = some a ∧ a.revoked = false ∧ a.owner = owner ∧
      a.issuedAt ≤ now ∧ now < a.retention ∧ a.honoured = true := by
  cases r with
  | none => simp [admitted] at h
  | some a =>
    simp only [admitted, Bool.and_eq_true, Bool.not_eq_true', decide_eq_true_eq] at h
    exact ⟨a, rfl, h.1.1.1.1, h.1.1.1.2, h.1.1.2, h.1.2, h.2⟩

/-- Time alone ends an admission, for every later block. -/
theorem ended_admission (a : Admission) (owner : AccountId) {now later : Nat}
    (ended : a.retention ≤ now) (time : now ≤ later) : admitted (some a) owner later = false := by
  have : ¬ later < a.retention := by omega
  simp [admitted, this]

structure Candidate where
  provider : Nat
  owner : AccountId
  signer : AccountId
  pool : Nat
  domain : Option Nat
  validUntil : Nat
  admission : Option Admission

def independent (x y : Candidate) : Prop :=
  x.owner ≠ y.owner ∧ x.signer ≠ y.signer ∧ x.owner ≠ y.signer ∧ x.signer ≠ y.owner ∧
  x.pool ≠ y.pool ∧ (y.domain = none ∨ x.domain ≠ y.domain)

/-- Term and independence of a set of copies, built one candidate at a time. A slot that the
ledger already charged must keep both, whether or not its provider is still admitted. -/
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

/-- A successful insertion into the greedy ranked scan of automatic placement. Every copy is
new, so every provider needs a current admission at the executing block's time `now`. -/
inductive Selection (now termEnd : Nat) : List Candidate → Prop where
  | empty : Selection now termEnd []
  | add {prior : List Candidate} {c : Candidate} : Selection now termEnd prior →
      termEnd ≤ c.validUntil → (∀ p ∈ prior, independent p c) →
      admitted c.admission c.owner now = true → Selection now termEnd (c :: prior)

/-- Automatic placement is a sound placement on providers that are admitted when charged. -/
theorem selection_sound {now t selected} (h : Selection now t selected) :
    Placement t selected ∧ ∀ c ∈ selected, admitted c.admission c.owner now = true := by
  induction h with
  | empty => exact ⟨.empty, by simp⟩
  | add _ term sep current ih =>
    exact ⟨.add ih.1 term sep, by simpa using And.intro current ih.2⟩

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

def meterPerm : Perm := unitPerm "CanSubmitSorafsTelemetry"

/-- The gap to the last window starts no earlier than the current term, because no window
could be metered between a lapsed declaration and its renewal. -/
def followsTerm (g : Config) (r : Report) (validFrom : Nat) (l : FeeLedger) : Bool :=
  decide (l.lastEnd = 0) || (decide (l.lastEnd ≤ r.windowStart) && decide (l.lastEnd < r.windowEnd) &&
    decide (r.windowStart - max l.lastEnd validFrom ≤ g.maxGap))

/-- Every window that the original rule accepts is still accepted. -/
theorem followsTerm_of_follows {g r validFrom l} (h : follows g r l = true) :
    followsTerm g r validFrom l = true := by
  simp only [follows, followsTerm, Bool.or_eq_true, Bool.and_eq_true, decide_eq_true_eq] at h ⊢
  omega

/-- All identities and the permission come from the same pre-state as the last nonce. -/
structure Metered (w : World Capacity.State) (meter : AccountId) (r : Report)
    (row : Pin.Capacity) (decl : Decl) : Prop where
  permission : w.authz.holds meter meterPerm = true
  allowed : w.fam.cfg.submitterOk meter r.provider = true
  current : w.fam.pin.capacity.get r.provider = some row
  declared : w.fam.decls r.provider = some decl
  bound : w.fam.pin.owners r.provider = some decl.ownerMeta
  other : meter ≠ decl.ownerMeta
  independentSigner : w.fam.completionSigner r.provider ≠ some meter
  fresh : (w.fam.ledger r.provider).nonce < r.nonce
  sequence : followsTerm w.fam.cfg r row.validFrom (w.fam.ledger r.provider) = true
  window : row.validFrom ≤ r.windowStart ∧ r.windowStart < r.windowEnd ∧
    r.windowEnd ≤ row.validUntil ∧ r.windowEnd ≤ w.fam.pin.epoch
  committed : r.declared = row.committed
  nonzero : w.fam.cfg.rejectZero = true → r.declared ≠ 0
  load : r.utilised ≤ r.effective ∧ r.effective ≤ r.declared
  health : r.uptimeBps ≤ 10000 ∧ r.porBps ≤ 10000
  counts : r.pdpFailures ≤ r.pdpChallenges ∧ r.potrBreaches ≤ r.potrWindows

/-- A successful meter check excludes both forms of provider self-reporting. -/
theorem signed_measurement {w meter r row decl} (h : Metered w meter r row decl) :
    w.authz.holds meter meterPerm = true ∧ meter ≠ decl.ownerMeta ∧
    w.fam.completionSigner r.provider ≠ some meter ∧
    r.windowEnd ≤ w.fam.pin.epoch ∧ r.utilised ≤ row.committed := by
  refine ⟨h.permission, h.other, h.independentSigner, h.window.2.2.2, ?_⟩
  rw [← h.committed]
  exact Nat.le_trans h.load.1 h.load.2

/-- A renewal under the original rules may have left less declared than used. -/
def healed (l : FeeLedger) : FeeLedger := { l with declared := max l.declared l.utilised }

/-- Charging `debit` against this balance leaves `available - debit`, or nothing if the balance
is too small. Rust charges the smaller of both amounts, which gives the same balance. -/
def covering (debit : Nat) (c : Credit) : Credit := { c with available := max c.available debit }

/-- The state from which one window is settled. The demand floor of the strike calculation is
zero, the totals are healed and the charge never exceeds the credit. The original policy
stays in the successor state. With u64 GiB inputs the utilisation ratio fits Rust's u128. -/
def meteringState (st : Capacity.State) (k : Pricing.Cls) (r : Report) : Capacity.State :=
  let debit := ((fees st.pin.schedule k r).map (fun f => f.storage + f.egress)).getD 0
  { st with
    cfg := { st.cfg with utilFloor := 0 }
    ledgers := Pin.upd st.ledgers r.provider (some (healed (st.ledger r.provider)))
    credit := Pin.upd st.credit r.provider ((st.credit r.provider).map (covering debit)) }

theorem metering_ledger (st : Capacity.State) (k : Pricing.Cls) (r : Report) :
    (meteringState st k r).ledger r.provider = healed (st.ledger r.provider) := by
  simp [meteringState, State.ledger]

/-- Settlement replaces the provider's ledger, so the healed one is never stored by itself. -/
theorem recorded_ledger (st : Capacity.State) (k : Pricing.Cls) (r : Report)
    (x : FeeLedger × Option Credit) (p : Nat) :
    (recorded (meteringState st k r) r x).ledger p = (recorded st r x).ledger p := by
  by_cases hp : p = r.provider <;> simp [recorded, meteringState, State.ledger, hp]

/-- A total left behind by an earlier renewal cannot refuse a bounded report. -/
theorem healed_admits (l : FeeLedger) (r : Report) (load : r.utilised ≤ r.declared) :
    (healed l).utilised + r.utilised ≤ (healed l).declared + r.declared := by
  simp only [healed]
  omega

/-- Exhausted credit pays what is left. It cannot refuse the window and its penalties. -/
theorem covering_charge {c : Credit} {debit epoch : Nat} (time : c.lastSettlement < epoch)
    (fits : representable (c.available - debit) = true) :
    (covering debit c).charge debit epoch =
      some { c with available := c.available - debit, lastSettlement := epoch } := by
  have left : max c.available debit - debit = c.available - debit := by omega
  have enough : debit ≤ max c.available debit := by omega
  simp [covering, Credit.charge, time, left, fits, enough]

/-- `RecordCapacityTelemetry` under the reliability selection. Exact commitment and the
load chain imply all common upper bounds. A strict nonce increase rules out zero and the
original selection's idempotent branch. An idle provider can still be measured. -/
def recordTelemetry (meter : AccountId) (r : Report) : Prog Capacity.State Unit := do
  requirePerm meter meterPerm
  let w ← view
  let s := w.fam
  require (decide (r.windowEnd ≤ s.pin.epoch)) .policy
  require (decide (r.uptimeBps ≤ 10000 ∧ r.porBps ≤ 10000)) .malformed
  require (decide (r.pdpFailures ≤ r.pdpChallenges ∧ r.potrBreaches ≤ r.potrWindows)) .malformed
  require (s.cfg.submitterOk meter r.provider) .unauthorized
  let row ← expect (s.pin.capacity.get r.provider) .notFound
  let decl ← expect (s.decls r.provider) .notFound
  require (decide (s.pin.owners r.provider = some decl.ownerMeta)) .unauthorized
  require (decide (meter ≠ decl.ownerMeta)) .unauthorized
  require (decide (s.completionSigner r.provider ≠ some meter)) .unauthorized
  require (decide (r.declared = row.committed)) .policy
  require (decide (row.validFrom ≤ r.windowStart ∧ r.windowEnd ≤ row.validUntil)) .policy
  require (decide (s.cfg.rejectZero = true → r.declared ≠ 0)) .policy
  require (decide (r.utilised ≤ r.effective ∧ r.effective ≤ r.declared)) .policy
  require (decide (r.windowStart < r.windowEnd)) .policy
  require (decide ((s.ledger r.provider).nonce < r.nonce)) .policy
  require (followsTerm s.cfg r row.validFrom (s.ledger r.provider)) .policy
  let k ← expect row.cls .malformed
  let x ← expect (settle (meteringState s k r) k r) .arithmetic
  setFam (recorded s r x)

theorem recordTelemetry_ok_iff (meter : AccountId) (r : Report) (w w' : World Capacity.State) :
    (recordTelemetry meter r).run w = .ok ((), w') ↔
      ∃ row decl, Metered w meter r row decl ∧
        ∃ k x, row.cls = some k ∧ settle (meteringState w.fam k r) k r = some x ∧
          w' = { w with fam := recorded w.fam r x } := by
  isi_ok [recordTelemetry]
  constructor
  · rintro ⟨perm, now, up, por, pdp, potr, allowed, row, hr, decl, hd, owner, other,
      signer, committed, start, stop, nz, used, eff, span, fresh, seq, k, hk, x, paid, post⟩
    exact ⟨row, ⟨decl, perm, allowed, hr, hd, owner, other, signer, fresh, seq,
      ⟨start, span, stop, now⟩, committed, nz, ⟨used, eff⟩, ⟨up, por⟩, ⟨pdp, potr⟩⟩,
      k, hk, x, paid, post⟩
  · rintro ⟨row, ⟨decl, m⟩, k, hk, x, paid, post⟩
    exact ⟨m.permission, m.window.2.2.2, m.health.1, m.health.2, m.counts.1, m.counts.2,
      m.allowed, row, m.current, decl, m.declared, m.bound, m.other, m.independentSigner,
      m.committed, m.window.1, m.window.2.2.1, m.nonzero, m.load.1, m.load.2, m.window.2.1,
      m.fresh, m.sequence, k, hk, x, paid, post⟩

theorem recordTelemetry_within (meter : AccountId) (r : Report) :
    (recordTelemetry meter r).Within Effects.tables := by
  unfold recordTelemetry; effects

/-- Route only by the committed binding projection. A partial or mixed rebinding refuses. -/
def selectedTelemetry (count total : Nat) (same : Bool) (a : AccountId) (r : Report) :
    Prog Capacity.State Unit :=
  match selection count total same with
  | none => fail .policy
  | some false => Capacity.Telemetry.exec a r
  | some true => recordTelemetry a r

theorem selectedTelemetry_ok_iff (count total : Nat) (same : Bool) (a : AccountId)
    (r : Report) (w w' : World Capacity.State) :
    (selectedTelemetry count total same a r).run w = .ok ((), w') ↔
      (count = 0 ∧ (Capacity.Telemetry.exec a r).run w = .ok ((), w')) ∨
      (count ≠ 0 ∧ count = total ∧ same = true ∧ (recordTelemetry a r).run w = .ok ((), w')) := by
  by_cases zero : count = 0
  · simp [selectedTelemetry, selection, zero]
  by_cases full : count = total
  · cases same <;> simp [selectedTelemetry, selection, zero, ← full, fail, Prog.run]
  · simp [selectedTelemetry, selection, zero, full, fail, Prog.run]

theorem no_repeat_meter {w : World Capacity.State} {meter r row decl k x}
    (paid : settle (meteringState w.fam k r) k r = some x) :
    ¬ Metered { w with fam := recorded w.fam r x } meter r row decl := by
  obtain ⟨f, _, l, hl, _, _, _, _, _, _, _, nonce, _⟩ := settle_some paid
  obtain ⟨_, eq, _⟩ := accrue_some hl
  intro repeated
  have newer := repeated.fresh
  simp [recorded, State.ledger, nonce, eq] at newer

/-- Even a second authorized meter cannot turn a repeated report into a successful no-op. -/
theorem replay_refused {w w' meter r} (h : (recordTelemetry meter r).run w = .ok ((), w'))
    (other : AccountId) (v : World Capacity.State) :
    (recordTelemetry other r).run w' ≠ .ok ((), v) := by
  obtain ⟨_, _, _, _, _, _, paid, rfl⟩ := (recordTelemetry_ok_iff ..).1 h
  intro repeated
  obtain ⟨_, _, again, _⟩ := (recordTelemetry_ok_iff ..).1 repeated
  exact no_repeat_meter (w := w) paid again

/-- One accepted report charges exactly its health-adjusted storage and egress, with the
unmodified governance policy retained for the next report. -/
theorem metered_fees {w w' meter r} (h : (recordTelemetry meter r).run w = .ok ((), w')) :
    ∃ row decl k f, Metered w meter r row decl ∧ row.cls = some k ∧
      fees w.fam.pin.schedule k r = some f ∧
      (w'.fam.ledger r.provider).accrued =
        (w.fam.ledger r.provider).accrued + (f.storage + f.egress) ∧
      (w'.fam.ledger r.provider).nonce = r.nonce ∧ w'.fam.cfg = w.fam.cfg := by
  obtain ⟨row, decl, m, k, x, hk, paid, rfl⟩ := (recordTelemetry_ok_iff ..).1 h
  obtain ⟨f, hf, l, hl, amount, _, _, _, _, _, _, nonce, _⟩ := settle_some paid
  obtain ⟨_, eq, _⟩ := accrue_some hl
  have hx : (recorded w.fam r x).ledger r.provider = x.1 := by simp [recorded, State.ledger]
  refine ⟨row, decl, k, f, m, hk, hf, ?_, ?_, rfl⟩
  · rw [hx, amount, eq, metering_ledger]; rfl
  · rw [hx, nonce, eq]

theorem metered_custody {w w' meter r} (h : (recordTelemetry meter r).run w = .ok ((), w'))
    {p : Nat} {c : Credit} (hc : w.fam.credit p = some c) :
    ∃ c', w'.fam.credit p = some c' ∧ c'.bonded + c'.slashed = c.bonded + c.slashed ∧
      c.slashed ≤ c'.slashed := by
  obtain ⟨_, _, _, k, x, _, paid, rfl⟩ := (recordTelemetry_ok_iff ..).1 h
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, _, _, settled, _⟩ := settle_some paid
  by_cases hp : p = r.provider
  · subst hp
    obtain ⟨c', h1, h2, h3⟩ := settled _ (by simp only [meteringState, Pin.upd_apply, hc]; rfl)
    exact ⟨c', by simp [recorded, h1], h2, h3⟩
  · refine ⟨c, ?_, rfl, Nat.le_refl _⟩
    cases hx : x.2 with
    | none => simp [recorded, hx, hc]
    | some c' => simp [recorded, hx, hp, hc]

theorem healthy_idle_no_strike (cfg : Config) (r : Report) (c : Credit)
    (pdp : r.pdpFailures ≤ cfg.maxPdp) (potr : r.potrBreaches ≤ cfg.maxPotr)
    (up : min cfg.uptimeFloor 10000 ≤ r.uptimeBps) (por : min cfg.porFloor 10000 ≤ r.porBps) :
    strike { cfg with utilFloor := 0 } r c = some { c with strikes := 0 } := by
  simp [strike, Config.underDelivered, Config.proofFailure, Nat.not_lt.mpr pdp,
    Nat.not_lt.mpr potr, Nat.not_lt.mpr up, Nat.not_lt.mpr por]

end Iroha.Isi.SorafsPin.Reliability
