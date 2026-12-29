import FastpqSignatureInput

/-! AArch64 vector equality produces either a zero byte or 255. The
constructor combines two groups of eight comparisons with AND, copies
another eight masks into the high lane and reduces with ADDP. -/
namespace Fastpq.Security.GuardMask
open NoritoProof (Bytes)
open DecoderRefinement (little)
set_option maxRecDepth 4096
set_option maxHeartbeats 600000

def mask (p : Bool) : UInt8 := if p then 255 else 0

def vector (p : List Bool) : Bytes := p.map mask

def addp (x y : Bytes) := (little x + little y) % 2^64

def reduce (a b c : List Bool) :=
  addp (List.zipWith (· &&& ·) (vector a) (vector c)) (vector b)

private theorem merge (a c : List Bool) :
    List.zipWith (· &&& ·) (vector a) (vector c) = vector (List.zipWith (· && ·) a c) := by
  induction a generalizing c with
  | nil => rfl
  | cons x xs ih =>
    cases c with
    | nil => rfl
    | cons y ys =>
      change (mask x &&& mask y) :: _ = mask (x && y) :: _
      rw [show (mask x &&& mask y) = mask (x && y) by cases x <;> cases y <;> rfl]
      exact congrArg _ (ih ys)

/-- Each byte in the lane is a multiple of 255. -/
private theorem divisible (a : List Bool) : little (vector a) % 255 = 0 := by
  induction a with
  | nil => rfl
  | cons p ps ih =>
    change ((mask p).toNat + 256 * little (vector ps)) % 255 = 0
    rw [Nat.add_mod,Nat.mul_mod,ih]
    cases p <;> rfl

private theorem lane (a : List Bool) (h : a.length = 8) :
    little (vector a) < 2^64 ∧
    (little (vector a) = 2^64-1 ↔ a.all id = true) := by
  have len : (vector a).length = 8 := by simpa [vector] using h
  have w := CompactFields.write_little (vector a)
  rw [len] at w
  refine ⟨w.2,?_⟩
  have eq : little (vector a) = 2^64-1 ↔ vector a = List.replicate 8 255 := by
    constructor
    · intro e
      rw [e] at w
      exact w.1.symm
    · intro e; rw [e]; rfl
  rw [eq,List.eq_replicate_iff]
  have iff (b : Bool) : mask b = 255 ↔ b = true := by cases b <;> decide
  simp only [List.length_map,h,true_and,vector,List.mem_map,List.all_eq_true,id_eq]
  constructor
  · intro yes b hb; exact (iff b).mp (yes _ ⟨b,hb,rfl⟩)
  · intro good _ mem
    obtain ⟨b,hb,rfl⟩ := mem
    exact (iff b).mpr (good b hb)

/-- A zero CMN after adding two could also come from a sum of
2^64−2. This value is not divisible by 255, ruling out that case. -/
private theorem pair (a b : List Bool) (ha : a.length = 8) (hb : b.length = 8) :
    (addp (vector a) (vector b) + 2) % 2^64 = 0 ↔
      a.all id = true ∧ b.all id = true := by
  obtain ⟨x,ex⟩ := lane a ha
  obtain ⟨y,ey⟩ := lane b hb
  have dx := divisible a
  have dy := divisible b
  rw [← ex,← ey,addp,Nat.mod_add_mod]
  omega

private theorem allAnd (a c : List Bool) (h : a.length = c.length) :
    (List.zipWith (· && ·) a c).all id = true ↔ a.all id = true ∧ c.all id = true := by
  induction a generalizing c with
  | nil => cases c <;> simp_all
  | cons x xs ih =>
    cases c with
    | nil => simp at h
    | cons y ys =>
      have len : xs.length = ys.length := Nat.succ.inj h
      simp only [List.zipWith_cons_cons,List.all_cons,id_eq,Bool.and_eq_true,ih _ len]
      exact ⟨fun ⟨⟨a,b⟩,c,d⟩ => ⟨⟨a,c⟩,b,d⟩,fun ⟨⟨a,c⟩,b,d⟩ => ⟨⟨a,b⟩,c,d⟩⟩

theorem correct (a b c : List Bool) (ha : a.length = 8) (hb : b.length = 8)
    (hc : c.length = 8) :
    (reduce a b c + 2) % 2^64 = 0 ↔ a.all id = true ∧ b.all id = true ∧ c.all id = true := by
  have len : (List.zipWith (· && ·) a c).length = 8 := by simp [ha,hc]
  rw [reduce,merge,pair _ b len hb,allAnd _ _ (ha.trans hc.symm)]
  exact ⟨fun ⟨⟨x,z⟩,y⟩ => ⟨x,y,z⟩,fun ⟨x,y,z⟩ => ⟨⟨x,z⟩,y⟩⟩

end Fastpq.Security.GuardMask
