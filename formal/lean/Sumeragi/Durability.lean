import Sumeragi.Signer

/-!
# Persist-before-send and crash projection (§7.4, O2)

The ordered lists are a proof history for one key at one height. The driver stores the
latest record, whose relevant fields summarize this history. A durable write can cover
several superseded records. Volatile lock acquisitions and reservations can disappear
on a crash. Old signatures may be duplicated or included in certificates out of order.

`authenticated e` represents a successful original signing of that exact message or
an authenticated retained signature. Only a release makes a signature visible to other
nodes. Authentication, atomic storage and the R2 eligibility check are interfaces.
-/
namespace Sumeragi.Durability
open Signer

/-- Ghost history of covered records, outstanding writes, and observable signed effects.
After loss, the covered history is evidence about the past, unavailable for signing. -/
structure State where
  durable : List Event := []
  pending : List Event := []
  visible : List (Nat × Event) := []
  active : Bool := true

def State.reservations (s : State) := s.durable ++ s.pending

private def message : Event → Prop
  | .prepare .. | .commit .. | .timeout .. => True
  | _ => False

/-- One admissible transition. `release` covers a signature appearing either as an
individual message or in an aggregate. Repeated releases name the same original slot. -/
inductive Step (authenticated : Event → Prop) : State → State → Prop where
  | reserve (s e) (active : s.active = true)
      (allowed : Allowed (s.reservations.foldl update {}) e) :
      Step authenticated s {s with pending := s.pending ++ [e]}
  | persist (s : State) (written rest : List Event) (ordered : s.pending = written ++ rest) :
      Step authenticated s {s with durable := s.durable ++ written, pending := rest}
  | release (s i e) (active : s.active = true) (isMessage : message e)
      (signed : authenticated e) (covered : s.durable[i]? = some e) :
      Step authenticated s {s with visible := (i, e) :: s.visible}
  | intactRestart (s) : Step authenticated s {s with pending := []}
  | lostRecord (s) : Step authenticated s {s with pending := [], active := false}

/-- Finite prefixes allow any number of failures, retries and repeats. -/
inductive Reachable (authenticated : Event → Prop) : State → Prop where
  | initial : Reachable authenticated {}
  | next : Reachable authenticated s → Step authenticated s s' → Reachable authenticated s'

private def Legal (r : Record) : List Event → Prop
  | [] => True
  | e :: es => Allowed r e ∧ Legal (update r e) es

private theorem legalAppend (s : Record) (xs ys : List Event) :
    Legal s (xs ++ ys) ↔ Legal s xs ∧ Legal (xs.foldl update s) ys := by
  induction xs generalizing s with
  | nil => simp [Legal]
  | cons e es ih => simp [Legal, ih, and_assoc]

private def Covered (s : State) (auth : Event → Prop) :=
  ∀ i e, (i, e) ∈ s.visible → s.durable[i]? = some e ∧ auth e ∧ message e

private theorem invariant {auth s} (reached : Reachable auth s) :
    Legal {} s.reservations ∧ Covered s auth := by
  induction reached with
  | initial => simp [State.reservations, Legal, Covered]
  | @next s _ _ step ih =>
    obtain ⟨legal, visible⟩ := ih
    cases step with
    | reserve e active allowed =>
      constructor
      · change Legal {} (s.durable ++ (s.pending ++ [e]))
        rw [← List.append_assoc, legalAppend]
        exact ⟨legal, allowed, trivial⟩
      · exact visible
    | persist written rest ordered =>
      constructor
      · simpa [State.reservations, ordered, List.append_assoc] using legal
      · intro i e member
        obtain ⟨old, signed, isMsg⟩ := visible i e member
        have inBounds := List.getElem?_eq_some_iff.mp old
        exact ⟨(List.getElem?_append_left inBounds.1).trans old, signed, isMsg⟩
    | release i e active isMsg signed covered =>
      refine ⟨legal, ?_⟩
      intro j x mem
      rcases List.mem_cons.mp mem with eq | old
      · cases eq
        exact ⟨covered, signed, isMsg⟩
      · exact visible j x old
    | intactRestart | lostRecord =>
      exact ⟨by simpa [State.reservations] using (legalAppend {} s.durable s.pending).mp legal |>.1,
        visible⟩

/-- Keep the durable lock path and only the signature slots that became visible.
An unsigned reservation which survived restart still constrains the real signer. -/
private def selected (visible : Nat → Bool) (i : Nat) (e : Event) : Event :=
  match e with
  | .learn .. => e
  | _ => if visible i then e else .idle

private def projection (visible : Nat → Bool) (i : Nat) : List Event → List Event
  | [] => []
  | e :: es => selected visible i e :: projection visible (i+1) es

private def Weaker (a b : Record) :=
  a.lock = b.lock ∧ a.prepareFloor ≤ b.prepareFloor ∧ a.voteFloor ≤ b.voteFloor

private theorem maskStep {a b : Record} (weak : Weaker a b) (visible : Nat → Bool) (i)
    (e : Event) (ok : Allowed b e) : Allowed a (selected visible i e) ∧
      Weaker (update a (selected visible i e)) (update b e) := by
  obtain ⟨lock, prep, fence⟩ := weak
  cases e <;> cases h : visible i <;>
    simp [selected, h, Allowed, update, Weaker, lock] at ok ⊢
  all_goals first
    | (split <;> simp [lock, prep, fence])
    | omega
    | exact ⟨prep, fence⟩
    | exact ⟨⟨Nat.le_trans fence ok.1, ok.2⟩, prep, fence⟩
    | exact ⟨⟨Nat.le_trans fence ok.1, ok.2⟩, prep, by omega⟩

private theorem maskLegal {a b : Record} (weak : Weaker a b) (visible : Nat → Bool) (i)
    {es : List Event} (ok : Legal b es) : Legal a (projection visible i es) := by
  induction es generalizing i a b with
  | nil => trivial
  | cons e es ih =>
    obtain ⟨now, next⟩ := maskStep weak visible i e ok.1
    exact ⟨now, ih next (i+1) ok.2⟩

private def stream (es : List Event) (i : Nat) := es[i]?.getD .idle

private theorem beforeStream (es : List Event) (i : Nat) :
    before (stream es) i = (es.take i).foldl update {} := by
  induction i with
  | zero => simp [before]
  | succ i ih =>
    rw [before, ih, List.take_add_one, List.foldl_append]
    cases h : es[i]? <;> simp [stream, h, update]

private theorem slotAllowed (es : List Event) (r : Record) (ok : Legal r es) (i : Nat) :
    Allowed ((es.take i).foldl update r) (stream es i) := by
  induction es generalizing r i with
  | nil => simp [stream, Allowed]
  | cons e es ih =>
    cases i with
    | zero => exact ok.1
    | succ i => exact ih (update r e) ok.2 i

/-- Executable checker of the same S2–S4 guards used by the durable-record model. -/
def checkSigningPrefix (r : Record) : List Event → Bool
  | [] => true
  | e :: tail =>
      letI : Decidable (Allowed r e) := by cases e <;> unfold Allowed <;> infer_instance
      decide (Allowed r e) && checkSigningPrefix (update r e) tail

private theorem legalOfChecked (r : Record) (es : List Event)
    (ok : checkSigningPrefix r es = true) : Legal r es := by
  induction es generalizing r with
  | nil => trivial
  | cons e es ih =>
    simp only [checkSigningPrefix, Bool.and_eq_true, decide_eq_true_eq] at ok
    exact ⟨ok.1, ih _ ok.2⟩

/-- An accepted finite history satisfies the signing invariant at every index,
including all idle indices following the last observed event. -/
theorem checkedPrefixFollows (es : List Event) (ok : checkSigningPrefix {} es = true) :
    Follows (fun i => es[i]?.getD .idle) := by
  intro i
  change Allowed (before (stream es) i) (stream es i)
  rw [beforeStream]
  exact slotAllowed es {} (legalOfChecked {} es ok) i

private def wasReleased (s : State) (i : Nat) := s.visible.any (fun pair => pair.1 == i)

/-- Padded stream for the fixed-height safety proof. Each published signature retains
its original index across retransmission, record coalescing, and crashes. -/
def State.history (s : State) : Nat → Event :=
  stream (projection (wasReleased s) 0 s.durable)

/-- Every finite prefix of the crash/persistence transition system supplies the signer
obligation of `HonestRules` to the agreement proof, even after losing volatile locks. -/
theorem historyFollows {auth s} (reached : Reachable auth s) : Follows s.history := by
  obtain ⟨all, _⟩ := invariant reached
  have written := ((legalAppend {} s.durable s.pending).mp all).1
  have masked := maskLegal (a := {}) ⟨rfl, Nat.le_refl _, Nat.le_refl _⟩ (wasReleased s) 0 written
  intro i
  unfold State.history
  rw [beforeStream]
  exact slotAllowed _ _ masked i

private theorem projectedSlot (xs : List Event) (vis : Nat → Bool) (start i : Nat) {e : Event}
    (he : xs[i]? = some e) (marked : vis (start+i) = true) :
    (projection vis start xs)[i]? = some e := by
  induction xs generalizing i start with
  | nil => simp at he
  | cons a rest ih =>
    cases i with
    | zero =>
      simp at he
      subst e
      simp at marked
      cases a <;> simp [projection, selected, marked]
    | succ i =>
      apply ih (start+1) i he
      simpa [Nat.add_assoc, Nat.add_comm, Nat.add_left_comm] using marked

/-- Every externally visible signature, including a share observed through a certificate,
has an authenticated source at that exact original index of the safety history. -/
theorem visibleHasSource {auth s} (reached : Reachable auth s) {i e} (mem : (i, e) ∈ s.visible) :
    s.history i = e ∧ auth e := by
  obtain ⟨covered, signed, _⟩ := (invariant reached).2 i e mem
  have marked : wasReleased s i = true := List.any_eq_true.mpr ⟨(i,e), mem, by simp⟩
  have slot := projectedSlot s.durable (wasReleased s) 0 i covered (by simpa using marked)
  exact ⟨by simp [State.history, stream, slot], signed⟩

/-- At a previously signed height, loss of the record triggers abstention. Intact
restarts and persistence callbacks cannot re-enable the key or expose a new vote. -/
theorem abstentionPreserved {auth s s'} (step : Step auth s s') (lost : s.active = false) :
    s'.active = false ∧ s'.visible = s.visible := by
  cases step <;> simp_all

end Sumeragi.Durability
