import Fastpq.Security.PaymentOrigin

/-! Kernel checks for the block membership cut, input ordering, timestamps
and authority sequence transitions on the ordinary transfer path. -/

namespace Fastpq.Security.PaymentOrigin.Tests
open TransactionAuth (sequence)
set_option maxRecDepth 8192
set_option maxHeartbeats 1200000

def a : SourceAdmission.Hash := Vector.replicate 32 1
def b : SourceAdmission.Hash := Vector.replicate 32 3
def c : SourceAdmission.Hash := Vector.replicate 32 5

/-- The tip owns a. The history map also contains an entry from a
newer publication outside the reader's cut. -/
def index : Index := ⟨some ⟨4,[a]⟩,[(b,2),(c,5)]⟩

example : membership index false a = some 4 := by decide
example : membership index true a = none := by decide
example : membership index false b = some 2 := by decide
example : membership index false c = none := by decide
example : membership ⟨none,[(b,2)]⟩ false b = none := by decide

-- The candidate can replace height 4 or append height 5.
example : earlier index 4 a = false := by decide
example : earlier index 5 a = true := by decide
example : earlier index 4 b = true := by decide
example : earlier index 5 c = false := by decide

-- Input identities are checked across the whole list, including non-neighbors.
example : distinct [a,b,c] = true := by decide
example : distinct [a,b,c,a] = false := by decide
example : prior 800 (.ordinary [] [] 799) = true := by decide
example : prior 800 (.ordinary [] [] 800) = false := by decide
example : prior 800 (.reveal b [] 801) = false := by decide

-- Optional stale values leave the old row unchanged. A new sequence
-- may start at zero, and the maximum value cannot be incremented.
example : sequence false (some 7) (some 6) = some none := by decide
example : sequence true (some 7) (some 7) = none := by decide
example : sequence true none (some 0) = some (some 0) := by decide
example : sequence true (some 7) (some 8) = some (some 8) := by decide
example : sequence true (some 18446744073709551615) (some 0) = none := by decide
example : latest (some 7) (some 6) = some 7 := by decide
example : latest (some 7) (some 8) = some 8 := by decide
example : latest (some 7) none = some 7 := by decide

end Fastpq.Security.PaymentOrigin.Tests
