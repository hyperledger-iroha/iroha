import Kotodama.TraceBudget

/-!
# One direct payment under a finite retry budget

Use DirectBudget's single pending payment, its ledger assumptions and the finite
dispatch semantics of TraceBudget. Each slot is one observation, possibly idle.
Use the exact signed input, block allowance, authority and instruction record
charges and fixed-scale fee policy of that attempt. An abandoned empty
attempt can represent an idle slot.
The fee asset and payment asset coincide. Require full pre-state capacity for
both principal and the next signed fee limit, without borrowing incoming funds.
This conservative affordability check leaves queue custody to the caller.

Authorization, input identity, authenticated ordered observations, submission
and certified inclusion, nonmonetary resources, translation to the measured
events, application verdicts and availability of durable output must be
justified independently.
No claim here proves those premises, Rust execution, consensus, or elapsed time.
-/
namespace Kotodama.PaymentWindow

open Kotodama.DirectBudget Kotodama.TraceBudget

/-- One direct invocation. Block work is the room after prior transactions
and the authority record. Only that record is outside the signed work cap.
Requests are the ordered instruction-level controller charges at application.
A refusal terminates that sequence even if a later request would fit. -/
structure Slot where
  signed : Nat
  blockWork : Nat
  limit : Nat
  events : List Event
  authority : Nat
  requests : List Nat

def budget (s : Slot) := min s.signed s.blockWork

/-- Admitted writes stay in the meter even if later business rolls back.
A request denotes a new record only, excluding already registered records. -/
structure Reservations where
  admitted : List Nat
  denied : Option Nat
  deriving DecidableEq, Repr

/-- Start with the completed VM work. Add a write only after checking both
the signed cap and remaining block capacity. -/
def reserveWrites (signed room used : Nat) : List Nat → Reservations
  | [] => ⟨[], none⟩
  | cost :: rest =>
      if used + cost ≤ signed ∧ used + cost ≤ room then
        let later := reserveWrites signed room (used + cost) rest
        ⟨cost :: later.admitted, later.denied⟩
      else ⟨[], some cost⟩

variable {signed room used : Nat}

/-- Every returned prefix fits both the signed and block caps. -/
theorem reservation_bound (requests : List Nat) (fits : used ≤ min signed room) :
    used + (reserveWrites signed room used requests).admitted.sum ≤ min signed room := by
  induction requests generalizing used with
  | nil => simpa [reserveWrites]
  | cons cost rest ih =>
    rw [reserveWrites]
    split
    · simp only [List.sum_cons, ← Nat.add_assoc]
      exact ih (by omega)
    · simpa

/-- A funded prefix is retained in order. The next request sees every
earlier admitted cost exactly once. -/
theorem reservation_prefix (paid suffix : List Nat)
    (fits : used + paid.sum ≤ min signed room) :
    let later := reserveWrites signed room (used + paid.sum) suffix
    reserveWrites signed room used (paid ++ suffix) =
      ⟨paid ++ later.admitted, later.denied⟩ := by
  induction paid generalizing used with
  | nil => simp
  | cons cost rest ih =>
    simp only [List.sum_cons, ← Nat.add_assoc] at fits ⊢
    rw [List.cons_append, reserveWrites, if_pos (by omega), ih (by omega)]
    rfl

theorem reservation_complete (requests : List Nat) (fits : used ≤ min signed room) :
    (reserveWrites signed room used requests).denied = none ↔
      used + requests.sum ≤ min signed room := by
  induction requests generalizing used with
  | nil => simp [reserveWrites, fits]
  | cons cost rest ih =>
    rw [reserveWrites]
    split
    · simp only [List.sum_cons, ← Nat.add_assoc]
      exact ih (by omega)
    · simp
      omega

/-- If the prefix fits and the next request fails either cap, keep only
the prefix. No cost or outcome depends on the tail after this refusal. -/
theorem reservation_denied (paid suffix : List Nat) (cost : Nat)
    (fits : used + paid.sum ≤ min signed room)
    (short : signed < used + paid.sum + cost ∨ room < used + paid.sum + cost) :
    reserveWrites signed room used (paid ++ cost :: suffix) = ⟨paid, some cost⟩ := by
  rw [reservation_prefix paid _ fits]
  simp [reserveWrites, show ¬ (used + paid.sum + cost ≤ signed ∧
    used + paid.sum + cost ≤ room) by omega]

def reservations (a : Attempt) (s : Slot) :=
  reserveWrites s.signed s.blockWork (a.effective - a.vm.balance) s.requests

/-- Correspondence with the literal VM result, first-use and instruction
record costs and a separately supplied application verdict. Rejection can
also have a different cause after an affordable prefix. -/
structure Measured (a : Attempt) (s : Slot) : Prop where
  effective : a.effective = budget s
  covered : amount a.tariff (s.signed + s.authority) ≤ s.limit
  observed :
    (trace (budget s) s.events (budget s) = some a.vm ∧ a.aligned) ∨
    (trace (budget s) s.events (budget s) = none ∧ a.abandoned = true ∧
      a.application = .skipped)
  records : a.recordGas = s.authority + (reservations a s).admitted.sum
  skipped : a.application = .skipped → s.requests = []
  refusal : (reservations a s).denied ≠ none → a.application = .rejected

variable {a : Attempt} {s : Slot}

theorem skipped_records (m : Measured a s) (skip : a.application = .skipped) :
    s.requests = [] ∧ a.recordGas = s.authority := by
  have empty := m.skipped skip
  exact ⟨empty, by simpa [reservations, empty, reserveWrites] using m.records⟩

/-- A denied request, including one after an admitted prefix, forces a
rejected application. No successful path can publish that prefix. -/
theorem denied_application (m : Measured a s)
    (short : budget s < a.effective - a.vm.balance + s.requests.sum) :
    a.application = .rejected := by
  apply m.refusal
  intro ok
  have fits : a.effective - a.vm.balance ≤ min s.signed s.blockWork := by
    rw [m.effective]
    exact Nat.sub_le _ _
  exact Nat.not_lt_of_ge ((reservation_complete s.requests fits).mp ok) short

/-- The successful reservations consume room left by the VM. Its return
balance is literal, even when the application takes the entire remainder. -/
theorem admitted_bound (m : Measured a s) :
    (reservations a s).admitted.sum ≤ a.vm.balance := by
  have fits : a.effective - a.vm.balance ≤ min s.signed s.blockWork := by
    rw [m.effective]
    exact Nat.sub_le _ _
  have cap := reservation_bound s.requests fits
  have effective := m.effective
  unfold budget at effective
  unfold reservations
  omega

/-- Price the first-use record outside the signed limit and each admitted
instruction record inside it, on success and on a funded rollback. -/
theorem reservation_refund (m : Measured a s)
    (ran : trace (budget s) s.events (budget s) = some a.vm) :
    let work := a.effective - a.vm.balance
    amount a.tariff (work + a.recordGas) +
      a.tariff.gasRate * (s.signed - budget s + (a.vm.balance - (reservations a s).admitted.sum)) =
        amount a.tariff (s.signed + s.authority) := by
  have left := (trace_bound ran).1
  have fit := admitted_bound m
  have total := m.records
  have effective := m.effective
  have signed : budget s ≤ s.signed := Nat.min_le_left ..
  dsimp only [amount]
  rw [Nat.add_assoc, ← Nat.mul_add]
  congr 2
  omega

/-- The dispatch projection alone suffices when there was no deterministic
rejection during application. A local refusal publishes no row. -/
theorem projection (m : Measured a s) (normal : a.application ≠ .rejected) :
    publish a.tariff a.recordGas (budget s) s.events a.abandoned a.fits a.tail = a.row := by
  unfold Attempt.row publish
  rw [m.effective]
  rcases m.observed with ⟨ok, aligned⟩ | ⟨stop, abandoned, skipped⟩
  · rw [ok]
    cases verdict : a.application <;> cases vm : a.vm.outcome <;>
      simp [Attempt.aligned, project, verdict, vm] at normal aligned ⊢
    simp [aligned]
  · cases vm : a.vm.outcome <;> simp [stop, project, abandoned, skipped]

/-- Charge completed work on a funded trap or failed application. Local
stops, uncharged errors and output overflow burn zero. -/
def rejectedBurn (a : Attempt) : Nat :=
  if a.abandoned = false ∧ a.tail = .funded ∧
      ((a.vm.outcome = .trap ∧ a.application = .skipped) ∨
       (a.vm.outcome = .success ∧ a.application = .rejected)) then
    amount a.tariff (a.effective - a.vm.balance + a.recordGas)
  else 0

theorem rejected_exact (failed : a.committed = false) :
    a.fee = (rejectedBurn a : Int) := by
  rcases a with ⟨rate, gas, recordGas, ⟨left, outcome⟩, application, abandoned, fits, tail⟩
  cases outcome <;> cases application <;>
    simp [Attempt.fee, Attempt.committed, Attempt.row, project, applied, rejectedBurn] at failed ⊢
  all_goals
    cases abandoned <;> cases fits <;> cases tail <;> simp [rejected] at failed ⊢
  all_goals split <;> simp_all <;> omega

/-- A rejected application follows a literal successful VM trace. Reuse
the completed debit, including the controller once. Rejection settlement
may charge that amount or discard it, but never moves principal. -/
theorem artifact_rejection (m : Measured a s) (failure : a.application = .rejected) :
    let work := a.effective - a.vm.balance
    let price := amount a.tariff (work + a.recordGas)
    trace (budget s) s.events (budget s) = some a.vm ∧ a.vm.outcome = .success ∧
    a.committed = false ∧
    a.row = (if a.abandoned then none else rejected a.tariff work a.recordGas a.tail) ∧
    a.fee = ((if a.abandoned = false ∧ a.tail = .funded then price else 0 : Nat) : Int) ∧
    price + a.tariff.gasRate * (s.signed - budget s +
      (a.vm.balance - (reservations a s).admitted.sum)) = amount a.tariff (s.signed + s.authority) := by
  rcases m.observed with ⟨ran, aligned⟩ | ⟨_, _, impossible⟩
  · have ok : a.vm.outcome = .success := by simpa [Attempt.aligned, failure] using aligned
    have row : a.row = (if a.abandoned then none else
        rejected a.tariff (a.effective - a.vm.balance) a.recordGas a.tail) := by
      simp [Attempt.row, failure, ok]
    have failed : a.committed = false := by
      rw [Attempt.committed, row]
      simp only [rejected]
      repeat' split
      all_goals rfl
    refine ⟨ran, ok, failed, row, ?_, ?_⟩
    · simp [rejected_exact failed, rejectedBurn, failure, ok]
    · exact reservation_refund m ran
  · simp [failure] at impossible

/-- Recover the exact retained prefix from the two caps. A denial after
the VM returned does not undo previously reserved controller charges.
Neither the refused increment nor a suffix contributes to the fee basis. -/
theorem denied_prefix (m : Measured a s) (paid suffix : List Nat) (cost : Nat)
    (order : s.requests = paid ++ cost :: suffix)
    (fits : a.effective - a.vm.balance + paid.sum ≤ budget s)
    (short : s.signed < a.effective - a.vm.balance + paid.sum + cost ∨
      s.blockWork < a.effective - a.vm.balance + paid.sum + cost) :
    let work := a.effective - a.vm.balance
    let records := s.authority + paid.sum
    let price := amount a.tariff (work + records)
    a.vm.outcome = .success ∧ a.application = .rejected ∧ a.committed = false ∧
    a.recordGas = records ∧
    a.row = (if a.abandoned then none else rejected a.tariff work records a.tail) ∧
    a.fee = ((if a.abandoned = false ∧ a.tail = .funded then price else 0 : Nat) : Int) ∧
    price + a.tariff.gasRate * (s.signed - budget s + (a.vm.balance - paid.sum)) =
      amount a.tariff (s.signed + s.authority) := by
  have denial : reservations a s = ⟨paid, some cost⟩ := by
    unfold reservations
    rw [order]
    exact reservation_denied _ _ _ fits short
  have failure := m.refusal (by simp [denial])
  have total : a.recordGas = s.authority + paid.sum := by
    simpa [denial] using m.records
  obtain ⟨_, vm, failed, row, charge, refund⟩ := artifact_rejection m failure
  rw [denial] at refund
  rw [total] at row charge refund
  exact ⟨vm, failure, failed, total, row, charge, refund⟩

/-- Accepted application implies that every requested reservation fit.
When the business output survives, the row includes all of them. -/
theorem accepted_receipt (m : Measured a s) (accepted : a.application = .accepted)
    (kept : a.abandoned = false) (fits : a.fits = true) :
    let work := a.effective - a.vm.balance
    let records := s.authority + s.requests.sum
    work + s.requests.sum ≤ budget s ∧
    a.row = some (applied a.tariff (work + records)) ∧
    amount a.tariff (work + records) +
      a.tariff.gasRate * (s.signed - budget s + (a.vm.balance - s.requests.sum)) =
      amount a.tariff (s.signed + s.authority) := by
  have cap : a.effective - a.vm.balance + s.requests.sum ≤ budget s := by
    apply Nat.le_of_not_lt
    intro short
    have denied := denied_application m short
    simp [accepted] at denied
  have all : reservations a s = ⟨s.requests, none⟩ := by
    simpa [reserveWrites, reservations] using reservation_prefix s.requests [] cap
  have total : a.recordGas = s.authority + s.requests.sum := by simpa [all] using m.records
  rcases m.observed with ⟨ran, aligned⟩ | ⟨_, _, skip⟩
  · have success : a.vm.outcome = .success := by simpa [Attempt.aligned, accepted] using aligned
    refine ⟨cap, ?_, ?_⟩
    · simp [Attempt.row, project, success, accepted, kept, fits, total]
    · simpa [total, all] using reservation_refund m ran
  · simp [accepted] at skip

/-- Reconcile both application rejection and ordinary dispatch rows to
the original signed ceiling. -/
theorem charge_bound (m : Measured a s) :
    0 ≤ a.fee ∧ a.fee ≤ (s.limit : Int) := by
  have cap := m.covered
  by_cases failure : a.application = .rejected
  · obtain ⟨_, _, _, _, charge, refund⟩ := artifact_rejection m failure
    rw [charge]
    split <;> omega
  unfold Attempt.fee
  cases found : a.row with
  | none => simp
  | some row =>
    have published := (projection m failure).trans found
    unfold publish at published
    rcases m.observed with ⟨ran, _⟩ | ⟨stop, _⟩
    · rw [ran] at published
      have account := accounts a.tariff a.recordGas (budget s) a.vm
        a.abandoned a.fits a.tail row published
      simp only [Option.map_some, Option.getD_some]
      rcases account.2 with free | ⟨_, _, value, _⟩
      · simp [free.2]
      · have refund := reservation_refund m ran
        rw [← m.effective] at value
        rw [value]
        dsimp only at refund
        omega
    · simp [stop] at published

def prior (h : History) : Nat → Nat
  | 0 => 0
  | t+1 => prior h t + rejectedBurn (h.attempt t)

/-- Separate sponsorship needs a different ledger with a vault. For the
destination payer the principal cannot pre-fund admission of its own payment. -/
def Funds (h : History) (payer : Payer) (q : Int) (t reserve : Nat) : Prop :=
  payer ≠ .separate ∧
  q + (if payer = .source then (reserve : Int) else 0) ≤ h.source t ∧
  (if payer = .destination then (reserve : Int) else 0) ≤ h.destination t

variable {r : Liveness.Trace} {h : History} {payer : Payer} {q : Int}
  {book : List (Obligation × Certificate)} {t w : Nat}

/-- No productive commit can be hidden in the prefix of a pending payment. -/
theorem pending_prefix (checked : Liveness.Checked book)
    (refines : Liveness.Refinement book r) (link : Linked r h payer q)
    (pending : 0 < r.rank t) :
    Liveness.spent r t = 0 ∧ burns h t = (prior h t : Int) := by
  induction t with
  | zero => simp [Liveness.spent, burns, prior]
  | succ t ih =>
    have inv := pending_or_paid checked refines link (t+1)
    have empty : Liveness.spent r (t+1) = 0 := by omega
    have step := empty
    rw [Liveness.spent] at step
    have before := pending_or_paid checked refines link t
    have active : 0 < r.rank t := by omega
    have failed : (h.attempt t).committed = false := by
      apply Classical.byContradiction
      intro bad
      have driver := (link.driver t).mp (by simpa using bad)
      rw [if_pos ⟨driver, active⟩] at step
      omega
    exact ⟨empty, by simp [burns, prior, (ih active).2, rejected_exact failed]⟩

/-- The exact initial funding threshold for this pending slot. The worst
case bound below will remove dependence on the actual earlier burns. -/
theorem funds_iff (checked : Liveness.Checked book)
    (refines : Liveness.Refinement book r) (link : Linked r h payer q)
    (pending : 0 < r.rank t) (limit : Nat) :
    Funds h payer q t limit ↔ Funds h payer q 0 (prior h t + limit) := by
  obtain ⟨zero, total⟩ := pending_prefix checked refines link pending
  have ledger := balances link t
  cases payer <;> simp [Settled, zero, total, Funds] at ledger ⊢ <;> omega

/-- Per-event nonmonetary premises for the selected slot. Each SCALL can
depend on the balance after its five-unit entry. Its healthy callback
returns an actual cost within the affordable reservation. -/
def Path : List Event → Nat → Prop
  | [], _ => True
  | .abandon :: _, _ => False
  | .debit n trap :: es, v => n ≤ v ∧ trap = false ∧ Path es (v - n)
  | .scall f :: es, v =>
    5 ≤ v ∧ ∃ quote actual, quote ≤ v - 5 ∧ actual ≤ quote ∧
      f (v - 5) = ⟨false, .active, false, some (.ok quote), some (.ok actual), false⟩ ∧
      Path es (v - 5 - actual)

theorem run_path (es : List Event) (cap v : Nat) (inside : v ≤ cap)
    (valid : cap ≤ NativeGas.ceiling) (path : Path es v) :
    ∃ rest, trace cap es v = some ⟨rest, .success⟩ := by
  induction es generalizing v with
  | nil => exact ⟨v, rfl⟩
  | cons e es ih =>
    cases e with
    | abandon => exact False.elim path
    | debit n trap =>
      obtain ⟨fits, rfl, tail⟩ := path
      simpa [trace, step, Nat.not_lt.mpr fits] using ih (v - n) (by omega) tail
    | scall f =>
      obtain ⟨entry, quote, actual, fits, paid, clean, tail⟩ := path
      have ran : step cap v (.scall f) = some ⟨v - 5 - actual, .success⟩ := by
        simp only [step, Nat.not_lt.mpr entry, ↓reduceIte, clean, invoke]
        rw [Dispatch.end_to_end false (by omega) valid fits paid]
        rfl
      simpa [trace, ran] using ih (v - 5 - actual) (by omega) tail

/-- The application premise alone permits a VM trap. Use the debit and
callback path to prove a successful return, then exclude rejection of its
artifacts and require durable publication. -/
theorem published (m : Measured a s) (valid : budget s ≤ NativeGas.ceiling)
    (path : Path s.events (budget s)) (normal : a.application ≠ .rejected)
    (kept : a.abandoned = false) (fits : a.fits = true) :
    a.committed = true := by
  have ran := run_path _ _ _ (Nat.le_refl _) valid path
  obtain ⟨row, found, paid⟩ :=
    (business_iff a.tariff a.recordGas (budget s) s.events a.abandoned a.fits a.tail).2
      ⟨kept, fits, ran⟩
  rw [projection m normal] at found
  simp [Attempt.committed, found, paid]

variable {slots : Nat → Slot} {certified : Nat → Slot → Prop} {available : Nat → Prop}

/-- If the payment is still pending and affordable throughout the finite
window, there is a submitted, certified opportunity with the other required
resources. The two predicates are external. Certification must refer to
this precise signed input and slot. A finalized block height alone is insufficient.
The remaining premises connect that opportunity to the source-ready event
sequence, successful application if reached and output reservation.
No VM success, target rank or driver commitment is stipulated. -/
structure Service (r : Liveness.Trace) (h : History) (payer : Payer) (q : Int)
    (slots : Nat → Slot) (w : Nat) (certified : Nat → Slot → Prop)
    (available : Nat → Prop) : Prop where
  select : (∀ i < w, 0 < r.rank i) →
    (∀ i < w, Funds h payer q i (slots i).limit) →
    ∃ i < w, r.submitted i ∧ certified i (slots i) ∧ available i
  includeInput : ∀ i < w, r.submitted i → certified i (slots i) → r.included i
  resources : ∀ i < w, r.included i → available i →
    Funds h payer q i (slots i).limit → r.resources i
  execute : ∀ i < w, r.included i → r.resources i → r.ready i →
    budget (slots i) ≤ NativeGas.ceiling ∧ Path (slots i).events (budget (slots i)) ∧
    (h.attempt i).application ≠ .rejected ∧
    (h.attempt i).abandoned = false ∧ (h.attempt i).fits = true

/-- Exact funding requirements on pending prefixes can be checked from
the opening balances and observed rejection costs. This alone does not
forecast future burn. -/
def Covered (r : Liveness.Trace) (h : History) (payer : Payer) (q : Int)
    (slots : Nat → Slot) (w : Nat) : Prop :=
  ∀ i < w, 0 < r.rank i → Funds h payer q 0 (prior h i + (slots i).limit)

/-- Any upper bounds fixed before retrying, including varying tariffs,
work limits, signed byte lengths and controller eligibility. -/
def envelope (limits : Nat → Nat) : Nat → Nat
  | 0 => 0
  | n+1 => envelope limits n + limits n

variable {limits : Nat → Nat}

theorem envelope_mono {i j : Nat} (le : i ≤ j) :
    envelope limits i ≤ envelope limits j := by
  induction le with
  | refl => exact Nat.le_refl _
  | step _ ih => rw [envelope]; omega

/-- Sum of actual fees is bounded on every prefix, even after payment. -/
theorem prefix_bound (measure : ∀ i < w, Measured (h.attempt i) (slots i))
    (bounded : ∀ i < w, (slots i).limit ≤ limits i) (le : t ≤ w) :
    0 ≤ burns h t ∧ burns h t ≤ (envelope limits t : Int) := by
  induction t with
  | zero => simp [burns, envelope]
  | succ t ih =>
    have := ih (by omega)
    have fee := charge_bound (measure t le)
    have cap := bounded t le
    rw [burns, envelope]
    omega

/-- A finite ex ante envelope suffices, even if every prior attempt
consumed its entire fee limit. No future fee or balance is an input to
the choice of the envelope in this application. -/
theorem prefunded (checked : Liveness.Checked book)
    (refines : Liveness.Refinement book r) (link : Linked r h payer q)
    (measure : ∀ i < w, Measured (h.attempt i) (slots i))
    (bounded : ∀ i < w, (slots i).limit ≤ limits i)
    (initial : Funds h payer q 0 (envelope limits w)) :
    Covered r h payer q slots w := by
  intro i before active
  have actual := (pending_prefix checked refines link active).2
  have used := (prefix_bound measure bounded (Nat.le_of_lt before)).2
  have cap := bounded i before
  have whole := envelope_mono (limits := limits) (i := i + 1) (j := w) before
  rw [envelope] at whole
  cases payer <;> simp [Funds] at initial ⊢ <;> omega

theorem reaches_driver (checked : Liveness.Checked book)
    (refines : Liveness.Refinement book r) (link : Linked r h payer q)
    (measure : ∀ i < w, Measured (h.attempt i) (slots i))
    (cover : Covered r h payer q slots w)
    (service : Service r h payer q slots w certified available) :
    ∃ i < w, r.outcome i = .driverCommit := by
  apply Classical.byContradiction
  intro never
  have pending (i : Nat) (before : i < w) : 0 < r.rank i := by
    induction i with
    | zero => rw [link.pending]; decide
    | succ i ih =>
      have no : r.outcome i ≠ .driverCommit := fun paid => never ⟨i, by omega, paid⟩
      have same : r.rank (i+1) = r.rank i := by
        by_cases other : r.outcome i = .otherCommit
        · exact link.other i other
        · exact refines.rollback i no other
      rw [same]
      exact ih (by omega)
  have funded (i : Nat) (before : i < w) : Funds h payer q i (slots i).limit :=
    (funds_iff checked refines link (pending i before) _).2 (cover i before (pending i before))
  obtain ⟨i, before, sent, cert, availableNow⟩ := service.select pending funded
  have incl := service.includeInput i before sent cert
  have ready := Liveness.verified checked (refines.returns i (pending i before))
  have resources := service.resources i before incl availableNow (funded i before)
  obtain ⟨valid, path, normal, kept, fits⟩ := service.execute i before incl resources ready
  have paid := published (measure i before) valid path normal kept fits
  exact never ⟨i, before, (link.driver i).mp paid⟩

/-- The exact commit observation, its complete fee accounting and permanent
single principal movement. Later failed attempts may still charge. -/
def Delivered (r : Liveness.Trace) (h : History) (payer : Payer) (q : Int)
    (slots : Nat → Slot) (w : Nat) : Prop :=
  ∃ k < w, r.outcome k = .driverCommit ∧
    Funds h payer q k (slots k).limit ∧
    burns h (k+1) = (prior h k : Int) + (h.attempt k).fee ∧
    burns h (k+1) ≤ ((prior h k + (slots k).limit : Nat) : Int) ∧
    ∀ t ≥ k+1, r.rank t = 0 ∧ Liveness.spent r t = 1 ∧
      r.outcome t ≠ .driverCommit ∧ Settled h payer q t

theorem deliver (checked : Liveness.Checked book)
    (refines : Liveness.Refinement book r) (link : Linked r h payer q)
    (measure : ∀ i < w, Measured (h.attempt i) (slots i))
    (cover : Covered r h payer q slots w)
    (service : Service r h payer q slots w certified available) :
    Delivered r h payer q slots w := by
  obtain ⟨k, before, paid⟩ := reaches_driver checked refines link measure cover service
  have active := link.guard k paid
  have funds := (funds_iff checked refines link active _).2 (cover k before active)
  have priorCost := (pending_prefix checked refines link active).2
  have exactCost : burns h (k+1) = (prior h k : Int) + (h.attempt k).fee := by
    rw [burns, priorCost]
  have cap := (charge_bound (measure k before)).2
  refine ⟨k, before, paid, funds, exactCost, by omega, ?_⟩
  intro t later
  have positive : 0 < Liveness.spent r t := by
    induction later with
    | refl => rw [Liveness.spent, if_pos ⟨paid, active⟩]; omega
    | step _ ih => rw [Liveness.spent]; omega
  have inv := pending_or_paid checked refines link t
  have bound := Liveness.verified checked (refines.bound t)
  have one : Liveness.spent r t = 1 := by omega
  refine ⟨by omega, one, fun again => ?_, ?_⟩
  · have := link.guard t again
    omega
  · simpa [one] using balances link t

/-- A finite schedule of signed upper bounds and a single opening balance
check replace recurring monetary service. At every observation through the
deadline both physical balances remain nonnegative. No later funding claim
follows from a finite envelope. -/
theorem payment_window (checked : Liveness.Checked book)
    (refines : Liveness.Refinement book r) (link : Linked r h payer q)
    (measure : ∀ i < w, Measured (h.attempt i) (slots i))
    (bounded : ∀ i < w, (slots i).limit ≤ limits i)
    (initial : Funds h payer q 0 (envelope limits w))
    (service : Service r h payer q slots w certified available) :
    Delivered r h payer q slots w ∧
      ∀ t ≤ w, 0 ≤ h.source t ∧ 0 ≤ h.destination t ∧
        0 ≤ burns h t ∧ burns h t ≤ (envelope limits t : Int) := by
  have cover := prefunded checked refines link measure bounded initial
  refine ⟨deliver checked refines link measure cover service, ?_⟩
  intro t le
  have fee := prefix_bound measure bounded le
  have whole := envelope_mono (limits := limits) le
  have ledger := balances link t
  have inv := pending_or_paid checked refines link t
  have lower := Liveness.verified checked (refines.bound t)
  have pos := link.positive
  have principal : Liveness.spent r t = 0 ∨ Liveness.spent r t = 1 := by omega
  rcases principal with zero | one
  · cases payer <;> simp [Settled, Funds, zero] at ledger initial ⊢ <;> omega
  · cases payer <;> simp [Settled, Funds, one] at ledger initial ⊢ <;> omega

end Kotodama.PaymentWindow
