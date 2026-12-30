import FastpqDeployDalekStepCode

/-! The input slice is the 32 bytes addressed by the incoming X0.
The only memory writes are disjoint eight-byte slots relative to SP.
The result observes the five registers and ten words used after 126.
This projection does not assume an incoming arithmetic flag, particular
scratch registers or initialized stack contents. -/
namespace Fastpq.Security.DeployDalekStep
open StrictField (B Limbs)
open NoritoProof (Bytes)
open DecoderRefinement (little)
set_option maxRecDepth 36000
set_option maxHeartbeats 1200000

structure CPU where
  r : Nat → Nat
  c : Nat
  slots : Nat → Nat

def put (s : CPU) (d v : Nat) := {s with r := fun i => if i = d then v else s.r i}
def store (s : CPU) (k v : Nat) := {s with slots := fun i => if i = k then v else s.slots i}

def step (u : ALU) (key : Bytes) (s : CPU) : Op → CPU
  | .load off => put s 8 (little ((key.drop off).take 8))
  | .extract d k => put s d (s.r 8/2^k%B)
  | .constant => put s 8 19
  | .mul d n m => put s d (u.mul (s.r n) (s.r m))
  | .high d n m => put s d (u.high (s.r n) (s.r m))
  | .adds d n m =>
    let z := u.adds (s.r n) (s.r m)
    {put s d z.1 with c := z.2}
  | .adc d n m => put s d (u.adc (s.r n) (s.r m) s.c)
  | .dbl d n m =>
    let z := u.adds (s.r n) (u.twice (s.r m))
    {put s d z.1 with c := z.2}
  | .split63 d n m => put s d (u.ext63 (s.r n) (s.r m))
  | .split51 d n m => put s d (u.extr (s.r n) (s.r m))
  | .shr d n => put s d (u.shr (s.r n))
  | .mask d n => put s d (u.mask (s.r n))
  | .madd d n m a => put s d (u.madd (s.r n) (s.r m) (s.r a))
  | .umadd d n m a => put s d (u.umadd (s.r n) (s.r m) (s.r a))
  | .shift d n m => put s d (u.shifted (s.r n) (s.r m))
  | .add d n m => put s d (u.add (s.r n) (s.r m))
  | .low => put s 14 (2^64-1-304)
  | .keep => put s 14 (s.r 14%2^48+127*2^48)
  | .upper => put s 14 0x7ffffffffffff0
  | .stp d e k => store (store s k (s.r d)) (k+8) (s.r e)
  | .str d k => store s k (s.r d)

def coordinate (s : CPU) : Limbs := ⟨s.r 20,s.r 21,s.r 22,s.r 23,s.r 24⟩

def field (s : CPU) (off : Nat) : Limbs :=
  ⟨s.slots off,s.slots (off+8),s.slots (off+16),s.slots (off+24),s.slots (off+32)⟩

abbrev Result := Limbs × Limbs × Limbs
def observe (s : CPU) : Result := (coordinate s,field s 0,field s 40)

def execute (key : Bytes) (s : CPU) :=
  if key.length = 32 then code.map fun xs => xs.foldl (step a64 key) s else none

def run (key : Bytes) : Option Result :=
  (execute key ⟨fun _ => 0,0,fun _ => 0⟩).map observe

theorem loaded (key : Bytes) (s : CPU) :
    coordinate (keyOps.foldl (step a64 key) s) = y key := by
  change Limbs.mk _ _ _ _ _ = _
  simp only [y,GuardDalek.limb,Nat.div_one,Nat.pow_zero]
  rfl

def afterLoad := terms ++ chainOps ++ subtractOps

theorem subtraction (u : ALU) (key : Bytes) (s : CPU) (h : s.r 8 = 19) :
    observe (subtractOps.foldl (step u key) s) =
      (coordinate s,field s 0,reduced u (raised u ⟨s.r 12,s.r 11,s.r 9,s.r 10,s.r 13⟩)) := by
  simp [observe,coordinate,subtractOps,field,step,put,store,reduced,raised,bias,B,h]

theorem data (u : ALU) (key : Bytes) (s : CPU) :
    observe (afterLoad.foldl (step u key) s) =
      let x := coordinate s
      let q := computed u x
      (x,q,reduced u (raised u q)) := by
  rw [afterLoad,List.foldl_append,subtraction _ _ _ (by rfl)]
  rfl

theorem observed (s : CPU) (key : Bytes) (w : key.length = 32) :
    ∃ t, execute key s = some t ∧
      observe t = (y key,square (y key),numerator (square (y key))) := by
  let u := keyOps.foldl (step a64 key) s
  refine ⟨afterLoad.foldl (step a64 key) u,?_,?_⟩
  · simp only [execute,w,↓reduceIte,decoded,Option.map_some,ops,afterLoad,List.foldl_append,u]
  · have h : coordinate u = y key := loaded key s
    rw [data]
    simp only [h,computed_eq (tight key),subtracted (square_bound (tight key))]

theorem executed (key : Bytes) (w : key.length = 32) :
    run key = some (y key, square (y key),numerator (square (y key))) := by
  obtain ⟨t,ok,res⟩ := observed ⟨fun _ => 0,0,fun _ => 0⟩ key w
  rw [run,ok,Option.map_some,res]

theorem refused (key : Bytes) (w : key.length ≠ 32) : run key = none := by
  simp only [run,execute,w,↓reduceIte,Option.map_none]

#print axioms loaded
#print axioms data
#print axioms observed
#print axioms executed
#print axioms refused
end Fastpq.Security.DeployDalekStep
