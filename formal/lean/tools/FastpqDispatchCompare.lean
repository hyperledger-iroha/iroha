import FastpqDispatchDigestWords
import FastpqDispatchOrigin

/-! Compare the network entrypoint, execution call and signed-transaction
hashes. Each Option has a byte tag and 32 payload bytes. Only the two-Some
path invokes the payload comparison. The public result is independent of
which nonzero W0 the external memcmp returns on a mismatch.

Private stack spills are local variables. The projection assumes valid
input references, separate frames and normal ABI returns. TODO: derive
those conditions, symbol placement and the memcmp contract from a loaded
node and its system library. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn direct_trigger_lifecycle_origin(
-- Rust: crates/iroha_crypto/src/hash.rs::pub struct Hash(
-- Rust: crates/iroha_crypto/src/hash.rs::impl<T> PartialEq for HashOf<T>
namespace Fastpq.Security.DispatchCompare
open DispatchDigestWords
open DispatchCopy (Bytes)
open DispatchNative (destination)
open DispatchCapture (target)
open SourceAdmission (Hash)
set_option maxHeartbeats 550000
set_option maxRecDepth 8192

inductive Kind where
  | network | call | tx

def Kind.neCode : Kind → List Nat
  | .network => entryNe | .call => callNe | .tx => txNe

def Kind.eqCode : Kind → List Nat
  | .network => entryEq | .call => callEq | .tx => txEq

def Kind.hashCode : Kind → List Nat
  | .network => entryBytes | .call => callBytes | .tx => txBytes

def read (m : Bytes) (p : Nat) : Hash := Vector.ofFn fun i => m (p+i.val)

def Rep (m : Bytes) (p : Nat) : Option Hash → Prop
  | none => m p = 0
  | some h => m p = 1 ∧ read m (p+1) = h

abbrev Memcmp := Bytes → Nat → Bytes → Nat → Nat → UInt32

/-- Only the zero flag after SUBS W8,W0,#0 is observed. -/
def Contract (cmp : Memcmp) : Prop :=
  ∀ m p s q, cmp m p s q 32 = 0 ↔ ∀ i, i < 32 → m (p+i) = s (q+i)

def compareBytes : Memcmp := fun m p s q n =>
  if (List.range n).all (fun i => m (p+i) == s (q+i)) then 0 else 1

theorem compare_ok : Contract compareBytes := by
  intro m p s q
  simp [compareBytes,List.all_eq_true]

/-- MOV W8,#32 and MOV X2,X8 pass the count. CSET EQ converts the
32-bit return word to a single bit. -/
def hashEq (cmp : Memcmp) (k : Kind) (m : Bytes) (p : Nat) (s : Bytes) (q : Nat) :
    Option Bool := do
  let ws := k.hashCode
  guard (ws == [0xa9bf7bfd,0x910003fd,0x52800408,0xaa0803e2,0x94000000,
    0x71000008,0x1a9f17e0,0xa8c17bfd,0xd65f03c0])
  let count := ws[2]! / 32 % 65536
  return decide (cmp m p s q count = 0)

theorem hash_ok {cmp : Memcmp} (ok : Contract cmp) (k : Kind) (m : Bytes) (p : Nat)
    (s : Bytes) (q : Nat) :
    hashEq cmp k m p s q = some (decide (read m p = read s q)) := by
  have bytes : cmp m p s q 32 = 0 ↔ read m p = read s q := by
    rw [ok]
    constructor
    · intro same
      apply Vector.ext
      intro i hi
      simp only [read,Vector.getElem_ofFn,same i hi]
    · intro eq i hi
      have e := congrArg (fun h : Hash => h[i]) eq
      simpa only [read,Vector.getElem_ofFn] using e
  have result : hashEq cmp k m p s q = some (decide (cmp m p s q 32 = 0)) := by
    cases k <;> rfl
  rw [result,decide_eq_decide.mpr bytes]

/-- Both TBNZ displacements are forward. Their fall-through paths use B. -/
private def testTag (ws : List Nat) (i : Nat) (v : UInt8) : Option Nat := do
  let w ← ws[i]?
  let b ← ws[i+1]?
  guard (w / 2^19 = 0x6e0 ∧ w % 32 = 8 ∧ b / 2^26 = 5)
  if v.toNat % 2 = 1 then return i + w / 32 % 2^14
  return destination ((i+1)*4) b / 4

/-- All three result spills join at LDURB [FP,-1], AND W0,W8,#1. -/
private def finish (ws : List Nat) (i : Nat) (bit : Bool) : Option Bool := do
  let b ← ws[i]?
  guard (b / 2^26 = 5 ∧ destination (4*i) b = 4*18)
  guard ((ws.drop 18).take 5 == [0x385ff3a8,0x12000100,0xa9427bfd,0x9100c3ff,0xd65f03c0])
  return decide (bit.toNat % 256 % 2 = 1)

/-- Slots 8 and 16 hold the input pointers. The None arm checks only
the other tag with ANDS/CSET. Both payload pointers advance by one in
the Some/Some arm before the hash call. -/
def optionEq (cmp : Memcmp) (k : Kind) (m : Bytes) (p : Nat) (s : Bytes) (q : Nat) :
    Option Bool := do
  let ws := k.eqCode
  guard (ws.take 6 == [0xd100c3ff,0xa9027bfd,0x910083fd,0xf90007e0,0xf9000be1,0x39400008])
  let slot8 := p
  let slot16 := q
  let pc ← testTag ws 6 (m p)
  if pc = 12 then
    guard ((ws.drop pc).take 5 == [0xf9400be8,0x39400108,0xf2400108,0x1a9f17e8,0x381ff3a8])
    return ← finish ws 17 (decide ((s slot16).toNat % 2 = 0))
  guard (pc = 8 ∧ (ws.drop pc).take 2 = [0xf9400be8,0x39400108])
  let next ← testTag ws 10 (s slot16)
  if next = 30 then
    guard (ws[next]? = some 0x381ff3bf)
    return ← finish ws 31 false
  guard (next = 23 ∧ (ws.drop next).take 6 =
    [0xf9400be8,0xf94007e9,0x91000520,0x91000501,0x94000000,0x381ff3a0])
  let x0 := slot8 + ws[25]! / 1024 % 4096
  let x1 := slot16 + ws[26]! / 1024 % 4096
  finish ws 29 (← hashEq cmp k m x0 s x1)

variable {m s : Bytes} {p q : Nat} {a b : Option Hash}

/-- With either tag absent, no fact about memcmp or the absent payload is needed. -/
theorem absent (cmp : Memcmp) (k : Kind) (left : Rep m p a) (right : Rep s q b)
    (missing : a = none ∨ b = none) :
    optionEq cmp k m p s q = some (decide (a = b)) := by
  cases a <;> cases b <;> simp only [Rep] at left right
  · simp only [optionEq,left,right]
    cases k <;> rfl
  · simp only [optionEq,left,right.1]
    cases k <;> rfl
  · simp only [optionEq,left.1,right]
    cases k <;> rfl
  · simp at missing

theorem option_ok {cmp : Memcmp} (ok : Contract cmp) (k : Kind)
    (left : Rep m p a) (right : Rep s q b) :
    optionEq cmp k m p s q = some (decide (a = b)) := by
  cases a <;> cases b
  · exact absent cmp k left right (.inl rfl)
  · exact absent cmp k left right (.inl rfl)
  · exact absent cmp k left right (.inr rfl)
  · have both : optionEq cmp k m p s q =
        (hashEq cmp k m (p+1) s (q+1)).bind (finish k.eqCode 29) := by
      simp only [optionEq,left.1,right.1]
      cases k <;> rfl
    rw [both,hash_ok ok,left.2,right.2,Option.bind_some]
    simp only [Option.some.injEq]
    rename_i x y
    by_cases h : x = y <;> simp [h] <;> cases k <;> rfl

/-- The default PartialEq::ne implementation flips bit zero of the
canonical W0 returned by PartialEq::eq. -/
def neWith (cmp : Memcmp) (k : Kind) (m : Bytes) (p : Nat) (s : Bytes) (q : Nat) :
    Option Bool := do
  guard (k.neCode == [0xa9bf7bfd,0x910003fd,0x94000000,0x52000000,0xa8c17bfd,0xd65f03c0])
  (optionEq cmp k m p s q).map Bool.not

theorem ne_contract {cmp : Memcmp} (ok : Contract cmp) (k : Kind)
    (left : Rep m p a) (right : Rep s q b) :
    neWith cmp k m p s q = some (decide (a ≠ b)) := by
  have call : neWith cmp k m p s q = (optionEq cmp k m p s q).map Bool.not := by
    cases k <;> rfl
  rw [call,option_ok ok k left right]
  simp

def ne (kind : Kind) (m : Bytes) (p : Nat) (stack : Bytes) (q : Nat) : Option Bool :=
  neWith compareBytes kind m p stack q

theorem ne_ok {m p stack q a b} (k : Kind) (left : Rep m p a) (right : Rep stack q b) :
    ne k m p stack q = some (decide (a ≠ b)) :=
  ne_contract compare_ok k left right

def Fits (pc dst : Nat) : Prop :=
  pc % 4 = 0 ∧ dst % 4 = 0 ∧ dst < pc + 2^27 ∧ pc ≤ dst + 2^27

private theorem lands {ws : List Nat} {i : Nat} (bl : ws[i]? = some 0x94000000)
    (pc dst : Nat) : target pc ws i dst = some dst ↔ Fits (pc+4*i) dst := by
  simp only [target,bl,bind,pure,Option.bind_some,DispatchNative.relocate,Fits,Bool.and_eq_true,
    beq_iff_eq,Nat.blt_eq,Nat.ble_eq,show (2:Nat)^27 = 134217728 from rfl,
    show (2:Nat)^28 = 268435456 from rfl,show (2:Nat)^26 = 67108864 from rfl]
  split
  · simp only [Option.bind_some,Option.some.injEq,destination,Nat.blt_eq,
      show (2:Nat)^27 = 134217728 from rfl,show (2:Nat)^28 = 268435456 from rfl,
      show (2:Nat)^26 = 67108864 from rfl]
    split <;> omega
  · rename_i bad
    simp only [Option.bind_none,reduceCtorEq,false_iff]
    rintro ⟨a,b,c,d⟩
    exact bad ⟨⟨⟨⟨trivial,a⟩,b⟩,c⟩,d⟩

def Linked (k : Kind) (n e h stub : Nat) : Prop :=
  target n k.neCode 2 e = some e ∧ target e k.eqCode 27 h = some h ∧
    target h k.hashCode 4 stub = some stub

theorem linked (k : Kind) (n e h stub : Nat) :
    Linked k n e h stub ↔ Fits (n+8) e ∧ Fits (e+108) h ∧ Fits (h+16) stub := by
  have a : k.neCode[2]? = some 0x94000000 := by cases k <;> rfl
  have b : k.eqCode[27]? = some 0x94000000 := by cases k <;> rfl
  have c : k.hashCode[4]? = some 0x94000000 := by cases k <;> rfl
  rw [Linked,lands a,lands b,lands c]

/-- Two raw cross-member pairs exceed the signed range. The example
places the model4 and model1 text at distinct bases, keeping all offsets
within each member. All three hash functions share one memcmp stub. -/
def Edges : Prop :=
  (∀ k n e h stub, Linked k n e h stub ↔
    Fits (n+8) e ∧ Fits (e+108) h ∧ Fits (h+16) stub) ∧
  target txNePC txNe 2 txEqPC = none ∧ target entryEqPC entryEq 27 entryBytesPC = none ∧
  Linked .network entryNePC entryEqPC (0xc000000+entryBytesPC) 0xd000000 ∧
  Linked .call (0xb000000+callNePC) (0xb000000+callEqPC) (0xc000000+callBytesPC) 0xd000000 ∧
  Linked .tx txNePC (0xb000000+txEqPC) (0xc000000+txBytesPC) 0xd000000

theorem edges : Edges := by
  refine ⟨linked, rfl, rfl, ?_⟩
  simp only [linked,Fits]
  decide +kernel

#print axioms compare_ok
#print axioms hash_ok
#print axioms absent
#print axioms option_ok
#print axioms ne_contract
#print axioms ne_ok
#print axioms linked
#print axioms edges
end Fastpq.Security.DispatchCompare
