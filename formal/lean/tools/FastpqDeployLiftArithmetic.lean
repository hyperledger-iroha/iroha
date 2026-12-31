import FastpqDeployLiftWords

/-! The registers saved across the square and multiply encode two
doubles. UBFIZ and BFI discard high bits of the live pre-mask words.
The third limb remains fully live, including a possible carry. -/
namespace Fastpq.Security.DeployLiftArithmetic
open DeployLiftWords
open StrictField (Fp Limbs B)
open GuardCarry (plus next twice umadd double add)
open GuardInlineOps (insert)
open GuardSave (CPU)
open WideStack (Stack get put)
open DecoderRefinement (writeLE little)
open DeployRootNeg (bytes)
set_option maxRecDepth 24000
set_option maxHeartbeats 500000

def scatter (m : Stack) (sp : Nat) (x : Limbs) :=
  put (put (put (put (put m (sp+40) (writeLE 8 x.a))
    (sp+32) (writeLE 8 x.b)) (sp+48) (writeLE 8 x.c))
    (sp+8) (writeLE 8 x.e)) (sp+16) (writeLE 8 x.d)

def packed (aa bb : Nat) (x : Limbs) (factor : Nat) :=
  let h := plus (x.c/2^50) (twice x.d)
  let j := plus (h/B) (twice x.e)
  let m := umadd (j/B) factor (x.a%2^50*2)
  let n := next (insert aa x.b) m
  let k := next (insert bb x.c) n
  (m,n,Limbs.mk (m%B) (n%B) k (h%B) (j%B))

def one (r : Registers) :=
  packed (r 24/2^50) (r 27/2^50) ⟨r 19,r 23,r 22,r 28,r 25⟩ 19

def two (sp : Nat) (f : Frame) :=
  let r := f.r
  packed (r 24/2^50%2) (r 23/2^50%2)
    ⟨r 24,r 23,read8 f.mem (sp+48),r 27,read8 f.mem (sp+8)⟩ (r 14)

theorem firstBlock (sp : Nat) (f : Frame) :
    let t := blocks sp a f
    let v := one f.r
    t.mem = scatter f.mem sp v.2.2 ∧ t.r 24 = v.1 ∧ t.r 23 = v.2.1 ∧
    t.r 27 = v.2.2.d ∧ t.r 14 = 19 ∧ t.r 26 = f.r 26 := by
  simp only [blocks,a,List.foldl_cons,List.foldl_nil,DeployRootNeg.step,DeployRootNeg.view,
    GuardInlineOps.step,GuardInlineOps.store,GuardInlineOps.put,GuardInlineOps.addr,GuardInlineOps.atPair,
    one,packed,scatter,Nat.reduceAdd,Nat.reduceMul,Nat.reduceLT,Nat.reduceEqDiff,
    Nat.add_zero,↓reduceIte,and_true,and_self]
  all_goals repeat' first | rfl | constructor

private theorem mod50 (i : Nat) : i%B%2^50 = i%2^50 := by unfold B;omega
private theorem bit (i : Nat) : i%B/2^50 = i/2^50%2 := by unfold B;omega

theorem packedValue (aa bb : Nat) (x : Limbs) (y : Fp)
    (h : Limbs.mk (x.a%B) (x.b%B) x.c x.d x.e = y.raw)
    (ha : aa = y.raw.a/2^50) (hb : bb = y.raw.b/2^50) :
    (packed aa bb x 19).2.2 = (double y).raw := by
  have a : y.raw.a < B := by rw [← h]; exact Nat.mod_lt _ (by decide)
  have b : y.raw.b < B := by rw [← h]; exact Nat.mod_lt _ (by decide)
  change _ = GuardCarry.doubleRaw y.raw
  rw [← GuardWiring.packed_eq _ y.tight a b,ha,hb,← h]
  simp only [packed,GuardWiring.packed,GuardInlineOps.insert,mod50]

def temp (r : Registers) : Limbs := ⟨r 25,r 26,r 19,r 22,r 28⟩

def doubleAt (x : Limbs) (factor : Nat) :=
  let p := GuardCarry.doubled x
  let z := umadd (p.e/B) factor (GuardCarry.half (twice x.a))
  let t := next (p.b%B) z
  Limbs.mk (z%B) (t%B) (next (p.c%B) t) (p.d%B) (p.e%B)

theorem secondBlock (sp : Nat) (f : Frame) :
    let t := blocks sp b f
    temp t.r = doubleAt (field sp f 464) (f.r 14) ∧
    t.mem = put f.mem (sp+24) (writeLE 8 (f.r 26)) ∧
    t.r 24 = f.r 24 ∧ t.r 23 = f.r 23 ∧ t.r 27 = f.r 27 := by
  simp only [blocks,b,List.foldl_cons,List.foldl_nil,DeployRootNeg.step,DeployRootNeg.view,
    GuardInlineOps.step,GuardInlineOps.store,GuardInlineOps.put,GuardInlineOps.addr,GuardInlineOps.atPair,
    GuardInlineOps.load,field,temp,doubleAt,GuardCarry.doubled,GuardCarry.next,Nat.reduceAdd,Nat.reduceMul,Nat.reduceLT,Nat.reduceEqDiff,
    Nat.add_zero,↓reduceIte,and_true,and_self]
  all_goals repeat' first | rfl | constructor

def pending (r : Registers) : Limbs :=
  ⟨r 22,r 19%B,next (r 26) (r 19),r 28,r 25⟩

def mixed (x y : Limbs) : Limbs :=
  ⟨plus y.a x.a,plus x.b y.b,plus x.c y.c,plus y.d x.d,plus y.e x.e⟩

theorem mixedEq (x y : Limbs) : mixed x y = GuardCarry.joined x y := by
  simp only [mixed,GuardCarry.joined,plus,Nat.add_comm]

theorem thirdBlock (sp : Nat) (f : Frame) :
    let t := blocks sp c f
    let p := GuardCarry.propagate (mixed (temp f.r) (field sp f 336))
    pending t.r = GuardCarry.fold p ∧ t.r 19 = DeployOpeningCarry.secondCarry p ∧
    t.r 26 = p.c%B ∧ t.r 14 = 19 ∧ t.mem = f.mem ∧
    t.r 24 = f.r 24 ∧ t.r 23 = f.r 23 ∧ t.r 27 = f.r 27 := by
  simp only [blocks,c,List.foldl_cons,List.foldl_nil,DeployRootNeg.step,DeployRootNeg.view,
    GuardInlineOps.step,GuardInlineOps.put,GuardInlineOps.addr,GuardInlineOps.atPair,
    GuardInlineOps.load,field,temp,pending,mixed,GuardCarry.propagate,GuardCarry.fold,GuardCarry.normalize,GuardCarry.next,DeployOpeningCarry.secondCarry,DeployOpeningCarry.firstCarry,Nat.reduceAdd,Nat.reduceMul,Nat.reduceLT,Nat.reduceEqDiff,
    ↓reduceIte,and_true,and_self]
  all_goals repeat' first | rfl | constructor

private theorem stores (m : Stack) (p : Nat) (x : Limbs) :
    put (put (put (put (put m p (writeLE 8 x.a)) (p+8) (writeLE 8 x.b))
      (p+16) (writeLE 8 x.c)) (p+24) (writeLE 8 x.d)) (p+32) (writeLE 8 x.e) =
    put m p (bytes x) := by
  have adj (n : Nat) (a b : NoritoProof.Bytes) (len : a.length = n) :
      put (put m p a) (p+n) b = put m p (a ++ b) := len ▸ (KeyStoreOps.adjacent m p a b).1
  rw [adj 8 _ _ (CompactFields.width ..),adj 16 _ _ (by simp only [List.length_append,CompactFields.width]),
    adj 24 _ _ (by simp only [List.length_append,CompactFields.width]),
    adj 32 _ _ (by simp only [List.length_append,CompactFields.width])]
  rfl

theorem fourthBlock (sp : Nat) (f : Frame) :
    let t := blocks sp d f
    t.mem = put f.mem (sp+336) (bytes (two sp f).2.2) ∧
    t.r 27 = read8 f.mem (sp+8) ∧ pending t.r = pending f.r ∧
    t.r 19 = f.r 19 ∧ t.r 26 = f.r 26 := by
  simp only [blocks,d,List.foldl_cons,List.foldl_nil,DeployRootNeg.step,DeployRootNeg.view,
    GuardInlineOps.step,GuardInlineOps.store,GuardInlineOps.put,GuardInlineOps.addr,GuardInlineOps.atPair,
    pending,two,packed,read8,Nat.reduceAdd,Nat.reduceMul,Nat.reduceLT,Nat.reduceEqDiff,
    Nat.add_zero,↓reduceIte,and_true,and_self]
  exact stores f.mem (sp+336) (two sp f).2.2

theorem secondValue (sp : Nat) (f : Frame) (x : Fp)
    (v : Limbs.mk (f.r 24%B) (f.r 23%B) (read8 f.mem (sp+48)) (f.r 27)
      (read8 f.mem (sp+8)) = x.raw) (h : f.r 14 = 19) :
    (two sp f).2.2 = (double x).raw := by
  dsimp only [two]
  rw [h]
  exact packedValue _ _ _ _ v (by rw [← v];exact (bit _).symm)
    (by rw [← v];exact (bit _).symm)

#print axioms firstBlock
#print axioms packedValue
#print axioms secondBlock
#print axioms thirdBlock
#print axioms fourthBlock
#print axioms secondValue
end Fastpq.Security.DeployLiftArithmetic
