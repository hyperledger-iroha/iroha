import FastpqGuardInline

/-! The remaining arithmetic slices in the strict public-key path.
Each statement relates the register and limb-memory projection to its
field operation at the specified program boundary. -/
namespace Fastpq.Security.GuardWiring
open GuardInlineOps
open GuardCarry (base fold)
set_option maxRecDepth 12288
set_option maxHeartbeats 1800000

theorem negated (s : State) :
    load (run s negation) 80 = GuardCarry.negRaw (load s (s.r 20)) := by
  simp only [load,run,negation,List.foldl_cons,List.foldl_nil,step,put,store,atPair,addr,
    ↓reduceIte, Nat.add_zero, Nat.reduceAdd,Nat.reduceMul,Nat.reduceEqDiff,
    Nat.reduceLT,show (2^64-38)%2^48+15*2^48 = base by decide +kernel]
  rfl

theorem subtracted (s : State) :
    load (run (GuardInline.pre s) difference) 0 =
      GuardCarry.subRaw (load s 40) (load s 80) := by
  simp only [load,run,difference,GuardInline.pre,List.foldl_cons,List.foldl_nil,step,put,store,
    atPair,addr,↓reduceIte,Nat.add_zero,Nat.reduceAdd,Nat.reduceMul,Nat.reduceEqDiff,
    Nat.reduceLT,show (2^64-38)%2^48+15*2^48 = base by decide +kernel]
  rfl

theorem first (s : State) :
    load (run (GuardInline.bias s) delta) 136 = GuardInline.reverse (load s 96) := by
  simp only [load,run,delta,GuardInline.bias,List.foldl_cons,List.foldl_nil,step,put,store,
    atPair,addr,↓reduceIte,Nat.reduceAdd,Nat.reduceMul,Nat.reduceEqDiff,Nat.reduceLT]
  rfl

theorem second (s : State) :
    load (run (GuardInline.bias s) offset) 216 = GuardInline.reverse (load s 56) := by
  simp only [load,run,offset,GuardInline.bias,List.foldl_cons,List.foldl_nil,step,put,store,
    atPair,addr,↓reduceIte,Nat.reduceAdd,Nat.reduceMul,Nat.reduceEqDiff,Nat.reduceLT]
  rfl

theorem lowered (s : State) :
    load (run (GuardInline.beforeSub s) subtract) 360 =
      GuardInline.special (GuardInline.pending s) (load s 400) := by
  simp only [load,run,subtract,GuardInline.beforeSub,GuardInline.bias,List.foldl_cons,
    List.foldl_nil,step,put,store,atPair,addr,↓reduceIte,
    Nat.reduceAdd,Nat.reduceMul,Nat.reduceSub,Nat.reduceEqDiff,Nat.reduceLT]
  rfl


open StrictField (Limbs Tight B Fp)
open GuardCarry (plus next twice umadd doubled)

/-- In both field doubles the low 50 bits become bits 1…50.
The carry from the preceding limb supplies bit zero. -/
def packed (x : Limbs) : Limbs :=
  let d := plus (x.c/2^50) (twice x.d)
  let e := plus (d/B) (twice x.e)
  let a := umadd (e/B) 19 (x.a%2^50*2)
  let b := next (insert (x.a/2^50) x.b) a
  let c := next (insert (x.b/2^50) x.c) b
  ⟨a%B,b%B,c,d%B,e%B⟩

private theorem lane (n x : Nat) (b : n < 2) :
    (n+(x+x))%B = GuardInlineOps.insert n x ∧ (n+(x+x))/B = x/2^50 := by
  have h : n < B := by unfold B;omega
  have r : x%2^50*2+n < B := by unfold B;omega
  have e : n+(x+x) = x%2^50*2+n + B*(x/2^50) := by unfold B;omega
  rw [e,Nat.add_mul_mod_self_left,Nat.add_mul_div_left _ _ (by decide : 0 < B),
    Nat.mod_eq_of_lt r,Nat.div_eq_of_lt r,GuardInlineOps.insert,
    Nat.div_eq_of_lt h,Nat.mod_eq_of_lt b,Nat.zero_mul,Nat.zero_add,Nat.zero_add]
  exact ⟨rfl,rfl⟩

theorem packed_eq (x : Limbs) (h : Tight x) (ha : x.a < B) (hb : x.b < B) : packed x = GuardCarry.doubleRaw x := by
  have low : GuardCarry.half (twice x.a) = x.a%2^50*2 := by
    have b := h.1
    unfold B at b
    unfold GuardCarry.half twice
    omega
  have a : (x.a+x.a)/B = x.a/2^50 := by simpa using (lane 0 x.a (by decide)).2
  obtain ⟨b0,b1⟩ := lane (x.a/2^50) x.b (by unfold B at ha;omega)
  obtain ⟨c0,c1⟩ := lane (x.b/2^50) x.c (by unfold B at hb;omega)
  have b : (doubled x).b%B = GuardInlineOps.insert (x.a/2^50) x.b := by
    rw [GuardCarry.doubled_eq x h]
    simp only [StrictField.chain,StrictField.add,a,b0]
  have c : (doubled x).c%B = GuardInlineOps.insert (x.b/2^50) x.c := by
    rw [GuardCarry.doubled_eq x h]
    simp only [StrictField.chain,StrictField.add,a,b1,c0]
  have shift : (doubled x).c/B = x.c/2^50 := by
    rw [GuardCarry.doubled_eq x h]
    simp only [StrictField.chain,StrictField.add,a,b1,c1]
  have d : (doubled x).d = plus (x.c/2^50) (twice x.d) := by rw [← shift];rfl
  have e : (doubled x).e = plus ((doubled x).d/B) (twice x.e) := rfl
  simp only [GuardCarry.doubleRaw,GuardCarry.normalize,low,b,c,e,d]
  rfl

def beforeA (s : State) :=
  put (put s 19 (s.r 23%B)) 26 (s.r 22%B)

def inputA (s : State) : Limbs :=
  ⟨s.r 23%B,s.r 22%B,s.r 27,s.r 28,s.r 24⟩

/-- The intermediate result straddles saved registers and two spill slots.
Registers 23,22,19 and the second spill can retain high bits until UBFIZ. -/
def between (s : State) : Limbs :=
  ⟨s.r 23%B,s.r 22%B,s.mem 0,s.mem 8%B,s.r 19%B⟩

private theorem residue (x : Nat) : x%B%2^50 = x%2^50 := by unfold B;omega

theorem firstDouble (s : State) :
    between (run (beforeA s) packA) = packed (inputA s) := by
  simp only [between,beforeA,packA,run,List.foldl_cons,List.foldl_nil,step,put,store,addr,
    ↓reduceIte,Nat.reduceAdd,Nat.reduceEqDiff,packed,inputA,GuardInlineOps.insert,residue]
  rfl

private theorem digit (n : Nat) : n%B/2^50 = n/2^50%2 := by unfold B;omega

private theorem commute (x y : Nat) : plus x y = plus y x := by rw [plus,plus,Nat.add_comm]

theorem secondDouble (s : State) :
    load (run (put s 14 19) packB) 304 = packed (between s) := by
  simp only [load,packB,run,List.foldl_cons,List.foldl_nil,step,put,store,atPair,addr,
    ↓reduceIte,Nat.reduceAdd,Nat.reduceMul,Nat.reduceEqDiff,Nat.reduceLT]
  have e (x : Nat) : twice (x%B) = (x%B)*2 := by
    have b := Nat.mod_lt x (show 0 < B by decide)
    unfold B at b ⊢
    exact Nat.mod_eq_of_lt (by omega)
  simp only [packed,between,digit,e,GuardInlineOps.insert,residue,commute]
  rfl

/-- Only the first two limbs must be strictly below 2^51. Fiat
allows the third to reach that bound, and its full carry is retained.
The two stricter bounds follow from the masks in the preceding slice. -/
theorem firstRaw (s : State) (h : Tight (inputA s)) :
    between (run (beforeA s) packA) = GuardCarry.doubleRaw (inputA s) :=
  (firstDouble s).trans (packed_eq _ h (Nat.mod_lt _ (by decide : 0 < B))
    (Nat.mod_lt _ (by decide : 0 < B)))

theorem secondRaw (s : State) (h : Tight (between s)) :
    load (run (put s 14 19) packB) 304 = GuardCarry.doubleRaw (between s) :=
  (secondDouble s).trans (packed_eq _ h (Nat.mod_lt _ (by decide : 0 < B))
    (Nat.mod_lt _ (by decide : 0 < B)))

theorem strictDifference (s : State) (h : Tight (GuardInline.pending s)) (g : Tight (load s 400)) :
    load (run (GuardInline.beforeSub s) subtract) 360 =
      GuardCarry.subRaw (GuardInline.pending s) (load s 400) :=
  (lowered s).trans (GuardInline.special_eq _ _ h g)

structure Checked : Prop where
  basic : GuardInline.Checked
  root : ∀ s, load (run s negation) 80 = GuardCarry.negRaw (load s (s.r 20))
  preimage : ∀ s, load (run (GuardInline.pre s) difference) 0 =
    GuardCarry.subRaw (load s 40) (load s 80)
  delta : ∀ s, load (run (GuardInline.bias s) GuardInlineOps.delta) 136 =
    GuardInline.reverse (load s 96)
  offset : ∀ s, load (run (GuardInline.bias s) GuardInlineOps.offset) 216 =
    GuardInline.reverse (load s 56)
  strict : ∀ s, Tight (GuardInline.pending s) → Tight (load s 400) →
    load (run (GuardInline.beforeSub s) subtract) 360 =
      GuardCarry.subRaw (GuardInline.pending s) (load s 400)
  first : ∀ s, Tight (inputA s) →
    between (run (beforeA s) packA) = GuardCarry.doubleRaw (inputA s)
  second : ∀ s, Tight (between s) →
    load (run (put s 14 19) packB) 304 = GuardCarry.doubleRaw (between s)

theorem checked : Checked :=
  ⟨GuardInline.checked,negated,subtracted,first,second,strictDifference,firstRaw,secondRaw⟩

end Fastpq.Security.GuardWiring
