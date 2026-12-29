import FastpqGuardPreMemory

/-! Execute the preimage test in a byte-addressed workspace. Addresses
are relative to the frame after SUB SP,SP,#304. X0, X1 and X2 point to
the caller's fields. The BL projections use their decoded addresses.
TODO: connect each helper's internal scratch, saved registers and return
to this frame by individual instruction effects. -/
namespace Fastpq.Security.GuardPre
open StrictField (Fp)
open GuardText (preimage slopeEntry unitEntry)
open WideStack (Stack put get)
open NoritoProof (Bytes)
set_option maxRecDepth 24576
set_option maxHeartbeats 2200000

private theorem otherAddress {p q : Nat} (h : p ≠ q) (x y : Option Fp) :
    (if p = q then x else y) = y := by simp [h]

def source (s : Stack) (p : Nat) : Option Fp :=
  if p = slopeEntry then some GuardConstants.slope
  else if p = unitEntry then some GuardConstants.unit
  else read s p

def execute (s : Stack) : Op → Option Stack
  | .twice d p => do return write s d (twice (← source s p))
  | .add d a b => do return write s d (sum (← source s a) (← source s b))
  | .sub d a b => do return write s d (diff (← source s a) (← source s b))
  | .sq d p n => do
    let x := GuardSquare.run (← source s p) n
    return write (write s p x) d x
  | .mul d a b => do return write s d (GuardProduct.run (← source s a) (← source s b))
  | .copy d p => some (copy s d p)
  | .pow d p => do return write s d (GuardPower.run (← source s p))
  | .pack d p => do return put s d (GuardPack.run (← source s p))
  | .equal .. => none

def compareAt (s : Stack) (p q : Nat) :=
  GuardCompare.chain (ScalarWords.load 4 (get s p 32)) (ScalarWords.load 4 (get s q 32))

def eval (s : Stack) : List Op → Option (Stack × Bool)
  | [] => none
  | [.equal a b] => some (s,compareAt s a b)
  | op::ops => (execute s op).bind (fun t => eval t ops)

theorem next (s : Stack) (op following : Op) (rest : List Op) :
    eval s (op :: following :: rest) =
      (execute s op).bind (fun t => eval t (following :: rest)) := by
  cases op <;> rfl

def invoke (s : Stack) := (decode preimage).bind (eval s)

theorem compared (s : Stack) (x y : Fp) :
    compareAt (put (put s 208 (GuardPack.run x)) 160 (GuardPack.run y)) 208 160 =
      GuardCompare.run x y := by
  rw [compareAt,AffineFrame.apart _ _ _ _ _ (by rw [(GuardPack.recovered y).1];decide),
    AffineFrame.read _ _ _ _ (GuardPack.recovered x).1,
    AffineFrame.read _ _ _ _ (GuardPack.recovered y).1]
  rfl

theorem aligned (s : Stack) (x : Fp) :
    copy (write s 40 x) 160 40 = write (write s 40 x) 160 x := by
  rw [transferred _ _ _ (by decide)]
  simp only [write,AffineFrame.read _ _ _ _ (width _)]

/-- Allow arbitrary contents at every byte outside the three inputs,
including the slots later reused as comparison buffers. -/
theorem computed (s : Stack) (up wp e : Fp)
    (a : read s upSlot = some up) (b : read s wpSlot = some wp)
    (c : read s eSlot = some e) :
    (invoke s).map Prod.snd = some (GuardField.finalTest up wp e) := by
  let v1 := GuardCarry.double e
  let s1 := write s 160 v1
  have h1 : execute s (.twice 160 eSlot) = some s1 := by
    have r1_eSlot : read s eSlot = some e := by
      exact c
    simp (disch := decide) only [execute,source,bind,pure,Option.bind_some,r1_eSlot,twice_eq,otherAddress]
    <;> rfl
  let v2 := GuardField.once v1
  let s2 := write (write s1 160 v2) 80 v2
  have h2 : execute s1 (.sq 80 160 1) = some s2 := by
    have r2_160 : read s1 160 = some v1 := by
      simp (disch := decide) only [s1,stored]
    simp (disch := decide) only [execute,source,bind,pure,Option.bind_some,r2_160,otherAddress]
    <;> rfl
  let v3 := GuardCarry.add up v2
  let s3 := write s2 120 v3
  have h3 : execute s2 (.add 120 upSlot 80) = some s3 := by
    have r3_upSlot : read s2 upSlot = some up := by
      simp (disch := decide) only [s2,s1,other,a]
    have r3_80 : read s2 80 = some v2 := by
      simp (disch := decide) only [s2,stored]
    simp (disch := decide) only [execute,source,bind,pure,Option.bind_some,r3_upSlot,r3_80,sum_eq,otherAddress]
    <;> rfl
  let v4 := GuardProduct.run up wp
  let s4 := write s3 40 v4
  have h4 : execute s3 (.mul 40 upSlot wpSlot) = some s4 := by
    have r4_upSlot : read s3 upSlot = some up := by
      simp (disch := decide) only [s3,s2,s1,other,a]
    have r4_wpSlot : read s3 wpSlot = some wp := by
      simp (disch := decide) only [s3,s2,s1,other,b]
    simp (disch := decide) only [execute,source,bind,pure,Option.bind_some,r4_upSlot,r4_wpSlot,otherAddress]
    <;> rfl
  let v5 := GuardProduct.run GuardConstants.slope e
  let s5 := write s4 160 v5
  have h5 : execute s4 (.mul 160 slopeEntry eSlot) = some s5 := by
    have r5_eSlot : read s4 eSlot = some e := by
      simp (disch := decide) only [s4,s3,s2,s1,other,c]
    simp (disch := decide) only [execute,source,bind,pure,Option.bind_some,r5_eSlot,otherAddress]
    <;> rfl
  let v6 := GuardProduct.run v5 v3
  let s6 := write s5 80 v6
  have h6 : execute s5 (.mul 80 160 120) = some s6 := by
    have r6_160 : read s5 160 = some v5 := by
      simp (disch := decide) only [s5,stored]
    have r6_120 : read s5 120 = some v3 := by
      simp (disch := decide) only [s5,s4,s3,other,stored]
    simp (disch := decide) only [execute,source,bind,pure,Option.bind_some,r6_160,r6_120,otherAddress]
    <;> rfl
  let v7 := GuardCarry.sub v4 v6
  let s7 := write s6 0 v7
  have h7 : execute s6 (.sub 0 40 80) = some s7 := by
    have r7_40 : read s6 40 = some v4 := by
      simp (disch := decide) only [s6,s5,s4,other,stored]
    have r7_80 : read s6 80 = some v6 := by
      simp (disch := decide) only [s6,stored]
    simp (disch := decide) only [execute,source,bind,pure,Option.bind_some,r7_40,r7_80,diff_eq,otherAddress]
    <;> rfl
  let v8 := GuardProduct.run v7 v3
  let s8 := write s7 160 v8
  have h8 : execute s7 (.mul 160 0 120) = some s8 := by
    have r8_0 : read s7 0 = some v7 := by
      simp (disch := decide) only [s7,stored]
    have r8_120 : read s7 120 = some v3 := by
      simp (disch := decide) only [s7,s6,s5,s4,s3,other,stored]
    simp (disch := decide) only [execute,source,bind,pure,Option.bind_some,r8_0,r8_120,otherAddress]
    <;> rfl
  let v9 := GuardField.once v8
  let s9 := write (write s8 160 v9) 80 v9
  have h9 : execute s8 (.sq 80 160 1) = some s9 := by
    have r9_160 : read s8 160 = some v8 := by
      simp (disch := decide) only [s8,stored]
    simp (disch := decide) only [execute,source,bind,pure,Option.bind_some,r9_160,otherAddress]
    <;> rfl
  let v10 := GuardProduct.run v9 v3
  let s10 := write s9 40 v10
  have h10 : execute s9 (.mul 40 80 120) = some s10 := by
    have r10_80 : read s9 80 = some v9 := by
      simp (disch := decide) only [s9,stored]
    have r10_120 : read s9 120 = some v3 := by
      simp (disch := decide) only [s9,s8,s7,s6,s5,s4,s3,other,stored]
    simp (disch := decide) only [execute,source,bind,pure,Option.bind_some,r10_80,r10_120,otherAddress]
    <;> rfl
  let v11 :=  v10
  let s11 := write s10 160 v11
  have h11 : execute s10 (.copy 160 40) = some s11 := by
    exact congrArg some (aligned s9 v10)
  let v12 := GuardPower.run v11
  let s12 := write s11 80 v12
  have h12 : execute s11 (.pow 80 160) = some s12 := by
    have r12_160 : read s11 160 = some v11 := by
      simp (disch := decide) only [s11,stored]
    simp (disch := decide) only [execute,source,bind,pure,Option.bind_some,r12_160,otherAddress]
    <;> rfl
  let v13 := GuardField.once v12
  let s13 := write (write s12 80 v13) 160 v13
  have h13 : execute s12 (.sq 160 80 1) = some s13 := by
    have r13_80 : read s12 80 = some v12 := by
      simp (disch := decide) only [s12,stored]
    simp (disch := decide) only [execute,source,bind,pure,Option.bind_some,r13_80,otherAddress]
    <;> rfl
  let v14 := GuardProduct.run v13 v10
  let s14 := write s13 80 v14
  have h14 : execute s13 (.mul 80 160 40) = some s14 := by
    have r14_160 : read s13 160 = some v13 := by
      simp (disch := decide) only [s13,stored]
    have r14_40 : read s13 40 = some v10 := by
      simp (disch := decide) only [s13,s12,s11,s10,other,stored]
    simp (disch := decide) only [execute,source,bind,pure,Option.bind_some,r14_160,r14_40,otherAddress]
    <;> rfl
  let v15 := GuardPack.run v14
  let s15 := put s14 208 v15
  have h15 : execute s14 (.pack 208 80) = some s15 := by
    have r15_80 : read s14 80 = some v14 := by
      simp (disch := decide) only [s14,stored]
    simp (disch := decide) only [execute,source,bind,pure,Option.bind_some,r15_80,otherAddress]
    <;> rfl
  let v16 := GuardPack.run GuardConstants.unit
  let s16 := put s15 160 v16
  have h16 : execute s15 (.pack 160 unitEntry) = some s16 := by
    simp (disch := decide) only [execute,source,bind,pure,otherAddress]
    <;> rfl
  rw [invoke,decoded,Option.bind_some,body]
  rw [next,h1,Option.bind_some]
  rw [next,h2,Option.bind_some]
  rw [next,h3,Option.bind_some]
  rw [next,h4,Option.bind_some]
  rw [next,h5,Option.bind_some]
  rw [next,h6,Option.bind_some]
  rw [next,h7,Option.bind_some]
  rw [next,h8,Option.bind_some]
  rw [next,h9,Option.bind_some]
  rw [next,h10,Option.bind_some]
  rw [next,h11,Option.bind_some]
  rw [next,h12,Option.bind_some]
  rw [next,h13,Option.bind_some]
  rw [next,h14,Option.bind_some]
  rw [next,h15,Option.bind_some]
  rw [next,h16,Option.bind_some]
  rw [eval,Option.map_some]
  simp only [s16,s15,v15,v16,compared,GuardField.finalTest,v14,v13,v12,v11,v10,
    v9,v8,v7,v6,v5,v4,v3,v2,v1]

def arguments (s : Stack) (up wp e : Fp) :=
  write (write (write s upSlot up) wpSlot wp) eSlot e

theorem initialized (s : Stack) (up wp e : Fp) :
    (invoke (arguments s up wp e)).map Prod.snd = some (GuardField.finalTest up wp e) := by
  refine computed (arguments s up wp e) up wp e ?_ ?_ ?_
  all_goals simp (disch := decide) only [arguments,stored,other]

def run (up wp e : Fp) : Bool :=
  ((invoke (arguments (fun _ => 0) up wp e)).map Prod.snd).getD false

private theorem total (x : Option Bool) (y : Bool) (h : x = some y) :
    x.getD false = y := by
  rw [h]
  rfl

theorem exact_run (up wp e : Fp) : run up wp e = GuardField.finalTest up wp e :=
  total ((invoke (arguments (fun _ => 0) up wp e)).map Prod.snd)
    (GuardField.finalTest up wp e) (initialized (fun _ => 0) up wp e)

theorem fromBytes (s : Stack) (up wp e : Fp)
    (a : get s upSlot 40 = bytes up) (b : get s wpSlot 40 = bytes wp)
    (c : get s eSlot 40 = bytes e) :
    (invoke s).map Prod.snd = some (GuardField.finalTest up wp e) :=
  computed s up wp e (by rw [read,a,roundtrip]) (by rw [read,b,roundtrip]) (by rw [read,c,roundtrip])

structure Checked : Prop where
  inputs : initial.map (fun s => (s.reg 0,s.reg 1,s.reg 2,s.reg 31)) =
    some (some upSlot,some wpSlot,some eSlot,some 0)
  program : decode preimage = some body
  memory : ∀ (s : Stack) (u w e : Fp), get s upSlot 40 = bytes u → get s wpSlot 40 = bytes w →
    get s eSlot 40 = bytes e → (invoke s).map Prod.snd = some (GuardField.finalTest u w e)
  result : ∀ u w e, run u w e = GuardField.finalTest u w e

theorem checked : Checked := ⟨caller,decoded,fromBytes,exact_run⟩

end Fastpq.Security.GuardPre
