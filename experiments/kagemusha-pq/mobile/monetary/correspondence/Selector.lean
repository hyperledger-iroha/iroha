import Money

/-!
One arithmetic selector for the five transitions. Debit is true on
Send and Redeem only. A recipient still authenticates the raw fee
inside the Send terms. The arithmetic ignores it for credit.
-/
namespace Monetary

def charge (debit : Bool) (amount fee : Nat) := debit.toNat * (2*amount+fee)

def total (debit : Bool) (old amount fee c : Nat) :=
  old + amount + c + 8589934590 - charge debit amount fee

/-- This is the canonical field residue of the affine subtraction. -/
def fieldTotal (debit : Bool) (old amount fee c : Nat) :=
  (old + amount + c + 8589934590 + P - charge debit amount fee) % P

theorem totalBounds (debit : Bool) {old amount fee c : Nat}
    (ho : old < R) (ha : amount < R) (hf : fee < R) (hc : c < 4) :
    charge debit amount fee ≤ old + amount + c + 8589934590 ∧
    total debit old amount fee c < 2^34 ∧
    fieldTotal debit old amount fee c = total debit old amount fee c ∧
    total debit old amount fee c / R < 4 := by
  cases debit <;> simp only [fieldTotal,total,charge,Bool.toNat_false,Bool.toNat_true,
    Nat.zero_mul,Nat.one_mul,R,P] at * <;> omega

def split (debit : Bool) (c e old amount fee post : Nat) : Prop :=
  let t := fieldTotal debit old amount fee c
  post = t % R ∧ e = t / R

/-- Splitting the 34-bit residue is exactly the original row predicate
    with the debit or credit lane selected and the other lane zero. -/
theorem rowIff (debit : Bool) {c e old amount fee post : Nat}
    (hc : c < 4) (he : e < 4) (ho : old < R) (ha : amount < R)
    (hf : fee < R) (hb : post < R) :
    split debit c e old amount fee post ↔
    Row c e old (if debit then 0 else amount) post
      (if debit then amount else 0) (if debit then fee else 0) := by
  have t := totalBounds debit ho ha hf hc
  simp only [split,t.2.2.1]
  have h0 : 0 < R := by decide
  cases debit
  · simp only [Bool.false_eq_true,if_false,noWrap hc he ho ha hb h0 h0]
    simp only [lhs,rhs,total,charge,Bool.toNat_false,Nat.zero_mul,R] at *
    omega
  · simp only [if_true,noWrap hc he ho h0 hb ha hf]
    simp only [lhs,rhs,total,charge,Bool.toNat_true,Nat.one_mul,R] at *
    omega

/-- Simulates the forward split at every limb, including final carry. -/
def Trace : Nat → Bool → Nat → Nat → Nat → Nat → Nat → Nat → Prop
  | 0, _, c, e, _, _, _, _ => c = e
  | n+1, debit, c, e, old, amount, fee, post =>
    ∃ t, split debit c t (old%R) (amount%R) (fee%R) (post%R) ∧
      Trace n debit t e (old/R) (amount/R) (fee/R) (post/R)

theorem traceIff (n : Nat) (debit : Bool) (c e old amount fee post : Nat) (hc : c < 4) :
    Trace n debit c e old amount fee post ↔
    Rows n c e old (if debit then 0 else amount) post
      (if debit then amount else 0) (if debit then fee else 0) := by
  induction n generalizing c old amount fee post with
  | zero => simp only [Trace,Rows]
  | succ n ih =>
    rw [Trace,Rows]
    have eqn (t : Nat) (ht : t < 4) := rowIff debit hc ht (digit old)
      (digit amount) (digit fee) (digit post)
    constructor
    · rintro ⟨t,first,rest⟩
      have ht : t < 4 := by
        have bound := totalBounds debit (digit old) (digit amount) (digit fee) hc
        rw [first.2,bound.2.2.1]
        exact bound.2.2.2
      have h := (eqn t ht).mp first
      have k := (ih t (old/R) (amount/R) (fee/R) (post/R) ht).mp rest
      exact ⟨t,ht,by cases debit <;> simpa using h,by cases debit <;> simpa using k⟩
    · rintro ⟨t,ht,first,rest⟩
      refine ⟨t,(eqn t ht).mpr ?_,(ih _ _ _ _ _ ht).mpr ?_⟩
      · cases debit <;> simpa using first
      · cases debit <;> simpa using rest

theorem selected (debit : Bool) (old amount fee post : Word) :
    Trace 4 debit 2 2 old.val amount.val fee.val post.val ↔
    if debit then old.val = post.val + amount.val + fee.val
    else old.val + amount.val = post.val := by
  rw [traceIff 4 debit _ _ _ _ _ _ (by decide)]
  let zero : Word := ⟨0,by decide⟩
  cases debit
  · simpa [balanced,zero] using iff_sum old amount post zero zero
  · simpa [balanced,zero] using iff_sum old zero post amount fee

#print axioms totalBounds
#print axioms rowIff
#print axioms traceIff
#print axioms selected
end Monetary
