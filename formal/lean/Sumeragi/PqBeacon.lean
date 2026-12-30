module
public import Std

/-! # Frozen cross-point beacon

One instance below concerns a single authenticated incumbent committee and one
frozen parent. The dealer bitmap and each receipt bitmap refer to the original
seat order. No choice of delivery order can add another seat.

The counting arguments assume a fixed fault set. The agreement argument allows
even a faulty dealer. It needs binding at each cell of one triangular table,
ordinary univariate interpolation, and closure under Lagrange linear
combinations. It does not assume the dealer generated a bivariate polynomial.

Signature verification, binding of the commitments, entropy, secrecy, consensus
on the parent, durable storage and message delivery are outside this model.
The availability result is conditional on release of the honest receipted rows.
-/

public section
namespace Sumeragi.PqBeacon

/-- Different positions denote different authenticated incumbent identities. -/
structure Committee where
  seats : List Nat
  distinct : seats.Nodup
  f : Nat
  geometry : seats.length = 3 * f + 1
  minimum : 4 ≤ seats.length
  limit : seats.length ≤ 31
  faulty : Nat → Bool
  faults : seats.countP faulty ≤ f

/-- Exact bitmap quorum. Indices outside the original roster carry no weight. -/
structure Quorum (c : Committee) where
  signed : Nat → Bool
  count : c.seats.countP signed = 2 * c.f + 1

variable {c : Committee}

def Quorum.members (q : Quorum c) := c.seats.filter q.signed

def Quorum.honest (q : Quorum c) :=
  c.seats.filter fun i => q.signed i && !c.faulty i

theorem Quorum.distinct (q : Quorum c) : q.members.Nodup :=
  List.filter_sublist.nodup c.distinct

theorem Quorum.exact (q : Quorum c) : q.members.length = 2 * c.f + 1 := by
  simpa only [members, List.countP_eq_length_filter] using q.count

private theorem countHonest (xs : List Nat) (signed faulty : Nat → Bool) :
    xs.countP signed ≤
      (xs.filter fun i => signed i && !faulty i).length + xs.countP faulty := by
  induction xs with
  | nil => simp
  | cons i tail ih =>
    cases hs : signed i <;> cases hf : faulty i <;> simp [hs, hf] at * <;> omega

/-- Enough incumbent identities remain to meet each quorum without any faulty vote. -/
theorem availableSeats (c : Committee) :
    2 * c.f + 1 ≤ (c.seats.filter fun i => !c.faulty i).length := by
  have bound := countHonest c.seats (fun _ => true) c.faulty
  simp only [List.countP_true, Bool.true_and] at bound
  have := c.geometry
  have := c.faults
  omega

/-- The verifier uses (n − 1) / 3 + 1 rows and n + 1 minus that many dealers.
The opening collector takes the ceiling of half the dealer count. -/
theorem thresholds (c : Committee) :
    (c.seats.length - 1) / 3 + 1 = c.f + 1 ∧
    c.seats.length + 1 - (c.f + 1) = 2 * c.f + 1 ∧
    (2 * c.f + 1 + 1) / 2 = c.f + 1 := by
  have := c.geometry
  omega

theorem bounds (c : Committee) : 1 ≤ c.f ∧ c.f + 1 ≤ 11 ∧ 2 * c.f + 1 ≤ 21 := by
  have := c.geometry
  have := c.minimum
  have := c.limit
  omega

/-- This applies independently to the frozen dealers and to each dealer's receipts. -/
theorem Quorum.honestCount (q : Quorum c) : c.f + 1 ≤ q.honest.length := by
  unfold honest
  have := countHonest c.seats q.signed c.faulty
  have := c.faults
  have := q.count
  omega

theorem Quorum.honestMember (q : Quorum c) {i : Nat} (hi : i ∈ q.honest) :
    i ∈ q.members ∧ c.faulty i = false := by
  simp only [honest, List.mem_filter, Bool.and_eq_true, Bool.not_eq_true'] at hi
  exact ⟨List.mem_filter.mpr ⟨hi.1, hi.2.1⟩, hi.2.2⟩

/-- An interpolation set can arrive in any order. The coordinates must be distinct. -/
structure Panel (c : Committee) where
  seats : List Nat
  distinct : seats.Nodup
  incumbent : seats ⊆ c.seats
  size : seats.length = c.f + 1

/-- Even a worst-case receipt set contains an entire honest interpolation panel. -/
def Quorum.honestPanel (q : Quorum c) : Panel c where
  seats := q.honest.take (c.f + 1)
  distinct := (List.take_sublist _ _).nodup (List.filter_sublist.nodup c.distinct)
  incumbent := by
    intro i hi
    exact (List.mem_filter.mp (List.mem_of_mem_take hi)).1
  size := List.length_take_of_le q.honestCount

/-- The algebraic interface for degree at most f over an evaluation field.
`combine` states closure under the fixed Lagrange weights at zero. It applies
to arbitrary low-degree rows, without any cross-point or signature premise. -/
structure Interpolation (c : Committee) (V : Type) where
  zero : V
  point : Nat → V
  nonzero : ∀ i ∈ c.seats, point i ≠ zero
  injective : ∀ i ∈ c.seats, ∀ j ∈ c.seats, point i = point j → i = j
  low : (V → V) → Prop
  interpolate : Panel c → (Nat → V) → V → V
  degree : ∀ s samples, low (interpolate s samples)
  fits : ∀ s samples, ∀ i ∈ s.seats, interpolate s samples (point i) = samples i
  unique : ∀ (s : Panel c) p q, low p → low q →
    (∀ i ∈ s.seats, p (point i) = q (point i)) → p = q
  combine : ∀ (s : Panel c) (rows : Nat → V → V), (∀ i ∈ s.seats, low (rows i)) →
    low (fun x => interpolate s (fun i => rows i x) zero)

variable {V : Type} {a : Interpolation c V}

/-- The predicate abstracts the successful opening of a committed cell.
Only one evaluation can open the given cell under the binding hypothesis. -/
structure Table (V : Type) where
  opens : Nat → Nat → V → Prop
  binding : ∀ i j x y, opens i j x → opens i j y → x = y

/-- Check every incumbent column of a row, including its diagonal cell.
Both orientations of a crossing open the same canonical triangular address. -/
def Checked (a : Interpolation c V) (t : Table V) (i : Nat) (row : V → V) : Prop :=
  a.low row ∧ ∀ j ∈ c.seats, t.opens (min i j) (max i j) (row (a.point j))

variable {t : Table V}

theorem crossing {i j : Nat} {r s : V → V} (hi : i ∈ c.seats) (hj : j ∈ c.seats)
    (hr : Checked a t i r) (hs : Checked a t j s) :
    r (a.point j) = s (a.point i) := by
  have other := hs.2 i hi
  rw [Nat.min_comm j i, Nat.max_comm j i] at other
  exact t.binding _ _ _ _ (hr.2 j hj) other

/-- Only rows at the panel positions are consumed by interpolation. -/
structure Opening (a : Interpolation c V) (t : Table V) where
  panel : Panel c
  rows : Nat → V → V
  checked : ∀ i ∈ panel.seats, Checked a t i (rows i)

/-- Interpolate across the selected rows, then evaluate the first coordinate at zero. -/
def Opening.slice (o : Opening a t) (x : V) : V :=
  a.interpolate o.panel (fun i => o.rows i x) a.zero

/-- The reconstructed value at the origin. -/
def Opening.value (o : Opening a t) : V := o.slice a.zero

/-- Every separately checked row agrees with the reconstructed slice at its seat.
The seat need not belong to the reconstructing panel. -/
theorem Opening.agrees (o : Opening a t) {j : Nat} {r : V → V}
    (hj : j ∈ c.seats) (hr : Checked a t j r) :
    o.slice (a.point j) = r a.zero := by
  have same : a.interpolate o.panel (fun i => o.rows i (a.point j)) = r := by
    apply a.unique o.panel _ _ (a.degree _ _) hr.1
    intro i hi
    rw [a.fits _ _ i hi]
    exact crossing (o.panel.incumbent hi) hj (o.checked i hi) hr
  exact congrFun same a.zero

/-- Agreement for arbitrary reconstruction panels, including disjoint ones.
Interpolation first identifies each column at the opposite panel's positions.
A second univariate uniqueness step identifies the entire slice. -/
theorem openingAgreement (left right : Opening a t) : left.value = right.value := by
  have low : a.low left.slice :=
    a.combine left.panel left.rows (fun i hi => (left.checked i hi).1)
  have same : left.slice = a.interpolate right.panel (fun i => right.rows i a.zero) := by
    apply a.unique right.panel _ _ low (a.degree _ _)
    intro j hj
    rw [a.fits _ _ j hj]
    exact left.agrees (right.panel.incumbent hj) (right.checked j hj)
  exact congrFun same a.zero

/-- Exactly one table and receipt bitmap per frozen dealer position. The functions'
values outside the dealer bitmap are never inputs to the output. The parent,
network, epoch, generation, slot and roster are fixed for the whole argument. -/
structure Frozen (c : Committee) (V : Type) where
  dealers : Quorum c
  table : Nat → Table V
  receipts : Nat → Quorum c

/-- `offer d t` authenticates dealer d's offer of the exact table t.
`receipt d i t` authenticates incumbent i's acknowledgment for that dealer
and table. Both predicates refer to the same designated attempt. -/
structure Authenticated (frozen : Frozen c V)
    (offer : Nat → Table V → Prop) (receipt : Nat → Nat → Table V → Prop) : Prop where
  dealer : ∀ d ∈ frozen.dealers.members, offer d (frozen.table d)
  signed : ∀ d ∈ frozen.dealers.members, ∀ i ∈ (frozen.receipts d).members,
    receipt d i (frozen.table d)

variable {frozen : Frozen c V}
  {offer : Nat → Table V → Prop} {receipt : Nat → Nat → Table V → Prop}

/-- There are at least f+1 distinct honest signed offers, hence at least one.
An honest offer alone does not establish secrecy or unpredictability. -/
theorem honestDealers (auth : Authenticated frozen offer receipt) :
    frozen.dealers.honest.Nodup ∧ c.f + 1 ≤ frozen.dealers.honest.length ∧
    (∀ d ∈ frozen.dealers.honest, offer d (frozen.table d) ∧ c.faulty d = false) ∧
    ∃ d ∈ frozen.dealers.members, offer d (frozen.table d) ∧ c.faulty d = false := by
  have count := frozen.dealers.honestCount
  obtain ⟨d, hd⟩ := List.exists_mem_of_length_pos (by omega : 0 < frozen.dealers.honest.length)
  have good := frozen.dealers.honestMember hd
  refine ⟨List.filter_sublist.nodup c.distinct, count, ?_, d, good.1, auth.dealer d good.1, good.2⟩
  intro i hi
  have member := frozen.dealers.honestMember hi
  exact ⟨auth.dealer i member.1, member.2⟩

/-- Each selected dealer, even a faulty one, has an independent honest receipt quorum
of at least f+1 seats. The honest subsets may differ across dealers. -/
theorem honestReceipts (auth : Authenticated frozen offer receipt) {d : Nat}
    (hd : d ∈ frozen.dealers.members) :
    (frozen.receipts d).honest.Nodup ∧ c.f + 1 ≤ (frozen.receipts d).honest.length ∧
    ∀ i ∈ (frozen.receipts d).honest, receipt d i (frozen.table d) ∧ c.faulty i = false := by
  refine ⟨List.filter_sublist.nodup c.distinct, (frozen.receipts d).honestCount, ?_⟩
  intro i hi
  obtain ⟨member, honest⟩ := (frozen.receipts d).honestMember hi
  exact ⟨auth.signed d hd i member, honest⟩

/-- A finite family of persistent eventual facts holds at a common finite time. -/
private theorem eventuallyAll (xs : List Nat) (ready : Nat → Nat → Prop)
    (eventual : ∀ i ∈ xs, ∃ start, ∀ time ≥ start, ready i time) :
    ∃ start, ∀ time ≥ start, ∀ i ∈ xs, ready i time := by
  induction xs with
  | nil => exact ⟨0, by simp⟩
  | cons x tail ih =>
    obtain ⟨tx, hx⟩ := eventual x (by simp)
    obtain ⟨ty, hy⟩ := ih (fun i hi => eventual i (List.mem_cons_of_mem _ hi))
    refine ⟨max tx ty, ?_⟩
    intro time later i hi
    rcases List.mem_cons.mp hi with rfl | rest
    · exact hx time (by omega)
    · exact hy time (by omega) i rest

/-- Conditional recovery after the parent is frozen. Each honest receipt requires
a checked stored row. Assume those original rows eventually arrive and remain
available. Then all dealers have simultaneous valid openings after a finite
time. The proof never needs another message from a faulty participant. -/
theorem eventualRecovery (auth : Authenticated frozen offer receipt)
    (a : Interpolation c V) (stored : Nat → Nat → V → V)
    (available : Nat → Nat → (V → V) → Nat → Prop)
    (custody : ∀ d ∈ frozen.dealers.members, ∀ i ∈ c.seats, c.faulty i = false →
      receipt d i (frozen.table d) → Checked a (frozen.table d) i (stored d i))
    (delivery : ∀ d ∈ frozen.dealers.members, ∀ i ∈ c.seats, c.faulty i = false →
      receipt d i (frozen.table d) → ∃ start, ∀ time ≥ start, available d i (stored d i) time) :
    ∃ start, ∀ time ≥ start, ∀ d ∈ frozen.dealers.members,
      ∃ opening : Opening a (frozen.table d), ∀ i ∈ opening.panel.seats,
        i ∈ (frozen.receipts d).members ∧ c.faulty i = false ∧
          available d i (opening.rows i) time := by
  apply eventuallyAll
  intro d hd
  let panel := (frozen.receipts d).honestPanel
  have holds : ∀ i ∈ panel.seats, receipt d i (frozen.table d) ∧ c.faulty i = false := by
    intro i hi
    exact (honestReceipts auth hd).2.2 i (List.mem_of_mem_take hi)
  have checked : ∀ i ∈ panel.seats, Checked a (frozen.table d) i (stored d i) := by
    intro i hi
    obtain ⟨signed, honest⟩ := holds i hi
    exact custody d hd i (panel.incumbent hi) honest signed
  have released : ∀ i ∈ panel.seats, ∃ start, ∀ time ≥ start, available d i (stored d i) time := by
    intro i hi
    obtain ⟨signed, honest⟩ := holds i hi
    exact delivery d hd i (panel.incumbent hi) honest signed
  obtain ⟨start, complete⟩ := eventuallyAll panel.seats
    (fun i time => available d i (stored d i) time) released
  refine ⟨start, fun time later => ⟨⟨panel, stored d, checked⟩, ?_⟩⟩
  intro i hi
  have member := (frozen.receipts d).honestMember (List.mem_of_mem_take hi)
  exact ⟨member.1, member.2, complete time later i hi⟩

/-- A complete output uses an independently checked opening for every frozen dealer. -/
def Reconstructed (a : Interpolation c V) (frozen : Frozen c V) (values : Nat → V) : Prop :=
  ∀ d ∈ frozen.dealers.members, ∃ opening : Opening a (frozen.table d), values d = opening.value

/-- The complete ordered vector agrees across valid reconstruction choices.
Any deterministic seed derivation on that vector and the same fixed context
therefore receives identical input. -/
theorem frozenAgreement {x y : Nat → V}
    (left : Reconstructed a frozen x) (right : Reconstructed a frozen y) :
    frozen.dealers.members.map x = frozen.dealers.members.map y := by
  apply List.map_congr_left
  intro d hd
  obtain ⟨first, hx⟩ := left d hd
  obtain ⟨second, hy⟩ := right d hd
  exact hx.trans ((openingAgreement first second).trans hy.symm)

end Sumeragi.PqBeacon
