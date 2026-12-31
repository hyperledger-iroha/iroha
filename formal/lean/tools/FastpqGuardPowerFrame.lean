import FastpqGuardLeafFrame

/-! The opening eight and closing five words of pow58 on an absolute
byte stack. The base is SP after allocating 496 bytes. PC is the start
of the routine, so the same word stream may be placed at any address.
Stack addresses and PC use the natural-number model of GuardSave.
The subtraction in X21 wraps at 64 bits. The interior may modify all
registers and any bytes outside the three saved pairs. -/
namespace Fastpq.Security.GuardPowerFrame
open WideStack (Stack get)
open GuardSave (Bank CPU Op set)
open GuardText (pow58 pow58Entry)
open ReturnSave (store load)
open DecoderRefinement (writeLE)
set_option maxRecDepth 16384
set_option maxHeartbeats 600000

/-- SUB Xd, Xn, #imm12, unshifted, neither operand SP. -/
def decodeSub (w : Nat) : Option (Nat × Nat × Nat) :=
  let d := w%32
  let n := w/32%32
  if w/2^22 = 0xd1000000/2^22 ∧ d < 31 ∧ n < 31 then
    some (d,n,w/1024%4096)
  else none

theorem unique (w : Nat) : decodeSub w = some (21,29,120) ↔ w = 0xd101e3b5 := by
  constructor
  · intro h
    simp only [decodeSub] at h
    split at h
    · simp only [Option.some.injEq,Prod.mk.injEq] at h
      omega
    · contradiction
  · rintro rfl; rfl

def subStep (s : CPU) (args : Nat × Nat × Nat) : CPU :=
  let (d,n,k) := args
  {s with pc := s.pc+4, reg := set s.reg d (s.reg n - k.toUInt64)}

def opening : List Op :=
  [.subSP 496,.stp 22 21 448,.stp 20 19 464,.stp 29 30 480,.addSP 29 480,
    .mov 19 0,.mov 20 8]

def closing : List Op :=
  [.ldp 29 30 480,.ldp 20 19 464,.ldp 22 21 448,.addSP 31 496,.ret 30]

structure Linked : Prop where
  size : pow58.length = 130
  head : (pow58.take 7).mapM GuardSave.decode = some opening
  pointer : pow58[7]?.bind decodeSub = some (21,29,120)
  tail : (pow58.drop 125).mapM GuardSave.decode = some closing

theorem sites : Linked := ⟨rfl,rfl,rfl,rfl⟩

def save (s : Stack) (base : Nat) (r : Bank) : Stack :=
  let a := store s (base+448) (r 22,r 21)
  let b := store a (base+464) (r 20,r 19)
  store b (base+480) (r 29,r 30)

theorem outside (s : Stack) (base : Nat) (r : Bank) (i : Nat)
    (h : i < base+448 ∨ base+496 ≤ i) : save s base r i = s i := by
  simp (disch := simp only [CompactFields.width]; omega) only
    [save,ReturnSave.store,ChallengeStack.pair,WideStack.outside]

private theorem joined (s : Stack) (p n k : Nat) :
    get s p (n+k) = get s p n ++ get s (p+n) k := by
  unfold WideStack.get
  rw [List.range_add,List.map_append,List.map_map]
  simp only [Function.comp_def,Nat.add_assoc]

private theorem storedBytes (s : Stack) (p : Nat) (x y : UInt64) :
    get (store s p (x,y)) p 16 = writeLE 8 x.toNat ++ writeLE 8 y.toNat := by
  have adjacent := (KeyStoreOps.adjacent s p (writeLE 8 x.toNat) (writeLE 8 y.toNat)).1
  rw [CompactFields.width] at adjacent
  rw [ReturnSave.store,ChallengeStack.pair,adjacent]
  exact AffineFrame.read _ _ _ _ (by simp only [List.length_append,CompactFields.width])

/-- The 48 bytes between the last local slot and the caller's SP. -/
theorem bytes (s : Stack) (base : Nat) (r : Bank) :
    get (save s base r) (base+448) 48 =
      [22,21,20,19,29,30].flatMap (fun i => writeLE 8 (r i).toNat) := by
  rw [joined _ _ 16 32,joined _ _ 16 16]
  simp (disch := omega) only [save,ReturnSave.elsewhere,
    show base+448+16 = base+464 from rfl,show base+464+16 = base+480 from rfl,
    storedBytes,List.flatMap_cons,List.flatMap_nil,List.append_nil,List.append_assoc]

def active (r : Bank) (base : Nat) : Bank :=
  let t := set (set (set r 29 (base+480).toUInt64) 19 (r 0)) 20 (r 8)
  set t 21 (base+360).toUInt64

def reload (last r : Bank) : Bank :=
  let a := set (set last 29 (r 29)) 30 (r 30)
  let b := set (set a 20 (r 20)) 19 (r 19)
  set (set b 22 (r 22)) 21 (r 21)

def enterAt (s : Stack) (base pc : Nat) (r : Bank) : Option CPU := do
  let t ← GuardSave.run ⟨base+496,pc,r,s⟩ (pow58.take 7)
  (pow58[7]?.bind decodeSub).map (subStep t)

def leaveAt (m : Stack) (base pc : Nat) (last : Bank) : Option CPU :=
  GuardSave.run ⟨base,pc+4*125,last,m⟩ (pow58.drop 125)

def enter (s : Stack) (base slide : Nat) (r : Bank) : Option CPU :=
  enterAt s base (slide+pow58Entry) r

def leave (m : Stack) (base slide : Nat) (last : Bank) : Option CPU :=
  leaveAt m base (slide+pow58Entry) last

private theorem subOffset (base : Nat) :
    (base+480).toUInt64 - (120 : Nat).toUInt64 = (base+360).toUInt64 := by
  change UInt64.ofNat ((base+360)+120) - UInt64.ofNat 120 = UInt64.ofNat (base+360)
  rw [UInt64.ofNat_add (base+360) 120,UInt64.add_sub_cancel]

theorem enteredAt (s : Stack) (base pc : Nat) (r : Bank) :
    enterAt s base pc r = some ⟨base,pc+4*8,active r base,save s base r⟩ := by
  rw [enterAt,GuardSave.run,sites.head,sites.pointer]
  simp only [Option.map_some,bind,Option.bind_some,opening,List.foldl_cons,List.foldl_nil,
    GuardSave.step,Nat.add_sub_cancel,show (29 : Nat) ≠ 31 by decide,↓reduceIte]
  change some (CPU.mk base (pc+4*8)
    (set (set (set (set r 29 (base+480).toUInt64) 19 (r 0)) 20 (r 8)) 21
      ((base+480).toUInt64 - (120 : Nat).toUInt64)) (save s base r)) = _
  rw [subOffset]
  rfl

theorem entered (s : Stack) (base slide : Nat) (r : Bank) :
    enter s base slide r = some ⟨base,slide+pow58Entry+4*8,active r base,save s base r⟩ :=
  enteredAt s base (slide+pow58Entry) r

theorem active_values (r : Bank) (base : Nat) :
    active r base 19 = r 0 ∧ active r base 20 = r 8 ∧
    active r base 21 = (base+360).toUInt64 ∧ active r base 29 = (base+480).toUInt64 ∧
    ∀ i, i ≠ 19 → i ≠ 20 → i ≠ 21 → i ≠ 29 → active r base i = r i := by
  refine ⟨rfl,rfl,rfl,rfl,?_⟩
  intro i a b c d
  simp only [active,GuardSave.set,a,b,c,d,↓reduceIte]

/-- On a frame contained below the 64-bit limit, neither address wraps.
A 16-byte aligned caller SP gives a 16-byte aligned frame and FP. -/
theorem addresses (r : Bank) (base : Nat)
    (fits : base+496 < 2^64) (align : (base+496)%16 = 0) :
    (active r base 21).toNat = base+360 ∧ (active r base 29).toNat = base+480 ∧
    base%16 = 0 ∧ (base+480)%16 = 0 := by
  have exactAddr (x : Nat) (h : x < 2^64) : x.toUInt64.toNat = x := by
    rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt h]
  exact ⟨exactAddr (base+360) (by omega),exactAddr (base+480) (by omega),by omega,by omega⟩

theorem restored (last r : Bank) :
    reload last r 19 = r 19 ∧ reload last r 20 = r 20 ∧ reload last r 21 = r 21 ∧
    reload last r 22 = r 22 ∧ reload last r 29 = r 29 ∧ reload last r 30 = r 30 ∧
    ∀ i, i ≠ 19 → i ≠ 20 → i ≠ 21 → i ≠ 22 → i ≠ 29 → i ≠ 30 →
      reload last r i = last i := by
  refine ⟨rfl,rfl,rfl,rfl,rfl,rfl,?_⟩
  intro i a b c d e f
  simp only [reload,GuardSave.set,a,b,c,d,e,f,↓reduceIte]

private theorem kept (s m : Stack) (base p : Nat)
    (h : ∀ i, base+448 ≤ i → i < base+496 → m i = s i)
    (lo : base+448 ≤ p) (hi : p+16 ≤ base+496) : load m p = load s p := by
  have word (a : Nat) (a0 : p ≤ a) (a1 : a+8 ≤ p+16) : get m a 8 = get s a 8 := by
    apply List.map_congr_left
    intro j hj
    have b := List.mem_range.mp hj
    exact h _ (by omega) (by omega)
  simp (disch := omega) only [ReturnSave.load,ChallengeStack.word,word]

theorem recovered (s m : Stack) (base : Nat) (r : Bank)
    (h : ∀ i, base+448 ≤ i → i < base+496 → m i = save s base r i) :
    load m (base+480) = (r 29,r 30) ∧ load m (base+464) = (r 20,r 19) ∧
    load m (base+448) = (r 22,r 21) := by
  simp (disch := omega) only [kept _ _ _ _ h,save,ReturnSave.stored,ReturnSave.disjoint,and_self]

theorem returnedAt (s m : Stack) (base pc : Nat) (r last : Bank)
    (h : ∀ i, base+448 ≤ i → i < base+496 → m i = save s base r i) :
    leaveAt m base pc last = some ⟨base+496,(r 30).toNat,reload last r,m⟩ := by
  obtain ⟨fp,mid,lo⟩ := recovered s m base r h
  rw [leaveAt,GuardSave.run,sites.tail]
  simp only [Option.map_some,closing,List.foldl_cons,List.foldl_nil,GuardSave.step,fp,mid,lo]
  rfl

theorem returned (s m : Stack) (base slide : Nat) (r last : Bank)
    (h : ∀ i, base+448 ≤ i → i < base+496 → m i = save s base r i) :
    leave m base slide last = some ⟨base+496,(r 30).toNat,reload last r,m⟩ :=
  returnedAt s m base (slide+pow58Entry) r last h

#print axioms unique
#print axioms sites
#print axioms outside
#print axioms bytes
#print axioms addresses
#print axioms enteredAt
#print axioms entered
#print axioms active_values
#print axioms restored
#print axioms recovered
#print axioms returnedAt
#print axioms returned
end Fastpq.Security.GuardPowerFrame
