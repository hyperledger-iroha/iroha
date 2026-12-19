import Iroha.Isi.SorafsPin.PinTypes

/-!
# Automatic replication orders

The derived shape of a registry-issued order, provider placement against declared capacity and the
order a pin approval creates. Tables are iterated in key order, as `BTreeMap` does.
-/

namespace Iroha.Isi.SorafsPin.Pin
open Pricing

/-- `SORAFS_AUTO_REPLICATION_ORDER_INGEST_DEADLINE_SECS_V1`. -/
def ingestSecs : Nat := 86400

/-- `automatic_replication_slice_gib`. -/
def sliceGib (bytes : Nat) : Option Nat :=
  let g := bytes / gib + (if bytes % gib = 0 then 0 else 1)
  if g ≤ u64Max then some (max g 1) else none

/-- `validate_stored_pin_approval_history`. -/
def Pin.history (p : Pin) : Bool :=
  match p.status with
  | .pending => p.approved.isNone && p.envelope.isNone && p.reason.isNone
  | .approved e => p.approved == some e && decide (p.submitted ≤ e) &&
      decide (e < p.retention) && p.reason.isNone
  | .retired r => decide (p.submitted ≤ r) &&
      p.approved.all (fun e => decide (p.submitted ≤ e) && decide (e ≤ r) &&
        decide (e < p.retention)) &&
      (p.approved.isSome || p.envelope.isNone)

/-- Lifecycle pairs admitted by `validate_stored_automatic_replication_order`. -/
def lifecycleOk (p : Pin) (o : OrderStatus) : Bool :=
  match p.status, o with
  | .approved _, .cancelled _ => false
  | .pending, _ => false
  | .retired _, .pending => false
  | .retired r, .cancelled c => r == c
  | .retired r, .completed c => decide (c ≤ r) && decide (p.retention ≤ r)
  | .retired r, .expired e => decide (e ≤ r)
  | .approved _, _ => true

/-- `validate_stored_automatic_replication_order` for the pin stored under `d`. -/
def autoSound (d : Nat) (p : Pin) (id : OrderId) (o : Order) : Bool :=
  o.payloadOk && p.history && decide (o.issued + ingestSecs ≤ u64Max) &&
  (sliceGib p.bytes).any (fun g =>
    decide (o.assignments.length = p.replicas) && o.assignments.all (fun a => a.2 == g)) &&
  decide (id = autoId d) && o.manifest == d && o.cid == p.cid && !o.archive && o.revision == 1 &&
  p.approved == some o.issued && lifecycleOk p o.status && o.deadline == o.issued + ingestSecs &&
  decide (o.deadline < p.retention) && o.profile == p.profile && o.target == p.replicas

/-- `automatic_replication_profile_capacity_gib`; the outer option is a corrupt record. -/
def Capacity.profileGib (c : Capacity) (p : Pin) (issued deadline : Nat) : Option (Option Nat) :=
  if c.stored = false then none else
  match c.cls with
  | none => none
  | some k =>
    if issued < c.validFrom ∨ c.validUntil < deadline ∨ k ≠ p.cls then some none else
      some ((c.profiles.find? (fun x => x.1 == p.profile)).bind
        (fun x => if x.2 ≤ c.committed then some x.2 else none))

/-- Every automatic order is keyed by itself, references a stored pin and has the derived shape. -/
def autoOrdersOk (s : State) : Bool :=
  s.orders.all (fun e => !e.1.auto ||
    (s.pins.get e.2.manifest).any (fun p => autoSound e.2.manifest p e.1 e.2))

/-- The order occupies provider capacity. -/
def activeAuto (s : State) (e : OrderId × Order) : Bool :=
  e.1.auto && (match e.2.status with | .pending | .completed _ => true | _ => false) &&
    (s.pins.get e.2.manifest).any (fun p => p.status.label == .approved)

/-- GiB one order assigns to `(provider, profile)`. -/
def Order.allocated (o : Order) (provider profile : Nat) : Nat :=
  if o.profile = profile then ((o.assignments.filter (fun a => a.1 == provider)).map Prod.snd).sum
  else 0

/-- `active_automatic_allocations` for one provider and profile. -/
def allocated (s : State) (provider profile : Nat) : Nat :=
  ((s.orders.filter (activeAuto s)).map (fun e => e.2.allocated provider profile)).sum

/-- No checked allocation sum overflows `u64`. -/
def allocationsFit (s : State) : Bool :=
  (s.orders.filter (activeAuto s)).all (fun e => e.2.assignments.all (fun a =>
    decide (allocated s a.1 e.2.profile ≤ u64Max)))

def sortedCapacity (s : State) : List (Nat × Capacity) :=
  List.mergeSort s.capacity (fun a b => decide (a.1 ≤ b.1))

/-- One placement candidate: `none` aborts, `some false` skips, `some true` selects. -/
def candidate (s : State) (p : Pin) (issued slice : Nat) (e : Nat × Capacity) : Option Bool :=
  if e.2.provider ≠ e.1 then none else
  match s.owners e.1, s.completion e.1 with
  | some owner, some c =>
    if c.valid = false ∨ c.owner ≠ owner then some false else
    match e.2.profileGib p issued (issued + ingestSecs) with
    | none => none
    | some none => some false
    | some (some cap) =>
      if allocated s e.1 p.profile + slice ≤ u64Max then
        some (decide (allocated s e.1 p.profile + slice ≤ cap))
      else none
  | _, _ => some false

/-- Walk the declarations until enough providers are found. -/
def collect (s : State) (p : Pin) (issued slice : Nat) :
    Nat → List (Nat × Capacity) → Option (List Nat)
  | 0, _ => some []
  | _ + 1, [] => none
  | n + 1, e :: rest =>
    match candidate s p issued slice e with
    | none => none
    | some false => collect s p issued slice (n + 1) rest
    | some true => (collect s p issued slice n rest).map (e.1 :: ·)

/-- `select_auto_replication_providers`. -/
def select (s : State) (p : Pin) (issued : Nat) : Option (List Nat) :=
  if p.replicas = 0 then some [] else
  if u64Max < issued + ingestSecs then none else
  match sliceGib p.bytes with
  | none => none
  | some g =>
    if autoOrdersOk s && allocationsFit s then collect s p issued g p.replicas (sortedCapacity s)
    else none

/-- `build_auto_replication_order`; `digest` is the hash of its canonical payload and `encodes`
says the payload validates and encodes. -/
def buildOrder (d : Nat) (p : Pin) (a : AccountId) (issued digest : Nat) (encodes : Bool)
    (providers : List Nat) : Option Order :=
  match sliceGib p.bytes with
  | none => none
  | some g =>
    let o : Order := ⟨d, p.cid, false, a, issued, issued + ingestSecs, 1, p.profile, p.replicas,
      providers.map (fun x => (x, g)), encodes, digest, 0, .pending⟩
    if providers.length = p.replicas ∧ issued + ingestSecs ≤ u64Max ∧
        issued + ingestSecs < p.retention ∧ autoSound d p (autoId d) o = true then some o else none

/-- Slot vacancy, placement and construction, in the handler's order. -/
def autoOrder (s : State) (d : Nat) (p : Pin) (a : AccountId) (issued digest : Nat)
    (encodes : Bool) : Option Order :=
  match s.orders.get (autoId d) with
  | some _ => none
  | none => (select s p issued).bind (buildOrder d p a issued digest encodes)

theorem buildOrder_sound {d : Nat} {p : Pin} {a : AccountId} {issued digest : Nat} {e : Bool}
    {ps : List Nat} {o : Order} (h : buildOrder d p a issued digest e ps = some o) :
    autoSound d p (autoId d) o = true ∧ o.manifest = d ∧ o.status = .pending ∧ o.issuedBy = a ∧
      o.deadline < p.retention := by
  unfold buildOrder at h
  split at h
  · cases h
  · dsimp only at h
    split at h
    · rename_i hc
      cases h
      exact ⟨hc.2.2.2, rfl, rfl, rfl, hc.2.2.1⟩
    · cases h

theorem autoOrder_sound {s : State} {d : Nat} {p : Pin} {a : AccountId} {issued digest : Nat}
    {e : Bool} {o : Order} (h : autoOrder s d p a issued digest e = some o) :
    s.orders.get (autoId d) = none ∧ autoSound d p (autoId d) o = true ∧ o.manifest = d ∧
      o.status = .pending := by
  unfold autoOrder at h
  split at h
  · cases h
  · rename_i hn
    cases hs : select s p issued with
    | none => rw [hs] at h; cases h
    | some ps =>
      rw [hs] at h
      obtain ⟨h1, h2, h3, _, _⟩ := buildOrder_sound h
      exact ⟨hn, h1, h2, h3⟩

/-- A sound automatic order promises exactly the pin's replica count. -/
theorem autoSound_replicas {d : Nat} {p : Pin} {id : OrderId} {o : Order}
    (h : autoSound d p id o = true) : o.assignments.length = p.replicas ∧ o.target = p.replicas := by
  simp only [autoSound, Bool.and_eq_true, beq_iff_eq, Option.any_eq_true, decide_eq_true_eq] at h
  obtain ⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨_, _⟩, _⟩, ⟨g, _, hg⟩⟩, _⟩, _⟩, _⟩, _⟩, _⟩, _⟩, _⟩, _⟩, _⟩, _⟩, ht⟩ := h
  exact ⟨hg.1, ht⟩

end Iroha.Isi.SorafsPin.Pin
