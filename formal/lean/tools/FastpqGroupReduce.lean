import FastpqGroupFold

/-! The two tails of arm64 field multiplication. The weak tail leaves
a representative below twice the prime. The final-coordinate tail sets
bit 255 and adds an extra 19. Its carry decides the correction. -/
namespace Fastpq.Security.GroupReduce
open GroupScan (Field unpack)
open GroupWords (Fits Wide)
open GroupFold (Pending Ready first total low63)
open WideLimbs (mul adcs sbcs adcs_eq sbcs_eq)
open SignatureInput (prime)
set_option maxRecDepth 8192
set_option maxHeartbeats 1300000

private theorem place {x : Nat} (h : x < 2^63) : x ||| 2^63 = 2^63+x := by
  have a := Nat.shiftLeft_add_eq_or_of_lt h 1
  rw [Nat.shiftLeft_eq,Nat.one_mul,Nat.or_comm] at a
  exact a.symm

/-- The ORR in mul_p25519 acts directly on the unmasked word. -/
theorem overwrite (x : Nat) (small : x < 2^64) :
    low63 x ||| 2^63 = x ||| 2^63 := by
  rw [GroupFold.mask]
  by_cases lo : x < 2^63
  · rw [Nat.mod_eq_of_lt lo]
  · have same : x%2^63 ||| 2^63 = x := by
      rw [place (Nat.mod_lt _ (by decide))]
      omega
    exact (congrArg (fun y => y ||| 2^63) same).symm ▸ by
      rw [Nat.or_assoc,Nat.or_self]

def accumulate (canonical : Bool) (f : Pending) : Field × Nat :=
  let z := if canonical then (19*f.q+19)%2^64 else mul 19 f.q
  let top := if canonical then f.body.2.2 ||| 2^63 else f.body.2.2
  let a := adcs f.body.1.1 z 0
  let b := adcs f.body.1.2 f.mid a.2
  let c := adcs f.body.2.1 f.upper b.2
  let d := adcs top 0 c.2
  (((a.1,b.1),(c.1,d.1)),d.2)

theorem accumulated (canonical : Bool) (f : Pending) (ok : Ready f) :
    let a := accumulate canonical f
    Fits a.1 ∧ a.2 ≤ 1 ∧
      unpack a.1 + 2^256*a.2 = total f + (if canonical then 2^255+19 else 0) := by
  obtain ⟨⟨a,b,c,d⟩,top,mid,upper,q⟩ := ok
  let z := if canonical then (19*f.q+19)%2^64 else mul 19 f.q
  let hi := if canonical then f.body.2.2 ||| 2^63 else f.body.2.2
  have ez : z = 19*f.q + (if canonical then 19 else 0) := by
    cases canonical <;> simp only [z,mul,Bool.false_eq_true,↓reduceIte] <;> omega
  have eh : hi = f.body.2.2 + (if canonical then 2^63 else 0) := by
    cases canonical <;> simp [hi,place top,Nat.add_comm]
  have hz : z < 2^64 := by rw [ez];split <;> omega
  have hh : hi < 2^64 := by rw [eh];split <;> omega
  have hmid : f.mid < 2^64 := by omega
  have hup : f.upper < 2^64 := by omega
  obtain ⟨w0,c0,t0⟩ := adcs_eq _ _ 0 a hz (by decide)
  obtain ⟨w1,c1,t1⟩ := adcs_eq _ _ _ b hmid c0
  obtain ⟨w2,c2,t2⟩ := adcs_eq _ _ _ c hup c1
  obtain ⟨w3,c3,t3⟩ := adcs_eq _ 0 _ hh (by decide) c2
  refine ⟨⟨w0,w1,w2,w3⟩,c3,?_⟩
  simp only [accumulate,unpack,total]
  cases canonical <;> simp only [z,hi,Bool.false_eq_true,↓reduceIte] at * <;> omega

/-- CSEL on carry clear followed by SUBS, SBCS, SBCS, SBC and AND. -/
def correctTop (x : Field) (carry : Nat) : Field :=
  let fix := if carry = 0 then 19 else 0
  let a := sbcs x.1.1 fix 1
  let b := sbcs x.1.2 0 a.2
  let c := sbcs x.2.1 0 b.2
  let d := sbcs x.2.2 0 c.2
  ((a.1,b.1),(c.1,low63 d.1))

theorem correction (x : Field) (carry n : Nat) (hx : Fits x) (hc : carry ≤ 1)
    (hn : n < 2*prime) (value : unpack x + 2^256*carry = n+(2^255+19)) :
    Fits (correctTop x carry) ∧ unpack (correctTop x carry) = n%prime := by
  have lim := GroupWords.bound hx
  obtain ⟨a,b,c,d⟩ := hx
  let fix := if carry = 0 then 19 else 0
  have small : fix < 2^64 := by unfold fix;split <;> decide
  obtain ⟨w0,c0,t0⟩ := sbcs_eq _ _ 1 a small (by decide)
  obtain ⟨w1,c1,t1⟩ := sbcs_eq _ 0 _ b (by decide) c0
  obtain ⟨w2,c2,t2⟩ := sbcs_eq _ 0 _ c (by decide) c1
  obtain ⟨w3,c3,t3⟩ := sbcs_eq _ 0 _ d (by decide) c2
  have fmt (z : Nat) : low63 z < 2^64 := by rw [GroupFold.mask]; omega
  refine ⟨⟨w0,w1,w2,fmt _⟩,?_⟩
  simp only [correctTop,unpack,GroupFold.mask,prime] at hn lim value ⊢
  by_cases zero : carry = 0
  · simp only [fix,zero,↓reduceIte] at * <;> omega
  · have one : carry = 1 := by omega
    have enough : 2^255-19 ≤ n := by omega
    rw [Nat.mod_eq_sub_mod enough, Nat.mod_eq_of_lt (show n-(2^255-19) < 2^255-19 by omega)]
    simp only [fix,zero,↓reduceIte] at * <;> omega

def reduce (canonical : Bool) (w : Field × Field) :=
  let f := first w.1 w.2
  let a := accumulate canonical f
  if canonical then correctTop a.1 a.2 else a.1

theorem residue {w : Field × Field} {n : Nat} (hw : Wide w n) :
    total (first w.1 w.2) % prime = n%prime := by
  obtain ⟨l,h,rfl⟩ := hw
  have eq := (GroupFold.folded w.1 w.2 l h).2
  rw [← Nat.add_mul_mod_self_left (total _) prime (first w.1 w.2).q,eq]
  have expand : unpack w.1 + 2^256*unpack w.2 =
      unpack w.1 + 38*unpack w.2 + prime*(2*unpack w.2) := by unfold prime; omega
  rw [expand,Nat.add_mul_mod_self_left]

theorem weak {w : Field × Field} {n : Nat} (hw : Wide w n) :
    Fits (reduce false w) ∧ unpack (reduce false w) < 2*prime ∧
      unpack (reduce false w) % prime = n%prime := by
  have ready := (GroupFold.folded w.1 w.2 hw.1 hw.2.1).1
  obtain ⟨fit,_,eq⟩ := accumulated false _ ready
  have bound := GroupFold.tight ready
  have small : total (first w.1 w.2) < 2*prime := by unfold prime; omega
  simp only [Bool.false_eq_true,↓reduceIte] at eq
  have same : unpack (reduce false w) = total (first w.1 w.2) := by
    simp only [reduce,Bool.false_eq_true,↓reduceIte]
    omega
  exact ⟨fit,same ▸ small,by rw [same,residue hw]⟩

theorem canonical {w : Field × Field} {n : Nat} (hw : Wide w n) :
    Fits (reduce true w) ∧ unpack (reduce true w) = n%prime := by
  have ready := (GroupFold.folded w.1 w.2 hw.1 hw.2.1).1
  obtain ⟨fit,carry,eq⟩ := accumulated true _ ready
  have bound := GroupFold.tight ready
  have small : total (first w.1 w.2) < 2*prime := by unfold prime; omega
  obtain ⟨fits,done⟩ := correction _ _ _ fit carry small eq
  exact ⟨fits,done.trans (residue hw)⟩

end Fastpq.Security.GroupReduce
