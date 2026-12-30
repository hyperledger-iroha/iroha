import Sumeragi.SigningRefinement

/-! The MS2 comparison in Core::try_prepare and its durable reservation update.
Each attempt is at one signing key, epoch and height. The byte-level theorem supplies an injective
encoding of the two 32-byte Rust values. A refused signer call can leave a reservation for a
later retry. Original publication and storage acknowledgments are modeled separately
in Sumeragi.Durability. -/
namespace Sumeragi.PrepareReservation

structure Vote where
  view : UInt64
  value : Value
  deriving DecidableEq, Repr

/-- Typed operations of the Rust closure comparing a previous reservation with
the candidate. The same tree supplies its source and its interpretation. -/
inductive Comparison where
  | newer | sameView | differentBlock | differentResult
  | either (left right : Comparison)
  | both (left right : Comparison)
  deriving Repr

def Comparison.eval (previous candidate : Vote) : Comparison → Bool
  | .newer => decide (candidate.view.toNat < previous.view.toNat)
  | .sameView => previous.view.toNat == candidate.view.toNat
  | .differentBlock => previous.value.blockHash != candidate.value.blockHash
  | .differentResult => previous.value.result != candidate.value.result
  | .either l r => l.eval previous candidate || r.eval previous candidate
  | .both l r => l.eval previous candidate && r.eval previous candidate

private def Comparison.source (nested : Bool) : Comparison → String
  | .newer => "reserved.view > view"
  | .sameView => "reserved.view == view"
  | .differentBlock => "reserved.block_hash != bh"
  | .differentResult => "reserved.result != result"
  | .either l r => wrap (l.source true ++ " || " ++ r.source true)
  | .both l r => wrap (l.source true ++ " && " ++ r.source true)
where wrap (s : String) := if nested then "(" ++ s ++ ")" else s

def conflict := Comparison.either .newer (.both .sameView (.either .differentBlock .differentResult))

/-- Exact top-level return in the Rust method, including its mutation switch. -/
def guardRust := "if self.safety.as_ref().and_then(|r| r.prepare).is_some_and(|reserved| {" ++
  conflict.source false ++ "}) && !cfg!(sumeragi_mutation = \"MS2\") { return; }"

private inductive Digest where | block | result

private def Digest.read (v : Value) : Digest → Nat
  | .block => v.blockHash
  | .result => v.result

private def Digest.localName : Digest → String
  | .block => "bh"
  | .result => "result"

private def blockSource := Digest.block
private def resultSource := Digest.result

/-- Bind the stored view and its two digests to the same candidate used by the guard. -/
def stored (v : Vote) : Vote :=
  ⟨v.view, ⟨blockSource.read v.value, resultSource.read v.value⟩⟩

private theorem stored_eq (v : Vote) : stored v = v := rfl

/-- The cache invalidation test in the same reservation assignment. -/
private inductive ViewComparison where | different | equal

private def ViewComparison.eval (old next : UInt64) : ViewComparison → Bool
  | .different => old != next
  | .equal => old == next

private def ViewComparison.rust : ViewComparison → String
  | .different => "!="
  | .equal => "=="

private def clearOn := ViewComparison.different

/-- The source retains a cached signature only when the preceding view exists and
the cache invalidation test is false. -/
def nextCache (previous : Option Vote) (candidate : Vote) (cached : Option α) : Option α :=
  if previous.all (fun old => clearOn.eval old.view candidate.view) then none else cached

/-- Rust's stored assignment is compared in the same method as the guard.
The comparison and subsequent cast share the same three local variables. -/
def storeRust := "#[cfg(not(sumeragi_mutation = \"MS27\"))] if let Some(record) = self.safety.as_mut() {
  if record.prepare.is_none_or(|previous| previous.view " ++ clearOn.rust ++ " view) { record.prepare_signature = None; }
  record.prepare = Some(RecordedVote { view, block_hash: " ++ blockSource.localName ++ ", " ++
    (if resultSource.localName == "result" then "result" else "result: " ++ resultSource.localName) ++ ", }); }"

def permits (previous : Option Vote) (candidate : Vote) : Bool :=
  !previous.any (fun old => conflict.eval old candidate)

/-- A later reservation advances the view, or retries precisely the same signed fields. -/
def Compatible (a b : Vote) : Prop :=
  a.view.toNat < b.view.toNat ∨ (a.view.toNat = b.view.toNat ∧ a.value = b.value)

theorem permits_iff (old candidate : Vote) :
    permits (some old) candidate = true ↔ Compatible old candidate := by
  obtain ⟨a, ⟨ah, ar⟩⟩ := old
  obtain ⟨b, ⟨bh, br⟩⟩ := candidate
  simp [permits, conflict, Comparison.eval, Compatible]
  omega

/-- Every signature surviving a successful reservation remains bound to exactly
its original view, hash and execution result. The signer relation is abstract
and may describe software keys or a signing service. -/
theorem survivingSignature {old : Option Vote} {candidate : Vote} {cached : Option α}
    (signed : α → Vote → Prop)
    (bound : ∀ sig, cached = some sig → ∃ prior, old = some prior ∧ signed sig prior)
    (admitted : permits old candidate = true) {sig}
    (survives : nextCache old candidate cached = some sig) : signed sig (stored candidate) := by
  cases old with
  | none => simp [nextCache] at survives
  | some prior =>
    by_cases eq : prior.view = candidate.view
    · obtain ⟨other, sameOld, issued⟩ := bound sig (by simpa [nextCache, clearOn, ViewComparison.eval, eq] using survives)
      have : prior = other := Option.some.inj sameOld
      subst other
      obtain later | ⟨_, value⟩ := (permits_iff prior candidate).mp admitted
      · simp [eq] at later
      · have same : prior = candidate := by cases prior; cases candidate; simp_all
        simpa [stored_eq, same] using issued
    · simp [nextCache, clearOn, ViewComparison.eval, eq] at survives

theorem Compatible.trans {a b c : Vote} (ab : Compatible a b) (bc : Compatible b c) :
    Compatible a c := by
  rcases ab with ab | ⟨ab, first⟩ <;> rcases bc with bc | ⟨bc, second⟩
  · exact Or.inl (by omega)
  · exact Or.inl (by omega)
  · exact Or.inl (by omega)
  · exact Or.inr ⟨ab.trans bc, first.trans second⟩

/-- Reservations that reached the assignment, in order. The input can omit any
attempt stopped by a separate gate. Refusals by this guard retain the old value. -/
def granted (previous : Option Vote) : List Vote → List Vote
  | [] => []
  | v :: rest =>
    if permits previous v then v :: granted (some (stored v)) rest else granted previous rest

theorem ordered (previous : Option Vote) (attempts : List Vote) :
    (granted previous attempts).Pairwise Compatible ∧
    ∀ a, previous = some a → ∀ b ∈ granted previous attempts, Compatible a b := by
  induction attempts generalizing previous with
  | nil => simp [granted]
  | cons v rest ih =>
    by_cases ok : permits previous v = true
    · simp only [granted, ok, if_true, stored_eq, List.pairwise_cons, List.mem_cons]
      obtain ⟨pairwise, after⟩ := ih (some v)
      refine ⟨⟨after v rfl, pairwise⟩, ?_⟩
      rintro a rfl b (rfl | member)
      · exact (permits_iff a b).mp ok
      · exact ((permits_iff a v).mp ok).trans (after v rfl b member)
    · simpa [granted, ok] using ih previous

private theorem pairwiseAgreement {votes : List Vote} (sorted : votes.Pairwise Compatible)
    {a b : Vote} (ha : a ∈ votes) (hb : b ∈ votes) (same : a.view = b.view) : a.value = b.value := by
  have values {x y : Vote} (cmp : Compatible x y) (eq : x.view = y.view) : x.value = y.value := by
    rcases cmp with lt | pair
    · simp [eq] at lt
    · exact pair.2
  induction votes with
  | nil => simp at ha
  | cons v rest ih =>
    obtain ⟨head, tail⟩ := List.pairwise_cons.mp sorted
    rcases List.mem_cons.mp ha with rfl | haTail
    · rcases List.mem_cons.mp hb with rfl | hbTail
      · rfl
      · exact values (head _ hbTail) same
    · rcases List.mem_cons.mp hb with rfl | hbTail
      · exact (values (head _ haTail) same.symm).symm
      · exact ih tail haTail hbTail

/-- After arbitrarily many failed calls, retries and later views, any two
granted attempts in the same view authenticate the same block and result. -/
theorem noEquivocation {previous attempts a b} (ha : a ∈ granted previous attempts)
    (hb : b ∈ granted previous attempts) (same : a.view = b.view) : a.value = b.value :=
  pairwiseAgreement (ordered previous attempts).1 ha hb same

/-- Injectively represent the 32 bytes compared by Rust's derived `Hash32::eq`.
The byte order is local to this mathematical embedding. -/
private def encodeDigest : List UInt8 → Nat
  | [] => 0
  | b :: bs => b.toNat + 256 * encodeDigest bs

private theorem sameBytes {xs ys : List UInt8} (size : xs.length = ys.length)
    (eq : encodeDigest xs = encodeDigest ys) : xs = ys := by
  induction xs generalizing ys with
  | nil => simpa using size.symm
  | cons x tail ih =>
    cases ys with
    | nil => simp at size
    | cons y rest =>
      simp only [encodeDigest] at eq
      have xb : x.toNat < 256 := x.toNat_lt
      have yb : y.toNat < 256 := y.toNat_lt
      have head : x = y := UInt8.toNat_inj.mp (by omega)
      have suffix := ih (by simpa using size) (by omega)
      simp [head, suffix]

/-- View and the two complete 32-byte comparisons of the Rust vote. -/
structure ByteVote where
  view : UInt64
  blockHash : Vector UInt8 32
  result : Vector UInt8 32

def ByteVote.vote (v : ByteVote) : Vote :=
  ⟨v.view, ⟨encodeDigest v.blockHash.toList, encodeDigest v.result.toList⟩⟩

/-- No two granted attempts in one view can differ in any byte of either digest. -/
theorem sameViewBytes {previous attempts} {a b : ByteVote} (ha : a.vote ∈ granted previous attempts)
    (hb : b.vote ∈ granted previous attempts) (same : a.view = b.view) :
    a.blockHash = b.blockHash ∧ a.result = b.result := by
  have agree := noEquivocation ha hb same
  exact ⟨Vector.toList_inj.mp (sameBytes (by simp) (congrArg Value.blockHash agree)),
    Vector.toList_inj.mp (sameBytes (by simp) (congrArg Value.result agree))⟩

/-- A permitted reservation is either an exact retry, or the original Prepare
meets the formal signer's view floors once the timeout fence also admits it. -/
theorem retryOrOriginal (old : Option Vote) (timeout : Option Nat) (v : Vote)
    (admitted : permits old v = true) (fence : Signer.rank timeout ≤ v.view.toNat) :
    old = some v ∨ Signer.Allowed
      ⟨none, Signer.rank (old.map (fun a => a.view.toNat)), Signer.rank timeout⟩
      (.prepare v.view.toNat v.value) := by
  cases old with
  | none => exact Or.inr ⟨Nat.zero_le _, fence⟩
  | some a =>
    rcases (permits_iff a v).mp admitted with newer | ⟨view, value⟩
    · exact Or.inr ⟨Nat.succ_le_of_lt newer, fence⟩
    · left
      obtain ⟨av, ax⟩ := a
      obtain ⟨vv, vx⟩ := v
      have : av = vv := UInt64.toNat_inj.mp view
      simp_all

/-- Compose the two production decisions on one intact restored record. The
durable Prepare view supplies the model's Prepare floor even at u64::MAX. -/
theorem recoveredPrepare (r : SigningRefinement.Views) (old : Option Vote) (v : Vote)
    (recorded : r.prepare = old.map fun a => a.view.toFin)
    (fence : SigningRefinement.voteFenced (SigningRefinement.timeoutView r) v.view.toNat = false)
    (admitted : permits old v = true) :
    old = some v ∨ Signer.Allowed
      ⟨none, Signer.rank (r.prepare.map Fin.val), Signer.rank (r.timeout.map Fin.val)⟩
      (.prepare v.view.toNat v.value) := by
  have floor := (SigningRefinement.voteFence_iff_floor r v.view.toFin).mp fence
  rw [recorded, Option.map_map]
  exact retryOrOriginal old (r.timeout.map Fin.val) v admitted floor

/-- A failed first signing call can be retried even at the last view. Changing
either signed field there is refused and leaves the reservation available. -/
example :
    let last : Vote := ⟨0xffffffffffffffff, ⟨7, 11⟩⟩
    let otherBlock : Vote := ⟨last.view, ⟨8, 11⟩⟩
    let otherResult : Vote := ⟨last.view, ⟨7, 12⟩⟩
    granted none [last, otherBlock, otherResult, last] = [last, last] ∧
    nextCache (some last) last (some 3) = some 3 := by decide

end Sumeragi.PrepareReservation
