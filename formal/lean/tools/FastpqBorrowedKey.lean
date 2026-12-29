import FastpqBorrowedLink
import FastpqReturnFrame
import FastpqChallengeInputs

/-! The native verify_borrowed adapter. Reconstruct the overlapping
identity stores, the EQ chain, the verifying-key copy and the five
arguments of the public Graviola wrapper. The constructor supplies the
tag and the two affine coordinates alongside the original key bytes.
KeyMachine.supplies derives this interface from the encoded input. -/
namespace Fastpq.Security.BorrowedKey
open NoritoProof (Bytes)
open ScalarMachine (Caller)
open DecoderRefinement (writeLE little)
open WideStack (Stack get)
open ChallengeStack (word)
open ScalarWords (load value)
open BorrowedLink (borrowed)
set_option maxRecDepth 16384
set_option maxHeartbeats 2300000

/-- SP-relative bytes after STRB, three unaligned STURs and STR.
The last two stores both clear byte 32. -/
def marker (s : Stack) :=
  let zero := fun (m : Stack) (p : Nat) (i : Nat) => if p ≤ i ∧ i < p+8 then 0 else m i
  let s : Stack := fun i => if i = 8 then 1 else s i
  zero (zero (zero (zero s 9) 17) 25) 32

private def zeroed (i : Nat) : UInt8 := if i = 8 then 1 else 0

private theorem initialized (s : Stack) (p n : Nat) (lo : 8 ≤ p) (hi : p+n ≤ 40) :
    get (marker s) p n = get zeroed p n := by
  apply List.map_congr_left
  intro i hi'
  have lt := List.mem_range.mp hi'
  simp only [marker,zeroed]
  split <;> split <;> try omega
  all_goals repeat first | split | omega | rfl

theorem literal (s : Stack) :
    get (marker s) 8 32 = writeLE 32 1 ∧
    word (marker s) 8 = 1 ∧ word (marker s) 16 = 0 ∧ word (marker s) 24 = 0 := by
  simp (disch := decide) only [word,initialized]
  decide +kernel

/-- CCMP when EQ is false loads NZCV = 0. Only Z is live. -/
def ccmp (z : Bool) (a b : UInt64) := z && a == b

def chain (s : Stack) (x9 x10 x13 x8 : UInt64) :=
  let x11 := word (marker s) 8
  let x12 := word (marker s) 16
  let x14 := word (marker s) 24
  let z := x9 == x11
  let z := ccmp z x10 x12
  let z := ccmp z x13 x14
  ccmp z x8 0

theorem compared (s : Stack) (a b c d : UInt64) :
    chain s a b c d = true ↔ value [a,b,c,d] = 1 := by
  obtain ⟨_,first,second,third⟩ := literal s
  simp only [chain,first,second,third,ccmp,Bool.and_eq_true,beq_iff_eq,value,
    ← UInt64.toNat_inj,show (1 : UInt64).toNat = 1 from rfl,show (0 : UInt64).toNat = 0 from rfl]
  omega

def pattern : List Nat :=
  [0x52800028,0x390023e8,0xf80093ff,0xf80113ff,0xf80193ff,0xf90013ff,
   0xa9402aa9,0xa940b3eb,0xa94122ad,0xf9400fee,0xeb0b013f,0xfa4c0140,
   0xfa4e01a0,0xfa5f0100,0x540000e0]

def compareR (s : Stack) (sig : Bytes) : Option Bool :=
  match load 4 (sig.take 32) with
  | [a,b,c,d] => some (chain s a b c d)
  | _ => none

theorem compareR_eq (s : Stack) (sig : Bytes) (n : sig.length = 64) :
    compareR s sig = some (decide (sig.take 32 = writeLE 32 1)) := by
  have width : (sig.take 32).length = 32 := by rw [List.length_take,n]; rfl
  have count := ScalarWords.count 4 (sig.take 32)
  have read := ScalarWords.read 4 (sig.take 32) width
  have same : little (sig.take 32) = 1 ↔ sig.take 32 = writeLE 32 1 := by
    constructor
    · intro h
      have back := (CompactFields.write_little (sig.take 32)).1
      rw [width,h] at back
      exact back.symm
    · intro h
      rw [h];rfl
  unfold compareR
  generalize load 4 (sig.take 32) = xs at count read ⊢
  obtain _|⟨a,_|⟨b,_|⟨c,_|⟨d,_|⟨e,rest⟩⟩⟩⟩⟩ := xs <;>
    simp only [List.length_cons,List.length_nil] at count <;> try omega
  apply congrArg some
  rw [Bool.eq_iff_iff,compared,read,same,decide_eq_true_eq]

def identity (code : List Nat) (sig : Bytes) : Option Bool := do
  guard (sig.length = 64 ∧ (code.drop 18).take 15 = pattern)
  compareR (fun _ => 0) sig

theorem identity_eq (sig : Bytes) (n : sig.length = 64) :
    identity borrowed sig = some (decide (sig.take 32 = writeLE 32 1)) := by
  simp only [identity,n,show (borrowed.drop 18).take 15 = pattern from rfl,
    and_self,guard,↓reduceIte,compareR_eq _ sig n]
  rfl

/-- The adapter first copies the encoded key, then X and then Y. Each
LDP/STP pair handles 32 bytes. X8 points to SP + 112. -/
def copy (s : Stack) (b : Nat) :=
  let t := ContextFrame.move s (b+80) (b+112+64) 32
  let t := ContextFrame.move t (b+16) (b+112) 32
  ContextFrame.move t (b+48) (b+112+32) 32

theorem byte (s : Stack) (b i : Nat) :
    copy s b i = if b+112 ≤ i ∧ i < b+208 then s (i-96) else s i := by
  simp only [copy,ContextFrame.move]
  repeat' split
  all_goals first | omega | (congr 1; omega) | rfl

theorem fields (s : Stack) (b p n : Nat) (lo : b+16 ≤ p) (hi : p+n ≤ b+112) :
    get (copy s b) (p+96) n = get s p n := by
  apply List.map_congr_left
  intro i hi'
  have lt := List.mem_range.mp hi'
  rw [byte]
  split
  · congr 1;omega
  · omega

theorem copied (s : Stack) (b : Nat) :
    get (copy s b) (b+112) 96 = get s (b+16) 96 ∧
    get (copy s b) (b+112) 32 = get s (b+16) 32 ∧
    get (copy s b) (b+144) 32 = get s (b+48) 32 ∧
    get (copy s b) (b+176) 32 = get s (b+80) 32 := by
  exact ⟨fields s b (b+16) 96 (by omega) (by omega),
    fields s b (b+16) 32 (by omega) (by omega),
    fields s b (b+48) 32 (by omega) (by omega),
    fields s b (b+80) 32 (by omega) (by omega)⟩

def base (a : Caller) := a.sp-272

/-- STPs in the adapter prologue, before public_key::validate. -/
def save (a : Caller) (s : Stack) :=
  let b := base a
  let s := ReturnSave.store s (b+208) (a.reg 24,a.reg 23)
  let s := ReturnSave.store s (b+224) (a.reg 22,a.reg 21)
  let s := ReturnSave.store s (b+240) (a.reg 20,a.reg 19)
  ReturnSave.store s (b+256) (a.reg 29,a.reg 30)

/-- Constructor output and other temporary bytes reside below SP+112. -/
def prepared (a : Caller) (s t : Stack) :=
  ReturnSave.scratch (save a s) t (base a) (base a+112)

def transferred (a : Caller) (s t : Stack) := copy (prepared a s t) (base a)

theorem changed (a : Caller) (s t : Stack) (i : Nat) :
    transferred a s t i =
      if base a+112 ≤ i ∧ i < base a+208 then t (i-96)
      else if base a ≤ i ∧ i < base a+112 then t i
      else save a s i := by
  rw [transferred,byte]
  simp only [prepared,ReturnSave.scratch]
  repeat' split
  all_goals first | omega | rfl

theorem region (a : Caller) (s t : Stack) (p n : Nat)
    (lo : base a+16 ≤ p) (hi : p+n ≤ base a+112) :
    get (transferred a s t) (p+96) n = get t p n := by
  rw [transferred,fields _ _ _ _ lo hi]
  apply List.map_congr_left
  intro i mem
  have idx := List.mem_range.mp mem
  rw [prepared,ReturnSave.scratch]
  split <;> first | omega | rfl

theorem external (a : Caller) (s t : Stack) (p n : Nat)
    (out : p+n ≤ base a ∨ a.sp ≤ p) :
    get (transferred a s t) p n = get s p n := by
  have lo := a.low
  have back : base a+272 = a.sp := by unfold base;omega
  have same : get (transferred a s t) p n = get (save a s) p n := by
    apply List.map_congr_left
    intro i mem
    have idx := List.mem_range.mp mem
    rw [changed]
    split <;> first | omega | split <;> first | omega | rfl
  rw [same]
  simp (disch := omega) only [save,ReturnSave.elsewhere]

theorem saved (a : Caller) (s t : Stack) (p : Nat) (hi : base a+208 ≤ p) :
    ReturnSave.load (transferred a s t) p = ReturnSave.load (save a s) p := by
  have same (i : Nat) (h : p ≤ i) :
      get (transferred a s t) i 8 = get (save a s) i 8 := by
    apply List.map_congr_left
    intro j _
    rw [changed]
    split <;> first | omega | split <;> first | omega | rfl
  simp (disch := omega) only [ReturnSave.load,word,same]

def reload (a : Caller) (m : Stack) :=
  (ReturnSave.load m (base a+256),ReturnSave.load m (base a+240),
    ReturnSave.load m (base a+224),ReturnSave.load m (base a+208))

theorem restored (a : Caller) (s t : Stack) :
    reload a (transferred a s t) = ((a.reg 29,a.reg 30),(a.reg 20,a.reg 19),
      (a.reg 22,a.reg 21),(a.reg 24,a.reg 23)) := by
  simp (disch := omega) only [reload,saved]
  simp (disch := omega) only [save,ReturnSave.disjoint,ReturnSave.stored]

/-- X23 stores the signature length and X21 its address. X20 and X19
store the message address and length. X22 supplies the constructor key. -/
structure Held where
  x23 : UInt64
  x21 : UInt64
  x20 : UInt64
  x19 : UInt64
  x22 : UInt64

def hold (a : Caller) : Held := ⟨a.reg 3,a.reg 2,a.reg 4,a.reg 5,a.reg 0⟩

def wrapperArgs (a : Caller) :=
  let h := hold a
  ((base a+112).toUInt64,h.x21,(64 : UInt64),h.x20,h.x19)

/-- SUB, four STPs, ADD FP, the five moves, the constructor argument
moves and checks, the vector copies, wrapper arguments and common exit. -/
def blocks (code : List Nat) : Prop :=
  (code.drop 2).take 11 = [ReturnFrame.subSp 272, ReturnFrame.stpOff 24 23 208,
    ReturnFrame.stpOff 22 21 224,ReturnFrame.stpOff 20 19 240,ReturnFrame.stpOff 29 30 256,
    ReturnFrame.addSp 29 256,0xaa0303f7,0xaa0203f5,0xaa0403f4,0xaa0503f3,0xaa0003f6] ∧
  (code.drop 33).take 6 = [ReturnFrame.addSp 8 8,0xaa1603e0,0x52800401,
    0x9408c472,0x394023e8,0x34000148] ∧
  (code.drop 48).take 13 = [ReturnFrame.addSp 8 112,0xad4287e0,0xad020500,
    0xad4087e0,0xad0387e0,0xad4187e0,0xad010500,ReturnFrame.addSp 0 112,
    0xaa1503e1,0x52800802,0xaa1403e3,0xaa1303e4,0x9408c681] ∧
  (code.drop 40).take 6 = [ReturnFrame.ldpOff 29 30 256,ReturnFrame.ldpOff 20 19 240,
    ReturnFrame.ldpOff 22 21 224,ReturnFrame.ldpOff 24 23 208,ReturnFrame.addSp 31 272,0xd65f03c0]
  deriving Decidable

theorem code : blocks borrowed := by exact ⟨rfl,rfl,rfl,rfl⟩

theorem targets :
    32+borrowed[32]!/32%2^19 = 39 ∧
    38+borrowed[38]!/32%2^19 = 48 ∧
    (borrowed[35]!/32)%65536 = 32 ∧ (borrowed[57]!/32)%65536 = 64 ∧
    (BorrowedLink.high.drop 2).take 4 =
      [ReturnFrame.stpPre 29 30 16,ReturnFrame.addSp 29 0,0xaa0303e2,0xaa0403e3] := by
  exact ⟨rfl,rfl,rfl,rfl,rfl⟩

def invoke (words : List Nat) (a : Caller) (s t : Stack) :
    Option ((UInt64 × UInt64 × UInt64 × UInt64 × UInt64) × Stack) := do
  guard (blocks words)
  let m := prepared a s t
  guard (m (base a+8) = 0)
  return (wrapperArgs a,copy m (base a))

theorem called (a : Caller) (s t : Stack) (tag : t (base a+8) = 0) :
    invoke borrowed a s t =
      some (((base a+112).toUInt64,a.reg 2,(64 : UInt64),a.reg 4,a.reg 5),transferred a s t) := by
  have byte : prepared a s t (base a+8) = 0 := by
    rw [prepared,ReturnSave.scratch]
    split <;> first | exact tag | omega
  simp only [invoke,code,byte,guard,↓reduceIte]
  rfl

/-- Projection of the wrapper's call to the inner verifier. The wrapper
reserves a further 16 bytes for its own frame pointer and link register.
The unused registers are arbitrary in this projection. -/
def inner (a : Caller) (depth : 2848 ≤ a.sp) (other : Nat → UInt64) : Caller :=
  ⟨base a-16,by have align := a.aligned; unfold base;omega,
    by unfold base;omega,by have hi := a.high;unfold base;omega,
    fun r => match r with
    | 0 => (base a+112).toUInt64
    | 1 => (hold a).x21
    | 2 => (hold a).x20
    | 3 => (hold a).x19
    | _ => other r⟩

def outside (a : Caller) (r n : Nat) :=
  (a.reg r).toNat+n ≤ a.sp-2848 ∨ a.sp ≤ (a.reg r).toNat ∧ (a.reg r).toNat+n ≤ 2^64

/-- Valid input lengths, disjoint borrowed slices and constructor result.
The key point and encoding correspondence is supplied by the constructor. -/
structure Inputs (a : Caller) (s t : Stack) (p : SignatureInput.Point)
    (sig key msg : Bytes) : Prop where
  depth : 2848 ≤ a.sp
  keyLength : a.reg 1 = 32
  sigLength : a.reg 3 = 64
  msgLength : (a.reg 5).toNat = 32
  sigOutside : outside a 2 64
  msgOutside : outside a 4 32
  signature : get s (a.reg 2).toNat 64 = sig
  message : get s (a.reg 4).toNat 32 = msg
  keyBytes : get s (a.reg 0).toNat 32 = key
  tag : t (base a+8) = 0
  x : get t (base a+16) 32 = writeLE 32 p.x
  y : get t (base a+48) 32 = writeLE 32 p.y
  encoded : get t (base a+80) 32 = key

structure Receipt (a : Caller) (s t : Stack) (p : SignatureInput.Point)
    (sig key msg : Bytes) (c : Caller) : Prop where
  depth : 2560 ≤ c.sp
  safe : ReturnFrame.SignatureSafe c
  borrow : ChallengeInputs.Borrow c (transferred a s t) sig key msg
  x : get (transferred a s t) (c.reg 0).toNat 32 = writeLE 32 p.x
  y : get (transferred a s t) ((c.reg 0).toNat+32) 32 = writeLE 32 p.y
  original : get (transferred a s t) ((c.reg 0).toNat+64) 32 = get s (a.reg 0).toNat 32
  finalRead : ∀ scratch lr,
    ReturnFrame.readBack c (transferred a s t) scratch lr = sig

theorem handed {a s t p sig key msg} (h : Inputs a s t p sig key msg)
    (other : Nat → UInt64) : Receipt a s t p sig key msg (inner a h.depth other) := by
  let c := inner a h.depth other
  have deep := h.depth
  have high := a.high
  have exact : base a+272 = a.sp := by unfold base;omega
  have stack : c.sp+288 = a.sp := by change base a-16+288 = a.sp; omega
  have room : 2560 ≤ c.sp := by omega
  have key0 : (c.reg 0).toNat = base a+112 := by
    change (base a+112).toUInt64.toNat = _
    simp only [Nat.toUInt64,UInt64.toNat_ofNat']
    apply Nat.mod_eq_of_lt
    change base a+112 < 2^64
    omega
  have sig0 : (c.reg 1).toNat = (a.reg 2).toNat := rfl
  have msg0 : (c.reg 2).toNat = (a.reg 4).toNat := rfl
  have safeSig := h.sigOutside
  have safeMsg := h.msgOutside
  unfold outside at safeSig safeMsg
  have safe : ReturnFrame.SignatureSafe c := by
    unfold ReturnFrame.SignatureSafe
    rw [sig0]
    omega
  have read : get (transferred a s t) (c.reg 1).toNat 64 = sig := by
    rw [sig0,external _ _ _ _ _ (by omega),h.signature]
  have enc : get (transferred a s t) ((c.reg 0).toNat+64) 32 = key := by
    rw [key0]
    exact (region a s t (base a+80) 32 (by omega) (by omega)).trans h.encoded
  refine ⟨room,safe,⟨?_,?_,?_,?_,h.msgLength,read,enc,?_⟩,?_,?_,enc.trans h.keyBytes.symm,?_⟩
  · change 1344 ≤ c.sp
    omega
  · change ChallengeInputs.below c 0 0 96
    rw [ChallengeInputs.below,key0]
    omega
  · change ChallengeInputs.below c 1 0 64
    rw [ChallengeInputs.below,sig0]
    omega
  · change ChallengeInputs.below c 2 0 32
    rw [ChallengeInputs.below,msg0]
    omega
  · change get _ (c.reg 2).toNat 32 = _
    rw [msg0,external _ _ _ _ _ (by omega),h.message]
  · change get _ (c.reg 0).toNat 32 = _
    rw [key0]
    exact (region a s t (base a+16) 32 (by omega) (by omega)).trans h.x
  · change get _ ((c.reg 0).toNat+32) 32 = _
    rw [key0]
    exact (region a s t (base a+48) 32 (by omega) (by omega)).trans h.y
  · intro scratch lr
    exact (ReturnFrame.signature c _ scratch lr room safe).trans read

structure Checked : Prop where
  markerBytes : ∀ s, get (marker s) 8 32 = writeLE 32 1
  exclusion : ∀ sig : Bytes, sig.length = 64 →
    identity borrowed sig = some (decide (sig.take 32 = writeLE 32 1))
  layout : blocks borrowed
  branches : 32+borrowed[32]!/32%2^19 = 39 ∧ 38+borrowed[38]!/32%2^19 = 48
  copy96 : ∀ s b, get (copy s b) (b+112) 96 = get s (b+16) 96
  arguments : ∀ a s t, t (base a+8) = 0 → invoke borrowed a s t =
    some (((base a+112).toUInt64,a.reg 2,(64 : UInt64),a.reg 4,a.reg 5),transferred a s t)
  registers : ∀ a s t, reload a (transferred a s t) = ((a.reg 29,a.reg 30),
    (a.reg 20,a.reg 19),(a.reg 22,a.reg 21),(a.reg 24,a.reg 23))
  nested : ∀ {a s t p sig key msg} (h : Inputs a s t p sig key msg)
    (other : Nat → UInt64), Receipt a s t p sig key msg (inner a h.depth other)

theorem checked : Checked :=
  ⟨fun s => (literal s).1,identity_eq,code,⟨targets.1,targets.2.1⟩,
    fun s b => (copied s b).1,called,restored,fun h => handed h⟩

end Fastpq.Security.BorrowedKey
