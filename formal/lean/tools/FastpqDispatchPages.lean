import Init

/-! AArch64 PAGE21 followed by PAGEOFF12 for an unshifted ADD.
The PC names the ADRP instruction. The caller supplies the final symbol
address, including any addend. The pair must start with zero immediate
fields and use the same general-purpose register. A signed 21-bit page
displacement reaches pages from −2^20 through 2^20−1. The patch checks
address bounds but does not resolve symbols or establish code placement. -/
namespace Fastpq.Security.DispatchPages

private def upper (r d : Nat) : Nat :=
  0x90000000 + r + (d % 4) * 2^29 + (d / 4) * 32

private def lower (r off : Nat) : Nat := 0x91000000 + 33*r + off*1024

/-- Both code words fit, and the target page is in range of the first. -/
def InRange (pc dest : Nat) : Prop :=
  pc % 4 = 0 ∧ pc+8 ≤ 2^64 ∧ dest < 2^64 ∧
  pc/4096 ≤ dest/4096 + 2^20 ∧ dest/4096 < pc/4096 + 2^20

instance (pc dest : Nat) : Decidable (InRange pc dest) := by
  unfold InRange
  infer_instance

private def delta (pc dest : Nat) : Nat :=
  if pc/4096 ≤ dest/4096 then dest/4096 - pc/4096
  else (2^21 + dest/4096) - pc/4096

/-- Relocate ADRP Xr and ADD Xr, Xr, #0. Register 31 has distinct semantics. -/
def patch (pc dest reg adrp add : Nat) : Option (Nat × Nat) :=
  if InRange pc dest ∧ reg < 31 ∧ adrp = 0x90000000 + reg ∧ add = 0x91000000 + 33*reg
  then some (upper reg (delta pc dest), lower reg (dest % 4096))
  else none

/-- Join immhi (bits 23–5) and immlo (bits 30–29). -/
private def immediate (a : Nat) : Nat :=
  (a / 32 % 2^19) * 4 + (a / 2^29 % 4)

/-- Decode the opcodes and operands independently. Reject page underflow
and overflow in the natural-address model. -/
def decode (pc reg a b : Nat) : Option Nat :=
  if pc % 4 = 0 ∧ pc+8 ≤ 2^64 ∧ reg < 31 ∧
      a / 2^31 = 1 ∧ a / 2^24 % 32 = 16 ∧ a % 32 = reg ∧
      b / 2^22 = 0x244 ∧ b / 32 % 32 = reg ∧ b % 32 = reg then
    let d := immediate a
    let sum := pc/4096 + d
    let bias := if d < 2^20 then 0 else 2^21
    if bias ≤ sum ∧ sum-bias < 2^52 then
      some ((sum-bias)*4096 + (b/1024 % 4096))
    else none
  else none

private theorem digits {x n q r : Nat} (sum : x = r + n*q) (small : r < n) :
    x / n = q ∧ x % n = r := by
  rw [sum, Nat.add_mul_div_left _ _ (by omega), Nat.add_mul_mod_self_left,
    Nat.div_eq_of_lt small, Nat.mod_eq_of_lt small, Nat.zero_add]
  exact ⟨rfl,rfl⟩

private theorem high {r d : Nat} (reg : r < 31) (fit : d < 2^21) :
    upper r d / 2^31 = 1 ∧ upper r d / 2^24 % 32 = 16 ∧
    upper r d % 32 = r ∧ immediate (upper r d) = d := by
  let tag := 144 + 32*(d % 4)
  have ⟨q5,rd⟩ := digits (x := upper r d) (n := 32) (q := d/4 + 2^19*tag) (r := r)
    (by unfold upper tag; omega) (by omega)
  have ⟨_,immhi⟩ := digits q5 (by omega)
  have q24 : upper r d / 2^24 = tag := by unfold upper tag; omega
  have ⟨q29,opc⟩ := digits (x := tag) (n := 32) (q := 4 + d % 4) (r := 16)
    (by unfold tag; omega) (by decide)
  have ⟨_,immlo⟩ := digits (x := 4 + d % 4) (n := 4) (q := 1) (r := d % 4)
    (by omega) (by omega)
  refine ⟨by unfold upper; omega, q24 ▸ opc, rd, ?_⟩
  unfold immediate
  rw [immhi, show upper r d / 2^29 = upper r d / 2^24 / 32 from
    (Nat.div_div_eq_div_mul (upper r d) (2^24) 32).symm, q24, q29, immlo]
  omega

private theorem low {r off : Nat} (reg : r < 31) (fit : off < 4096) :
    lower r off / 2^22 = 0x244 ∧ lower r off / 32 % 32 = r ∧
    lower r off % 32 = r ∧ lower r off / 1024 % 4096 = off := by
  have ⟨q5,rd⟩ := digits (x := lower r off) (n := 32) (q := r + 32*(off + 4096*0x244))
    (r := r) (by unfold lower; omega) (by omega)
  have ⟨q10,rn⟩ := digits q5 (by omega)
  have ⟨_,imm⟩ := digits q10 fit
  refine ⟨by unfold lower; omega, rn, rd, ?_⟩
  rw [show lower r off / 1024 = lower r off / 32 / 32 from
    (Nat.div_div_eq_div_mul (lower r off) 32 32).symm]
  exact imm

private theorem signed {pc dest : Nat} (h : InRange pc dest) :
    delta pc dest < 2^21 ∧
    pc/4096 + delta pc dest = dest/4096 + (if delta pc dest < 2^20 then 0 else 2^21) := by
  unfold InRange at h
  unfold delta
  split <;> split <;> omega

theorem available {pc dest reg : Nat} (range : InRange pc dest) (rd : reg < 31) :
    ∃ a b, patch pc dest reg (0x90000000 + reg) (0x91000000 + 33*reg) = some (a,b) := by
  unfold patch
  simp only [range, rd, and_self, ↓reduceIte]
  exact ⟨_,_,rfl⟩

theorem correct {pc dest reg adrp add a b : Nat}
    (ok : patch pc dest reg adrp add = some (a,b)) :
    decode pc reg a b = some dest := by
  unfold patch at ok
  split at ok
  · rename_i args
    obtain ⟨range,rd,_,_⟩ := args
    obtain ⟨fit,shift⟩ := signed range
    obtain ⟨op,tag,ar,imm⟩ := high rd fit
    obtain ⟨code,rn,br,off⟩ := low (off := dest % 4096) rd (by omega)
    cases ok
    unfold decode
    simp only [range.1,range.2.1,rd,op,tag,ar,code,rn,br,imm,off,and_self,↓reduceIte]
    have width := range.2.2.1
    rw [shift, Nat.add_sub_cancel]
    have top : dest / 4096 < 2^52 := by omega
    have join : dest / 4096 * 4096 + dest % 4096 = dest := by omega
    simp only [Nat.le_add_left,top,and_self,↓reduceIte,join]
  · contradiction

#print axioms available
#print axioms correct

end Fastpq.Security.DispatchPages
