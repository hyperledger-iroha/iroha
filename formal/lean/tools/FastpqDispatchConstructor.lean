import FastpqDispatchFee
import FastpqDispatchCopy

/-! ExecutionFeeInput::new and transaction on the retained arm64 object.
Interpret the constructor and both local initializer bodies over one byte
memory. A Q transfer carries two adjacent 64-bit words. The three imported
memcpy calls have the forward byte-copy semantics of DispatchCopy and may
clobber caller-saved registers. Arbitrary initial bytes include padding.
TODO: connect the projected addressing and memcpy operations to live
allocations, Rust initialization and the loaded code of the imports. -/

-- Rust: crates/iroha_core/src/executor.rs::pub(crate) fn new(transaction: &'a SignedTransaction)
-- Rust: crates/iroha_core/src/executor.rs::pub(crate) fn transaction(&self) -> &'a SignedTransaction
namespace Fastpq.Security.DispatchConstructor
open DispatchCapture
open DispatchCopy
set_option maxRecDepth 16384
set_option maxHeartbeats 750000

structure Cpu where
  reg : Heap
  mem : Bytes
  sp : Nat
  lo : Nat := 0
  hi : Nat := 0
  valid : Bool := true

def put (m : Cpu) (d x : Nat) : Cpu :=
  {m with reg := fun i => if i = d then x else m.reg i}

def base (m : Cpu) (n : Nat) := if n = 31 then m.sp else m.reg n

/-- First normalize instruction effects with symbolic memory operations.
The proofs below instantiate all three with the byte semantics. -/
structure Ops where
  ld : Bytes → Nat → Nat
  st : Bytes → Nat → Nat → Bytes
  cp : Bytes → Nat → Nat → Nat → Bytes

def bytes : Ops := ⟨word,store,copy⟩
private theorem st : bytes.st = store := rfl
private theorem ld : bytes.ld = word := rfl
private theorem cp : bytes.cp = copy := rfl
variable (op : Ops)

def loadQ (m : Cpu) (p : Nat) : Cpu :=
  {m with lo := op.ld m.mem p, hi := op.ld m.mem (p+8)}

def pair (m : Cpu) (p x y : Nat) : Cpu :=
  {m with mem := op.st (op.st m.mem p x) (p+8) y}

abbrev Call := Nat → Cpu → Cpu

/-- Only the addressing modes present in the three bodies are needed.
PCs are offsets in the object. BL dispatch uses the site's relocation. -/
def step (bl : Call) (pc w : Nat) (m : Cpu) : Cpu :=
  let n := w / 32 % 32
  let d := w % 32
  let imm := w / 1024 % 4096
  let addr := fun size => base m n + size * imm
  let x := if d = 31 then 0 else m.reg d
  if w / 2^22 = 0xf9000000 / 2^22 then {m with mem := op.st m.mem (addr 8) x}
  else if w / 2^22 = 0xf9400000 / 2^22 then put m d (op.ld m.mem (addr 8))
  else if w / 2^22 = 0x91000000 / 2^22 then
    if d = 31 then {m with sp := base m n + imm} else put m d (base m n + imm)
  else if w / 2^22 = 0xd1000000 / 2^22 then
    if d = 31 then {m with sp := base m n - imm} else put m d (base m n - imm)
  else if w / 2^22 = 0x3dc00000 / 2^22 ∧ d = 0 then loadQ op m (addr 16)
  else if w / 2^22 = 0x3d800000 / 2^22 ∧ d = 0 then pair op m (addr 16) m.lo m.hi
  else match w with
  | 0xa9087bfd => pair op m (m.sp+128) (m.reg 29) (m.reg 30)
  | 0xa9487bfd => put (put m 29 (op.ld m.mem (m.sp+128))) 30 (op.ld m.mem (m.sp+136))
  | 0x3c808100 => pair op m (m.reg 8+8) m.lo m.hi
  | 0xf81d03bf => {m with mem := op.st m.mem (m.reg 29 - 48) 0}
  | 0xaa0803e9 => put m 9 (m.reg 8)
  | 0xaa0803e2 => put m 2 (m.reg 8)
  | 0x52800608 => put m 8 48
  | 0x94000000 => bl pc (put m 30 (pc+4))
  | _ => {m with valid := false}

def run (bl : Call) : Nat → List Nat → Cpu → Cpu
  | _, [], m => {m with valid := false}
  | _, [w], m => {m with valid := m.valid && (w == 0xd65f03c0)}
  | pc, w::ws, m => run bl (pc+4) ws (step op bl pc w m)

def invalid : Call := fun _ m => {m with valid := false}

def memcpy (noise : Nat → Heap) : Call := fun pc m =>
  {m with
    reg := fun i => if i = 0 then m.reg 0 else if i < 19 ∨ i = 30 then noise pc i else m.reg i
    mem := op.cp m.mem (m.reg 0) (m.reg 1) (m.reg 2)
    lo := noise pc 32, hi := noise pc 33}

def cell := run op invalid feeCellPC feeCell
def once (noise : Nat → Heap) := run op (memcpy op noise) feeOncePC feeOnce

def calls (first second : Cpu → Cpu) (noise : Nat → Heap) : Call := fun pc m =>
  if pc = feeNewPC+32 then first m
  else if pc = feeNewPC+44 then second m
  else if pc = feeNewPC+92 then memcpy op noise pc m
  else invalid pc m

def construct (noise : Nat → Heap) := run op (calls op (cell op) (once op noise) noise) feeNewPC feeNew

def accessor (m : Cpu) := run op invalid feeTransactionPC feeTransaction m

def cellMem (m : Cpu) :=
  let s := m.sp - 32
  let a := op.st (op.st m.mem s (op.ld m.mem (m.reg 0))) (s+8) (op.ld m.mem (m.reg 0+8))
  let t := op.st a (s+16) (op.ld a (m.reg 0+16))
  let z := op.st (op.st t (m.reg 8) (op.ld t s)) (m.reg 8+8) (op.ld t (s+8))
  op.st z (m.reg 8+16) (op.ld z (s+16))

theorem cell_effect (m : Cpu) : (cell op m).mem = cellMem op m := by rfl

theorem read (m : Cpu) :
    (accessor bytes m).reg 0 = word m.mem (m.reg 0) ∧ (accessor bytes m).valid = m.valid ∧
    (accessor bytes m).reg 30 = m.reg 30 := by
  exact ⟨rfl,by change (m.valid && true) = _; simp,rfl⟩

theorem cell_frame (m : Cpu) (p : Nat) (room : 32 ≤ m.sp)
    (outside : p+8 ≤ m.sp-32 ∨ m.sp ≤ p)
    (apart : p+8 ≤ m.reg 8 ∨ m.reg 8+24 ≤ p) :
    word (cell bytes m).mem p = word m.mem p ∧ (cell bytes m).sp = m.sp ∧
    (cell bytes m).reg 29 = m.reg 29 ∧ (cell bytes m).reg 30 = m.reg 30 ∧
    (cell bytes m).valid = m.valid := by
  refine ⟨?_,?_,rfl,rfl,?_⟩
  · rw [cell_effect]
    simp only [cellMem,ld,st]
    rw [word_store_other, word_store_other, word_store_other, word_store_other,
      word_store_other, word_store_other] <;> omega
  · change m.sp - 32 + 32 = m.sp
    omega
  · change (m.valid && true) = _
    simp

def onceTemp (m : Cpu) :=
  let s := m.sp-144
  let f := op.st (op.st m.mem (s+128) (m.reg 29)) (s+136) (m.reg 30)
  let a := op.st (op.st f (s+8) (m.reg 8)) (s+128-48) 0
  let t := op.st (op.st a (s+16) (s+32)) (s+24) 48
  op.cp t (s+32) (s+128-48) 48

def onceMem (m : Cpu) :=
  let s := m.sp-144
  let t := onceTemp op m
  op.cp t (op.ld t (s+8)) (op.ld t (s+16)) (op.ld t (s+24))

theorem once_effect (noise : Nat → Heap) (m : Cpu) :
    let out := once op noise m
    out.mem = onceMem op m ∧ out.sp = m.sp - 144 + 144 ∧ out.valid = m.valid ∧
    out.reg 29 = op.ld out.mem (m.sp-144+128) ∧ out.reg 30 = op.ld out.mem (m.sp-144+136) := by
  exact ⟨rfl,rfl,by change (m.valid && true) = _; simp,rfl,rfl⟩

theorem once_args (m : Cpu) (wide : m.sp < 2^64) (fit : m.reg 8 < 2^64) :
    let t := onceTemp bytes m
    let s := m.sp - 144
    word t (s+8) = m.reg 8 ∧ word t (s+16) = s+32 ∧ word t (s+24) = 48 := by
  simp only [onceTemp,st,cp]
  refine ⟨?_,?_,?_⟩
  · rw [word_copy_other,word_store_other,word_store_other,word_store_other,word_store,
      Nat.mod_eq_of_lt fit] <;> omega
  · rw [word_copy_other,word_store_other,word_store,Nat.mod_eq_of_lt] <;> omega
  · rw [word_copy_other,word_store] <;> omega

theorem once_frame (noise : Nat → Heap) (m : Cpu) (room : 144 ≤ m.sp)
    (wide : m.sp < 2^64) (above : m.sp ≤ m.reg 8) (fit : m.reg 8+48 < 2^64)
    (fp : m.reg 29 < 2^64) (lr : m.reg 30 < 2^64) :
    let out := once bytes noise m
    out.sp = m.sp ∧ out.valid = m.valid ∧ out.reg 29 = m.reg 29 ∧ out.reg 30 = m.reg 30 ∧
    ∀ p, m.sp ≤ p → (p+8 ≤ m.reg 8 ∨ m.reg 8+48 ≤ p) → word out.mem p = word m.mem p := by
  obtain ⟨mem,sp,ok,restore,ret⟩ := once_effect bytes noise m
  obtain ⟨dst,src,n⟩ := once_args m wide (by omega)
  simp only [onceMem,ld,cp] at mem
  rw [dst,src,n] at mem
  simp only [ld] at restore ret
  refine ⟨sp.trans (by omega),ok,?_,?_,?_⟩
  · rw [restore,mem]
    simp only [onceTemp,st,cp]
    rw [word_copy_other,word_copy_other,word_store_other,word_store_other,
      word_store_other,word_store_other,word_store_other,word_store,Nat.mod_eq_of_lt fp] <;> omega
  · rw [ret,mem]
    simp only [onceTemp,st,cp]
    rw [word_copy_other,word_copy_other,word_store_other,word_store_other,
      word_store_other,word_store_other,word_store,Nat.mod_eq_of_lt lr] <;> omega
  · intro p lo hi
    rw [mem]
    simp only [onceTemp,st,cp]
    rw [word_copy_other,word_copy_other,word_store_other,word_store_other,word_store_other,
      word_store_other,word_store_other,word_store_other] <;> omega

/-- Split immediately before the first two local calls. -/
def seq (bl : Call) : Nat → List Nat → Cpu → Cpu
  | _, [], m => m
  | pc, w::ws, m => seq bl (pc+4) ws (step op bl pc w m)

def enterCell (bl : Call) (m : Cpu) :=
  put (seq op bl feeNewPC (feeNew.take 8) m) 30 (feeNewPC+36)

def enterOnce (bl : Call) (c : Cpu) :=
  put (seq op bl (feeNewPC+36) ((feeNew.drop 9).take 2) c) 30 (feeNewPC+48)

def localResult (noise : Nat → Heap) (m : Cpu) :=
  let bl := calls op (cell op) (once op noise) noise
  once op noise (enterOnce op bl (cell op (enterCell op bl m)))

def finishMem (z : Cpu) :=
  let s := z.sp
  let p := op.ld z.mem (s+16)
  let a := op.st z.mem p (op.ld z.mem (s+8))
  let b := op.st (op.st a (p+8) (op.ld a (s+32))) (p+16) (op.ld a (s+40))
  let c := op.st b (p+24) (op.ld b (s+48))
  op.cp c (p+32) (op.ld z.mem (s+24)) 48

def finish (first second : Cpu → Cpu) (noise : Nat → Heap) :=
  run op (calls op first second noise) (feeNewPC+48) (feeNew.drop 12)

private theorem cut (bl : Call) (pc : Nat) (xs ys : List Nat) (m : Cpu) (more : ys ≠ []) :
    run op bl pc (xs ++ ys) m =
      run op bl (pc+4*xs.length) ys (seq op bl pc xs m) := by
  induction xs generalizing pc m with
  | nil => simp [seq]
  | cons w ws ih =>
    have rest : ws ++ ys ≠ [] := by simp [more]
    have go : ∀ tail, tail ≠ [] → run op bl pc (w :: tail) m =
        run op bl (pc+4) tail (step op bl pc w m) := by
      intro tail h
      cases tail with
      | nil => contradiction
      | cons => rfl
    rw [List.cons_append,go _ rest,ih,seq,List.length_cons]
    rw [show pc+4+4*ws.length = pc+4*(ws.length+1) by omega]

theorem compose (first second : Cpu → Cpu) (noise : Nat → Heap) (m : Cpu) :
    run op (calls op first second noise) feeNewPC feeNew m =
    let bl := calls op first second noise
    finish op first second noise (second (enterOnce op bl (first (enterCell op bl m)))) := by
  let bl := calls op first second noise
  let a := feeNew.take 9
  let b := (feeNew.drop 9).take 3
  let c := feeNew.drop 12
  have x : seq op bl feeNewPC a m = first (enterCell op bl m) := rfl
  have y : ∀ q, seq op bl (feeNewPC+4*a.length) b q = second (enterOnce op bl q) := fun _ => rfl
  have split : feeNew = a ++ (b ++ c) := rfl
  change run op bl feeNewPC feeNew m = _
  have bc : b ++ c ≠ [] := by intro e; injection e
  have nc : c ≠ [] := by intro e; injection e
  rw [split,cut _ _ _ _ _ _ bc,x,cut _ _ _ _ _ _ nc,y]
  rfl

theorem effect (first second : Cpu → Cpu) (noise : Nat → Heap) (z : Cpu) :
    let out := finish op first second noise z
    out.mem = finishMem op z ∧ out.valid = z.valid ∧ out.sp = z.sp+144 ∧
    out.reg 29 = op.ld out.mem (z.sp+128) ∧ out.reg 30 = op.ld out.mem (z.sp+136) := by
  refine ⟨rfl,?_,rfl,rfl,rfl⟩
  change (z.valid && true) = _
  simp

def entryMem (m : Cpu) :=
  let s := m.sp-144
  let f := op.st (op.st m.mem (s+128) (m.reg 29)) (s+136) (m.reg 30)
  op.st (op.st (op.st f (s+16) (m.reg 8)) (s+8) (m.reg 0)) (s+56) 0

theorem entry_effect (bl : Call) (m : Cpu) :
    let a := enterCell op bl m
    a.sp = m.sp-144 ∧ a.reg 8 = a.sp+32 ∧ a.reg 29 = a.sp+128 ∧ a.valid = m.valid ∧
    a.mem = entryMem op m := ⟨rfl,rfl,rfl,rfl,rfl⟩

theorem next_effect (bl : Call) (c : Cpu) :
    let a := enterOnce op bl c
    a.sp = c.sp ∧ a.reg 8 = c.reg 29 - 48 ∧ a.reg 29 = c.reg 29 ∧ a.valid = c.valid ∧
    a.reg 30 = feeNewPC+48 ∧ a.mem = op.st c.mem (c.sp+24) (c.reg 29-48) :=
  ⟨rfl,rfl,rfl,rfl,rfl,rfl⟩

/-- The two calls use stack scratch below the constructor. The result
buffer is disjoint from its frame. The transaction itself is borrowed. -/
structure Layout (m : Cpu) : Prop where
  active : m.valid = true
  low : 288 ≤ m.sp
  high : m.sp < 2^64
  tx : m.reg 0 < 2^64
  out : m.reg 8 + 80 < 2^64
  apart : m.reg 8 + 80 ≤ m.sp - 288 ∨ m.sp ≤ m.reg 8
  fp : m.reg 29 < 2^64
  lr : m.reg 30 < 2^64

structure Frame (m z : Cpu) : Prop where
  active : z.valid = true
  sp : z.sp = m.sp - 144
  owner : word z.mem (z.sp+8) = m.reg 0
  buffer : word z.mem (z.sp+16) = m.reg 8
  source : word z.mem (z.sp+24) = z.sp+80
  fp : word z.mem (z.sp+128) = m.reg 29
  lr : word z.mem (z.sp+136) = m.reg 30

theorem frame (noise : Nat → Heap) (m : Cpu) (ok : Layout m) :
    Frame m (localResult bytes noise m) := by
  let bl := calls bytes (cell bytes) (once bytes noise) noise
  let a := enterCell bytes bl m
  let c := cell bytes a
  let b := enterOnce bytes bl c
  let z := once bytes noise b
  obtain ⟨valid,low,high,tx,out,apart,fp,lr⟩ := ok
  obtain ⟨sa,da,fa,va,ma⟩ := entry_effect bytes bl m
  have keep : ∀ p, a.sp ≤ p → (p+8 ≤ a.sp+32 ∨ a.sp+56 ≤ p) →
      word c.mem p = word a.mem p := by
    intro p hp split
    exact (cell_frame a p (by unfold a; omega) (.inr hp) (by unfold a at *; omega)).1
  obtain ⟨_,sc,fc,_,vc⟩ := cell_frame a a.sp (by unfold a; omega) (.inr (Nat.le_refl _))
    (.inl (by unfold a; omega))
  obtain ⟨sb,db,fb,vb,lb,mb⟩ := next_effect bytes bl c
  have bs : b.sp = m.sp-144 := sb.trans (sc.trans sa)
  have dst : b.reg 8 = b.sp+80 := by
    rw [db,fc,fa,bs,sa]; omega
  obtain ⟨sz,vz,_,_,outside⟩ := once_frame noise b (by omega) (by omega)
    (by omega) (by omega) (by rw [fb,fc,fa,sa]; omega) (by rw [lb]; decide)
  have s := sz.trans bs
  change Frame m z
  have aa : a.sp = m.sp-144 := sa
  have cc : c.sp = m.sp-144 := sc.trans sa
  have get : ∀ i, i = 8 ∨ i = 16 ∨ i = 128 ∨ i = 136 →
      word z.mem (z.sp+i) = word (entryMem bytes m) (m.sp-144+i) := by
    intro i hi
    rw [sz,outside _ (by omega) (by omega),mb]
    rw [show bytes.st = store from rfl,word_store_other,keep,ma,bs]
    all_goals omega
  refine ⟨vz.trans (vb.trans (vc.trans (va.trans valid))),s,?_,?_,?_,?_,?_⟩
  · rw [get 8 (by decide)]
    simp only [entryMem,st]
    rw [word_store_other,word_store,Nat.mod_eq_of_lt tx] <;> omega
  · rw [get 16 (by decide)]
    simp only [entryMem,st]
    rw [word_store_other,word_store_other,word_store,Nat.mod_eq_of_lt] <;> omega
  · rw [sz,outside _ (by omega) (by omega),mb,show bytes.st = store from rfl,← sb,
      word_store,fc,fa,sa,bs,Nat.mod_eq_of_lt] <;> omega
  · rw [get 128 (by decide)]
    simp only [entryMem,st]
    rw [word_store_other,word_store_other,word_store_other,word_store_other,word_store,
      Nat.mod_eq_of_lt fp] <;> omega
  · rw [get 136 (by decide)]
    simp only [entryMem,st]
    rw [word_store_other,word_store_other,word_store_other,word_store,Nat.mod_eq_of_lt lr] <;> omega

theorem finished {m z : Cpu} (ok : Layout m) (ready : Frame m z) :
    let f := finishMem bytes z
    word f (m.reg 8) = m.reg 0 ∧
      word f (z.sp+128) = m.reg 29 ∧ word f (z.sp+136) = m.reg 30 := by
  obtain ⟨_,low,_,tx,_,apart,_,_⟩ := ok
  obtain ⟨_,sp,owner,buf,src,fp,lr⟩ := ready
  simp only [finishMem,ld,st,cp,buf,src,owner]
  refine ⟨?_,?_,?_⟩
  · rw [word_copy_other,word_store_other,word_store_other,word_store_other,word_store,
      Nat.mod_eq_of_lt tx] <;> omega
  · rw [word_copy_other,word_store_other,word_store_other,word_store_other,word_store_other,fp] <;> omega
  · rw [word_copy_other,word_store_other,word_store_other,word_store_other,word_store_other,lr] <;> omega

def returned (noise : Nat → Heap) (m : Cpu) := construct bytes noise m

def heap (noise : Nat → Heap) (m : Cpu) := word (returned noise m).mem

def inspect (noise : Nat → Heap) (m : Cpu) := accessor bytes (put (returned noise m) 0 (m.reg 8))

def Verified : Prop :=
  ∀ (noise : Nat → Heap) (m : Cpu), Layout m →
    let out := returned noise m
    out.valid = true ∧ out.sp = m.sp ∧ out.reg 29 = m.reg 29 ∧ out.reg 30 = m.reg 30 ∧
    heap noise m (m.reg 8) = m.reg 0 ∧
    (inspect noise m).valid = true ∧ (inspect noise m).reg 0 = m.reg 0

private theorem conclude (m z out : Cpu) (layout : Layout m) (ready : Frame m z)
    (steps : out.mem = finishMem bytes z ∧ out.valid = z.valid ∧ out.sp = z.sp+144 ∧
      out.reg 29 = bytes.ld out.mem (z.sp+128) ∧ out.reg 30 = bytes.ld out.mem (z.sp+136)) :
    out.valid = true ∧ out.sp = m.sp ∧ out.reg 29 = m.reg 29 ∧ out.reg 30 = m.reg 30 ∧
    word out.mem (m.reg 8) = m.reg 0 ∧
    (accessor bytes (put out 0 (m.reg 8))).valid = true ∧
    (accessor bytes (put out 0 (m.reg 8))).reg 0 = m.reg 0 := by
  obtain ⟨owner,fp,lr⟩ := finished layout ready
  obtain ⟨mem,ok,sp,rest,ret⟩ := steps
  have valid := ok.trans ready.active
  have kept : word out.mem (m.reg 8) = m.reg 0 := by rw [mem,owner]
  obtain ⟨tx,acc,_⟩ := read (put out 0 (m.reg 8))
  refine ⟨valid,?_,?_,?_,kept,acc.trans valid,tx.trans kept⟩
  · rw [sp,ready.sp]; have := layout.low; omega
  · rw [rest,ld,mem,fp]
  · rw [ret,ld,mem,lr]

theorem verified : Verified := by
  intro noise m layout
  have eq : returned noise m =
      finish bytes (cell bytes) (once bytes noise) noise (localResult bytes noise m) :=
    compose bytes (cell bytes) (once bytes noise) noise m
  apply conclude m (localResult bytes noise m) (returned noise m) layout (frame noise m layout)
  rw [eq]
  exact effect bytes (cell bytes) (once bytes noise) noise (localResult bytes noise m)

#print axioms cell_effect
#print axioms read
#print axioms cell_frame
#print axioms once_effect
#print axioms once_args
#print axioms once_frame
#print axioms compose
#print axioms effect
#print axioms entry_effect
#print axioms next_effect
#print axioms frame
#print axioms finished
#print axioms verified
end Fastpq.Security.DispatchConstructor
