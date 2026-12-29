import FastpqGroupVariable

/-! Setup of the inlined Graviola bignum_inv_p25519. The input is the
accumulator's Z coordinate at SP + 224. The four consecutive 32-byte
slots hold the modulus, reduced Z, zero and the correction for ten
rounds of 59 steps. X20 points to the eventual result at SP + 288. -/
namespace Fastpq.Security.InvSetup
open GroupScan (Field Pair unpack zero)
open GroupWords (Fits)
open GroupFold (Pending Ready low63 total)
open GroupLookup (Stack)
open GroupVariable (field)
open GroupText (text entry)
open IteratorMapping (Process)
open SignatureInput (prime)
set_option maxRecDepth 16384
set_option maxHeartbeats 1200000
set_option exponentiation.threshold 1024

def code : List Nat := [
  0x910483e0,0x910383e1,0xaa0003f4,0x9280024a,0x9280000b,0xa9002fea,
  0x92f0000c,0xa90133eb,0xa9400c22,0xa9411424,0xd2800267,0xd37ffca6,
  0x9b061ce6,0xab060042,0xba1f0063,0xba1f0084,0xb24100a5,0xba1f00a5,
  0x9a9f30e6,0xeb060042,0xfa1f0063,0xfa1f0084,0xda1f00a5,0x9240f8a5,
  0xa9020fe2,0xa90317e4,0xa9047fff,0xa9057fff,0xd284132a,0xf2aea04a,
  0xf2d3c46a,0xf2f41f2a,0xd284b2ab,0xf2a3a26b,0xf2d1e7eb,0xf2f518cb,
  0xd28a484c,0xf2a0b58c,0xf2d1270c,0xf2ed8d8c,0xd280c2ad,0xf2a82eed,
  0xf2c1164d,0xf2e4ecad,0xa9062fea,0xa90737ec,0xd2800155,0xd2800036,
  0x1400010b]

def matchesCode (words : List Nat) : Prop :=
  (words.drop 1098).take 49 = code
  deriving Decidable

theorem sites : matchesCode text ∧ code.length = 49 := ⟨rfl,rfl⟩

def op (i : Nat) := code[i]?.getD 0

def offset (i : Nat) := op i/1024%4096

def displacement (i : Nat) := 8*(op i/32768%128)

def immediate (i : Nat) := op i/32%65536

def shifted (i : Nat) := immediate i * 2^(16*(op i/2^21%4))

/-- The three MOVN instructions complement their shifted immediate. -/
def modulus : Field :=
  let x10 := 2^64-1-shifted 3
  let x11 := 2^64-1-shifted 4
  let x12 := 2^64-1-shifted 6
  ((x10,x11),(x11,x12))

/-- MOVZ then three MOVKs to disjoint 16-bit slices. -/
def limb (i : Nat) := shifted i + shifted (i+1) + shifted (i+2) + shifted (i+3)

def seedWords : Field := ((limb 28,limb 32),(limb 36,limb 40))
def seed : Nat := unpack seedWords

theorem literals : Fits modulus ∧ unpack modulus = prime ∧ Fits seedWords ∧
    seed < prime ∧ immediate 10 = 19 := by
  unfold Fits
  decide +kernel

theorem scale : (seed*2^590)%prime = 1 := by decide +kernel

/-- X6 gets 19 times the former top bit plus 19. ORR replaces that bit
with one while leaving the carry from X4 live for the final ADCS. -/
def addTop (a : Field) : Field × Nat :=
  let x7 := immediate 10
  let x6 := a.2.2 >>> 63
  let x6 := (x7*x6+x7)%2^64
  let x5 := a.2.2 ||| 2^63
  GroupLinear.sum (a.1,(a.2.1,x5)) (GroupLinear.low x6)

def normalize (a : Field) : Field :=
  let t := addTop a
  GroupReduce.correctTop t.1 t.2

/-- The low 255 bits and the outgoing high bit form a special case of
the field product's last reduction pass. Both middle carries are zero. -/
def pending (a : Field) : Pending :=
  ⟨(a.1,(a.2.1,low63 a.2.2)),0,0,a.2.2 >>> 63⟩

theorem splitTop (a : Field) (ha : Fits a) :
    Ready (pending a) ∧ total (pending a) + prime*(pending a).q = unpack a := by
  obtain ⟨h0,h1,h2,h3⟩ := ha
  have top : low63 a.2.2 < 2^63 := by rw [GroupFold.mask]; omega
  refine ⟨⟨⟨h0,h1,h2,Nat.lt_trans top (by decide)⟩,top,show 0 < 38 by decide,show 0 < 38 by decide,?_⟩,?_⟩
  all_goals
    simp only [pending,total,unpack,GroupFold.mask,Nat.shiftRight_eq_div_pow,prime]
    omega

theorem chain (a : Field) (ha : Fits a) :
    addTop a = GroupReduce.accumulate true (pending a) := by
  simp only [addTop,GroupReduce.accumulate,pending,literals.2.2.2.2,
    GroupReduce.overwrite _ ha.2.2.2,↓reduceIte]
  rfl

theorem output (a : Field) (ha : Fits a) :
    Fits (normalize a) ∧ unpack (normalize a) = unpack a%prime := by
  obtain ⟨ready,eq⟩ := splitTop a ha
  have small : total (pending a) < 2*prime :=
    Nat.lt_trans (GroupFold.tight ready) (by decide)
  obtain ⟨fit,c,value⟩ := GroupReduce.accumulated true _ ready
  obtain ⟨ok,result⟩ := GroupReduce.correction _ _ _ fit c small value
  rw [normalize,chain a ha]
  refine ⟨ok,result.trans ?_⟩
  rw [← eq,Nat.add_mul_mod_self_left]

theorem normalized (a : Field) (ha : Fits a) :
    unpack (normalize a) = unpack a % prime := (output a ha).2

/-- SP-relative offsets for ADD and the paired loads and stores. All
displacements in this block are nonnegative. The branch skips the update
of the preceding round and goes straight to the first digit batch. -/
theorem addresses :
    offset 0 = 288 ∧ offset 1 = 224 ∧
    [5,7,8,9,24,25,26,27,44,45].map displacement = [0,16,0,16,32,48,64,80,96,112] ∧
    immediate 46 = 10 ∧ immediate 47 = 1 ∧ 1146 + op 48%2^26 = 1413 := by
  decide +kernel

def stp (s : Stack) (i : Nat) (v : Pair) : Stack := fun j =>
  let atSP := displacement i
  if j = atSP then v.1 else if j = atSP+8 then v.2 else s j

def beginStack (s : Stack) := stp (stp s 5 modulus.1) 7 modulus.2

def input (s : Stack) : Field :=
  let x1 := offset 1
  let t := beginStack s
  (GroupVariable.pair t (x1+displacement 8),GroupVariable.pair t (x1+displacement 9))

theorem source (s : Stack) :
    input s = field s 224 ∧ input s = (GroupVariable.load s 160).z := ⟨rfl,rfl⟩

structure State where
  stack : Stack
  x20 : Nat
  x21 : Nat
  x22 : Nat
  pc : Nat

/-- The eight STPs use the same consecutive field layout as the variable
table entry. Translate that store's origin from SP + 288 to SP. -/
def fill (s : Stack) (a b c d : Field) : Stack := fun j =>
  GroupVariable.store (fun i => s (i-288)) ⟨a,b,c,d⟩ (j+288)

private theorem filled (s : Stack) (a b c d : Field) :
    let t := fill s a b c d
    field t 0 = a ∧ field t 32 = b ∧ field t 64 = c ∧ field t 96 = d ∧
    GroupVariable.load t 160 = GroupVariable.load s 160 :=
  ⟨rfl,rfl,rfl,rfl,rfl⟩

def run (s : Stack) : State :=
  ⟨fill s modulus (normalize (input s)) zero seedWords,offset 0,immediate 46,immediate 47,
    1146+op 48%2^26⟩

theorem slots (s : Stack) :
    field (run s).stack 0 = modulus ∧
    field (run s).stack 32 = normalize (field s 224) ∧
    field (run s).stack 64 = zero ∧
    field (run s).stack 96 = seedWords ∧
    GroupVariable.load (run s).stack 160 = GroupVariable.load s 160 ∧
    (run s).x20 = 288 ∧ (run s).x21 = 10 ∧ (run s).x22 = 1 ∧ (run s).pc = 1413 := by
  obtain ⟨a,b,c,d,e⟩ := filled s modulus (normalize (input s)) zero seedWords
  exact ⟨a,b.trans (congrArg normalize (source s).1),c,d,e,rfl,rfl,rfl,rfl⟩

theorem frame (s : Stack) (j : Nat) (hj : 128 ≤ j) :
    (run s).stack j = s j := by
  have h := (GroupVariable.stored (fun i => s (i-288))
    ⟨modulus,normalize (input s),zero,seedWords⟩).2 (j+288) (.inr (by omega))
  rw [Nat.add_sub_cancel] at h
  exact h

def execute (m : Process) (slide : Nat) (s : Stack) : Option State := do
  let ws ← ContextLink.words m (slide+entry) 5546
  guard (matchesCode ws)
  return run s

theorem fetch {m : Process} {slide : Nat} (h : GroupLink.Mapped m slide)
    (v : ScalarLink.Valid slide) (s : Stack) :
    execute m slide s = some (run s) := by
  simp only [execute,GroupLink.group h v,bind,Option.bind_some,guard,sites.1,↓reduceIte,pure]

/-- PC counts instruction words from GroupText.entry. X20 is relative
to SP. The accumulator and its result buffer survive the eight stores. -/
def Initialized (s : Stack) (t : State) : Prop :=
  t.x20 = 288 ∧ t.x21 = 10 ∧ t.x22 = 1 ∧ t.pc = 1413 ∧
  unpack (field t.stack 0) = prime ∧
  unpack (field t.stack 32) = unpack (field s 224)%prime ∧
  unpack (field t.stack 64) = 0 ∧ unpack (field t.stack 96) = seed ∧
  Fits (field t.stack 0) ∧ Fits (field t.stack 32) ∧
  Fits (field t.stack 64) ∧ Fits (field t.stack 96) ∧
  GroupVariable.load t.stack 160 = GroupVariable.load s 160 ∧
  ∀ j, 128 ≤ j → t.stack j = s j

theorem initialized (s : Stack) (ha : Fits (field s 224)) : Initialized s (run s) := by
  obtain ⟨a,b,c,d,e,x20,x21,x22,pc⟩ := slots s
  obtain ⟨fm,m,fs,_⟩ := literals
  obtain ⟨ok,value⟩ := output _ ha
  have z : Fits zero := by unfold Fits; decide
  unfold Initialized
  rw [a,b,c,d]
  exact ⟨x20,x21,x22,pc,m,value,rfl,rfl,fm,ok,z,fs,e,frame s⟩

def Checked : Prop :=
  matchesCode text ∧ code.length = 49 ∧
  offset 0 = 288 ∧ offset 1 = 224 ∧
  [5,7,8,9,24,25,26,27,44,45].map displacement = [0,16,0,16,32,48,64,80,96,112] ∧
  seed < prime ∧ (seed*2^590)%prime = 1 ∧
  (∀ a, Fits a → Fits (normalize a) ∧ unpack (normalize a) = unpack a%prime) ∧
  ∀ m slide, GroupLink.Mapped m slide → ScalarLink.Valid slide →
  ∀ s, Fits (field s 224) → execute m slide s = some (run s) ∧ Initialized s (run s)

theorem checked : Checked :=
  ⟨sites.1,sites.2,addresses.1,addresses.2.1,addresses.2.2.1,literals.2.2.2.1,
    scale,output,fun _ _ h v s ha => ⟨fetch h v s,initialized s ha⟩⟩

end Fastpq.Security.InvSetup
