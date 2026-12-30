import FastpqDeployDalekSign

/-! The per-limb bounds ensure that the five vector subtractions do not
wrap. The scalar subtraction may still wrap. Its low 51 bits agree with
the first vector lane by the scalar theorem. -/
namespace Fastpq.Security.DeployDalekSign
open StrictField (B Limbs Bound Tight Loose value eval)
open SignatureInput (prime)
set_option maxHeartbeats 450000

def Fits (x : Limbs) :=
  x.a ≤ 16*(B-19) ∧ x.b ≤ 16*(B-1) ∧ x.c ≤ 16*(B-1) ∧
    x.d ≤ 16*(B-1) ∧ x.e ≤ 16*(B-1)

theorem fitsLoose {x : Limbs} (h : Loose x) : Fits x := by
  simp only [Loose,Bound,Fits,B] at *
  omega

theorem unchanged {x : Limbs} (h : Fits x) : words x = x := by
  have each (v : Nat) (small : v ≤ 16*B) : v%2^64 = v :=
    Nat.mod_eq_of_lt (Nat.lt_of_le_of_lt small (by decide))
  unfold Fits at h
  simp (disch := omega) only [words,each]

private theorem difference (a : UInt64) (n : Nat) (h : n ≤ a.toNat) :
    (a-n.toUInt64).toNat = a.toNat-n := by
  have cap := a.toNat_lt
  have ok := Nat.lt_of_le_of_lt h cap
  rw [UInt64.toNat_sub,Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt ok,
    show 2^64-n+a.toNat = 2^64+(a.toNat-n) by omega,Nat.add_mod_left,Nat.mod_eq_of_lt]
  omega

theorem balanced {x : Limbs} (h : Fits x) :
    eval (differences x) + eval x = 16*prime ∧ Bound (16*B-1) (differences x) := by
  obtain ⟨a,b,c,d,e⟩ := h
  simp only [differences,difference _ _ (show x.a ≤ (0x7ffffffffffed0:UInt64).toNat from a),
    difference _ _ (show x.b ≤ (0x7ffffffffffff0:UInt64).toNat from b),
    difference _ _ (show x.c ≤ (0x7ffffffffffff0:UInt64).toNat from c),
    difference _ _ (show x.d ≤ (0x7ffffffffffff0:UInt64).toNat from d),
    difference _ _ (show x.e ≤ (0x7ffffffffffff0:UInt64).toNat from e),
    show (0x7ffffffffffed0:UInt64).toNat = 16*(B-19) from rfl,
    show (0x7ffffffffffff0:UInt64).toNat = 16*(B-1) from rfl,eval,Bound]
  unfold prime
  unfold B at *
  omega

theorem reduce_exact (y : Limbs) : eval y = eval (reduce y) + y.e/B*prime := by
  simp only [eval,reduce,B,prime]
  omega

theorem reduce_value (y : Limbs) : value (reduce y) = value y := by
  unfold value
  rw [reduce_exact y,Nat.add_mul_mod_self_right]

theorem bounded {x : Limbs} (h : Fits x) : Bound (B+284) (negate x) := by
  have small := (balanced h).2
  simp only [negate,reduce,Bound,B] at *
  omega

theorem negate_value {x : Limbs} (h : Fits x) :
    value (negate x) = SignatureInput.neg (value x) := by
  have eq := (balanced h).1
  rw [negate,reduce_value]
  unfold value SignatureInput.neg
  unfold prime at *
  omega

theorem sign_value (last : UInt8) {x : Limbs} (h : Fits x) :
    value (select last x) =
      if last.toNat < 128 then value x else SignatureInput.neg (value x) := by
  unfold select
  split
  · rw [unchanged h]
  · exact negate_value h

theorem sign_loose (last : UInt8) {x : Limbs} (h : Loose x) :
    Loose (select last x) := by
  unfold select
  split
  · rw [unchanged (fitsLoose h)]
    exact h
  · have := bounded (fitsLoose h)
    simp only [Loose,Bound,B] at *
    omega

theorem sign_tight (last : UInt8) {x : Limbs} (h : Tight x) :
    value (select last x) =
      value (if last.toNat < 128 then x else StrictField.opp x) := by
  rw [sign_value last (fitsLoose (StrictField.relax h))]
  split
  · rfl
  · exact (StrictField.opp_eq h).2.symm

/-- The zero initialization of unrelated registers in run is immaterial.
At the end of word 15, X8 and the five aligned limb slots suffice. -/
theorem arbitrary (slide : Nat) (pages : slide%4096 = 0) (last : UInt8)
    (s : State) (b : s.r 8 = sign last) :
    output (code.foldl (step slide DeployWords.dalekBias) s) = select last (output s) := by
  rw [← selected,← arithmetic_eq slide pages]
  simp only [execute,output,code,List.foldl_cons,List.foldl_nil,step,setX,setV,setQ,start,
    Nat.reduceAdd,Nat.reduceEqDiff,↓reduceIte,view,pair,pick,b,Nat.toUInt64,UInt64.ofNat_toNat]

theorem outside (slide : Nat) (bs : NoritoProof.Bytes) (s : State)
    (i : Nat) (away : i ≠ 0 ∧ i ≠ 8 ∧ i ≠ 16 ∧ i ≠ 24 ∧ i ≠ 32) :
    (code.foldl (step slide bs) s).m i = s.m i := by
  obtain ⟨a,b,c,d,e⟩ := away
  simp only [code,List.foldl_cons,List.foldl_nil,step,setX,setV,setQ,Nat.reduceAdd,
    a,b,c,d,e,↓reduceIte]

theorem kept (slide : Nat) (bs : NoritoProof.Bytes) (s : State)
    (i : Nat) (clear : i < 8 ∨ 12 < i) : (code.foldl (step slide bs) s).r i = s.r i := by
  simp only [code,List.foldl_cons,List.foldl_nil,step,setX,setV,setQ,Nat.reduceEqDiff,
    show i ≠ 8 by omega,show i ≠ 9 by omega,show i ≠ 10 by omega,
    show i ≠ 11 by omega,show i ≠ 12 by omega,↓reduceIte]

#print axioms arbitrary
#print axioms outside
#print axioms kept
#print axioms fitsLoose
#print axioms balanced
#print axioms reduce_exact
#print axioms bounded
#print axioms negate_value
#print axioms sign_value
#print axioms sign_loose
#print axioms sign_tight
end Fastpq.Security.DeployDalekSign
