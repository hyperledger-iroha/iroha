import FastpqGuardPreCode
import FastpqKeyStoreOps

/-! Preimage workspace. Each field slot holds five little-endian u64
limbs, including any loose top bit permitted by the tight input bound.
The copy at 131–135 goes through Q0, Q1 and X8. -/
namespace Fastpq.Security.GuardPre
open StrictField (Fp Limbs Tight B)
open NoritoProof (Bytes)
open WideStack (Stack put get)
open DecoderRefinement (writeLE little)
set_option maxRecDepth 16384
set_option maxHeartbeats 1600000

def bytes (x : Fp) : Bytes :=
  writeLE 8 x.raw.a ++ writeLE 8 x.raw.b ++ writeLE 8 x.raw.c ++
  writeLE 8 x.raw.d ++ writeLE 8 x.raw.e

theorem width (x : Fp) : (bytes x).length = 40 := by
  simp only [bytes,List.length_append,CompactFields.width]

theorem words (x : Fp) : GuardConstants.read (bytes x) = x.raw := by
  have fit (k : Nat) (b : k ≤ B) : little (writeLE 8 k) = k :=
    CompactFields.little_write 8 _ (Nat.lt_of_le_of_lt b (by decide +kernel))
  obtain ⟨a,b,c,d,e⟩ := x.tight
  change Limbs.mk (little (writeLE 8 x.raw.a)) (little (writeLE 8 x.raw.b))
    (little (writeLE 8 x.raw.c)) (little (writeLE 8 x.raw.d))
    (little (writeLE 8 x.raw.e)) = x.raw
  rw [fit _ a,fit _ b,fit _ c,fit _ d,fit _ e]

def parse (bs : Bytes) : Option Fp :=
  let limbs := GuardConstants.read bs
  letI : Decidable (StrictField.Bound B limbs) := by unfold StrictField.Bound;infer_instance
  if h : StrictField.Bound B limbs then some ⟨limbs,h⟩ else none

theorem roundtrip (x : Fp) : parse (bytes x) = some x := by
  simp only [parse,words,show StrictField.Bound B x.raw from x.tight,↓reduceDIte]

@[noinline] def write (s : Stack) (p : Nat) (x : Fp) := put s p (bytes x)

def read (s : Stack) (p : Nat) := parse (get s p 40)

theorem stored (s : Stack) (p : Nat) (x : Fp) : read (write s p x) p = some x := by
  rw [read,write,AffineFrame.read _ _ _ _ (width _),roundtrip]

theorem other (s : Stack) (p q : Nat) (x : Fp) (h : p+40 ≤ q ∨ q+40 ≤ p) :
    read (write s q x) p = read s p := by
  rw [read,write,AffineFrame.apart _ _ _ _ _ (by rw [width];exact h)]
  rfl

def copy (s : Stack) (d p : Nat) :=
  let q0 := get s p 16
  let q1 := get s (p+16) 16
  let t := put (put s d q0) (d+16) q1
  put t (d+32) (get t (p+32) 8)

theorem transferred (s : Stack) (d p : Nat) (h : p+40 ≤ d ∨ d+40 ≤ p) :
    copy s d p = put s d (get s p 40) := by
  simp only [copy,(KeyStoreOps.halves ..).1]
  rw [AffineFrame.apart _ _ _ _ _ (by rw [KeyStoreOps.width];omega)]
  have eq : get s p 32 ++ get s (p+32) 8 = get s p 40 := by
    unfold WideStack.get
    rw [show 40 = 32+8 by decide,List.range_add,List.map_append,List.map_map]
    simp only [Function.comp_def,Nat.add_assoc]
  have t := (KeyStoreOps.adjacent s d (get s p 32) (get s (p+32) 8)).1
  rw [KeyStoreOps.width,eq] at t
  exact t

/-- Recreate only the live cells for the three inline register programs.
In the addition the external source is addressed through X21. -/
def seed (x y : Limbs) (p : Nat) : GuardInlineOps.State :=
  let mem := fun i =>
    if i = p then x.a else if i = p+8 then x.b else if i = p+16 then x.c else
    if i = p+24 then x.d else if i = p+32 then x.e else
    if i = 80 then y.a else if i = 88 then y.b else if i = 96 then y.c else
    if i = 104 then y.d else if i = 112 then y.e else 0
  ⟨fun i => if i = 2 ∨ i = 21 then p else 0,mem⟩

def doubleLimbs (x : Fp) :=
  let s := seed x.raw x.raw eSlot
  GuardInlineOps.load (GuardInlineOps.run (GuardInlineOps.put s 29 288) GuardInlineOps.twiceE) 160

def sumLimbs (x y : Fp) :=
  let s := seed x.raw y.raw upSlot
  GuardInlineOps.load (GuardInlineOps.run (GuardInline.pre s) GuardInlineOps.addition) 120

def subLimbs (x y : Fp) :=
  let s := seed x.raw y.raw 40
  GuardInlineOps.load (GuardInlineOps.run (GuardInline.pre s) GuardInlineOps.difference) 0

theorem double_projection (x : Fp) : doubleLimbs x = (GuardCarry.double x).raw := by
  simp only [doubleLimbs,GuardInline.initialDouble]
  rfl

theorem sum_projection (x y : Fp) : sumLimbs x y = (GuardCarry.add x y).raw := by
  simp only [sumLimbs,GuardInline.added]
  rfl

theorem sub_projection (x y : Fp) : subLimbs x y = (GuardCarry.sub x y).raw := by
  simp only [subLimbs,GuardWiring.subtracted]
  rfl

def twice (x : Fp) : Fp := ⟨doubleLimbs x,by rw [double_projection];exact (GuardCarry.double x).tight⟩
def sum (x y : Fp) : Fp := ⟨sumLimbs x y,by rw [sum_projection];exact (GuardCarry.add x y).tight⟩
def diff (x y : Fp) : Fp := ⟨subLimbs x y,by rw [sub_projection];exact (GuardCarry.sub x y).tight⟩

theorem twice_eq (x : Fp) : twice x = GuardCarry.double x := by
  simp only [twice,double_projection]

theorem sum_eq (x y : Fp) : sum x y = GuardCarry.add x y := by
  simp only [sum,sum_projection]

theorem diff_eq (x y : Fp) : diff x y = GuardCarry.sub x y := by
  simp only [diff,sub_projection]

end Fastpq.Security.GuardPre
