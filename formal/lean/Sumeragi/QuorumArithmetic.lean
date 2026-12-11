import Sumeragi.ArithmeticPrograms
import Sumeragi.Safety

/-! All-input agreement between the compiled committee thresholds and the quorum
used for Sumeragi safety. Both unsigned subtraction configurations evaluate to
defined results even for zero and the largest representable committee length. -/

namespace Sumeragi.QuorumArithmetic
open ArithmeticIR ArithmeticPrograms

theorem faultThreshold (n : Nat) (fits : n < 2^64) :
    fault_threshold.eval [n] = some ((n - 1) / 3) := by
  have upper : (n - 1) / 3 < 6148914691236517205 := by omega
  simp [fault_threshold, Expr.eval, fits, upper]

/-- Overflow-checked LLVM subtraction carries `nuw`; the proof establishes
its side condition for every representable input, including zero. -/
theorem quorumChecked (n : Nat) (fits : n < 2^64) :
    quorum.eval [n] = some (n - (n - 1) / 3) := by
  have safe : (n - 1) / 3 ≤ n := by omega
  simp [quorum, Expr.eval, fits, safe]

/-- The ordinary modular subtraction also gives exactly the natural threshold. -/
theorem quorumUnchecked (n : Nat) (fits : n < 2^64) :
    quorum_unchecked.eval [n] = some (n - (n - 1) / 3) := by
  have safe : (n - 1) / 3 ≤ n := by omega
  simp [quorum_unchecked, Expr.eval, fits, safe]

theorem thresholds (c : Committee) (fits : c.members.length < 2^64) :
    fault_threshold.eval [c.members.length] = some c.f ∧
    quorum.eval [c.members.length] = some c.q ∧
    quorum_unchecked.eval [c.members.length] = some c.q :=
  ⟨faultThreshold _ fits, quorumChecked _ fits, quorumUnchecked _ fits⟩

private def ofCompiledCount (c : Committee) (fits : c.members.length < 2^64)
    (bitmap : Nat → Bool) (count : quorum.eval [c.members.length] = some (c.members.countP bitmap)) :
    Quorum c :=
  ⟨bitmap, Option.some.inj (count.symm.trans (thresholds c fits).2.1)⟩

/-- Two bitmaps whose counts equal Rust's compiled `quorum` share an honest
signer under the exact same fault bound used in the protocol safety proof. -/
theorem honestIntersection (c : Committee) (fits : c.members.length < 2^64)
    (a b : Nat → Bool)
    (ha : quorum.eval [c.members.length] = some (c.members.countP a))
    (hb : quorum.eval [c.members.length] = some (c.members.countP b)) :
    ∃ p ∈ c.members, a p = true ∧ b p = true ∧ c.Honest p := by
  obtain ⟨p, inLeft, inRight, honest⟩ :=
    (ofCompiledCount c fits a ha).honestIntersection (ofCompiledCount c fits b hb)
  exact ⟨p, inLeft.1, inLeft.2, inRight.2, honest⟩

/-- Original shares for a bitmap of precisely the compiled size establish a
certificate for their signed event in the fixed-context safety history. -/
theorem certificate {c : Committee} {history : History c} {e : Event}
    (fits : c.members.length < 2^64) (bitmap : Nat → Bool)
    (count : quorum.eval [c.members.length] = some (c.members.countP bitmap))
    (signed : ∀ p ∈ c.members, bitmap p = true → ∃ t, history.events p t = e) :
    Certified history e :=
  ⟨ofCompiledCount c fits bitmap count, fun p hp => signed p hp.1 hp.2⟩

/-- Under the protocol signing rules, two actual-sized Commit bitmaps with
authenticated original votes agree on both commitments, even in different views. -/
theorem commitAgreement {c : Committee} {history : History c} (rules : HonestRules history)
    (fits : c.members.length < 2^64) (a b : Nat → Bool) {v w : Nat} {x y : Value}
    (ha : quorum.eval [c.members.length] = some (c.members.countP a))
    (hb : quorum.eval [c.members.length] = some (c.members.countP b))
    (va : ∀ p ∈ c.members, a p = true → ∃ t, history.events p t = .commit v x)
    (vb : ∀ p ∈ c.members, b p = true → ∃ t, history.events p t = .commit w y) : x = y :=
  agreement rules (certificate fits a ha va) (certificate fits b hb vb)

end Sumeragi.QuorumArithmetic
