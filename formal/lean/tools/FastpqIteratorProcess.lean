import FastpqMappedSelection

/-! The provider fetches instructions, reads data and stores results through
one byte map. Each stack or cursor store checks all eight writable bytes.
The dereference uses the descriptor address returned in x1 and the updated
map. The external caller supplies disjoint address reservations.
TODO: derive those reservations from the host allocator and loader, and
connect the intervening caller instructions and asynchronous effects. -/
namespace Fastpq.Security.IteratorProcess
open IteratorMapping (Process Cell Completion Valid load fetch readable writable)
open IteratorFlat (Bank State Op safe pc set op enter triple takePath Placement restored)
open MappedSelection (Changes)
open DecoderRefinement (writeLE)
set_option maxHeartbeats 1800000
set_option maxRecDepth 16384
noncomputable section

def byte (m : Process) : ReturnBytes.Memory := fun p => do
  let c ← m p
  if readable c.perm then some c.value else none

def word (m : Process) (p : Nat) := ReportDrop.word (byte m) p

def CanStore (m : Process) (a : Nat) :=
  ∀ i, i < 8 → ∃ c, m (a+i) = some c ∧ writable c.perm = true ∧ readable c.perm = true

def store (m : Process) (a n : Nat) : Process := fun p =>
  if a ≤ p ∧ p < a+8 then
    (m p).map fun c => {c with value := (writeLE 8 n)[p-a]?.getD 0}
  else m p

theorem stored {m : Process} {a n : Nat} (perm : CanStore m a) (bounded : n < 2^64) :
    word (store m a n) a = some n := by
  apply (HeapWrite.word_iff ..).mpr
  refine ⟨bounded,?_⟩
  intro i x read
  have len := (List.getElem?_eq_some_iff.mp read).choose
  change i < 8 at len
  obtain ⟨c,hit,_,r⟩ := perm i len
  simp [byte,store,hit,read,r,len]

theorem untouched {m m' : Process} {a : Nat}
    (same : ∀ i, i < 8 → m' (a+i) = m (a+i)) :
    word m' a = word m a := by
  unfold word ReportDrop.word
  congr 1
  apply ReturnCleanup.load_eq
  intro i hi
  unfold byte
  rw [same _ hi]

abbrev Area := Nat → Prop

/-- The read and write footprints may differ. Only aligned word starts
are compared with the word interpreter. -/
structure Backed (rd wr : Area) (m : Process) (w : Bank) : Prop where
  reads : ∀ a, rd a → safe a → word m a = some (w a)
  writes : ∀ a, wr a → safe a → CanStore m a

def Outside (wr : Area) (p : Nat) := ∀ a, wr a → p < a ∨ a+8 ≤ p

def Preserves (wr : Area) (before after : Process) :=
  ∀ p, Outside wr p → after p = before p

variable {m m' orig prior : Process} {rest : Completion}
  {rd wr : Area} {w : Bank} {b sp ptr a n : Nat}

theorem saved (ok : wr a) : Preserves wr m (store m a n) := by
  intro p off
  have := off _ ok
  simp [store,show ¬(a ≤ p ∧ p < a+8) by omega]

theorem updated (maps : Backed rd wr m w) (ok : wr a) (h : safe a) (bound : n < 2^64) :
    Backed rd wr (store m a n) (set w a n) := by
  have perm := maps.writes _ ok h
  constructor
  · intro p inside hp
    by_cases eq : p = a
    · subst p
      simpa [IteratorFlat.set] using stored perm bound
    · rw [untouched (m := m),maps.reads _ inside hp]
      · simp [IteratorFlat.set,eq]
      intro i hi
      have ah := h.1
      have ph := hp.1
      simp [store,show ¬ (a ≤ p+i ∧ p+i < a+8) by omega]
  · intro p inside hp i hi
    obtain ⟨c,hit,can,read⟩ := maps.writes p inside hp i hi
    unfold store
    split <;> rw [hit] <;> exact ⟨_,rfl,can,read⟩

/-- Process state contains no word-bank memory or fetch oracle. -/
structure Cpu where
  reg : Bank
  mem : Process
  zero : Bool
  low : Bool

def cpu (s : State) (m : Process) : Cpu := ⟨s.reg,m,s.zero,s.low⟩
abbrev Post := Nat → Cpu → Prop

def address (s : Bank) (rn off : Nat) (neg : Bool) :=
  if neg then s rn-off else s rn+off

/-- Loads and stores operate on bytes. Pure register and control
instructions reuse the decoder semantics without access to data. -/
def applyOp (base i : Nat) (s : Cpu) (post : Post) : Op → Prop
  | .ldp =>
    let a := s.reg 31+64
    safe a ∧ safe (a+8) ∧ ∃ x y, word s.mem a = some x ∧ word s.mem (a+8) = some y ∧
      post (pc base (i+1)) {s with reg := set (set s.reg 29 x) 30 y}
  | .stp =>
    let a := s.reg 31+64
    let m := store s.mem a (s.reg 29)
    safe a ∧ safe (a+8) ∧ CanStore s.mem a ∧ CanStore m (a+8) ∧
      post (pc base (i+1)) {s with mem := store m (a+8) (s.reg 30)}
  | .load t rn off neg =>
    let a := address s.reg rn off neg
    (neg = true → off ≤ s.reg rn) ∧ safe a ∧ ∃ x, word s.mem a = some x ∧
      post (pc base (i+1)) {s with reg := set s.reg t x}
  | .store t rn off neg =>
    let a := address s.reg rn off neg
    (neg = true → off ≤ s.reg rn) ∧ safe a ∧ CanStore s.mem a ∧
      post (pc base (i+1)) {s with mem := store s.mem a (if t = 31 then 0 else s.reg t)}
  | instr =>
    instr.apply base i ⟨s.reg,fun _ => 0,s.zero,s.low⟩ (fun p t => post p (cpu t s.mem))

def run (base : Nat) (post : Post) : List Nat → Post
  | [],p,s => post p s
  | i::is,p,s => p = pc base i ∧ i < 72 ∧ ∃ word,
      fetch s.mem p = some word ∧ applyOp base i s (run base post is) (IteratorFlat.decode word)

/-- Additional address checks are independent of the register postcondition. -/
def access (rd wr : Area) (s : State) : Op → Prop
  | .ldp => rd (s.reg 31+64) ∧ rd (s.reg 31+64+8)
  | .stp => wr (s.reg 31+64) ∧ wr (s.reg 31+64+8) ∧ s.reg 29 < 2^64 ∧ s.reg 30 < 2^64
  | .load _ rn off neg => rd (address s.reg rn off neg)
  | .store t rn off neg =>
      wr (address s.reg rn off neg) ∧ (if t = 31 then 0 else s.reg t) < 2^64
  | _ => True

def check (rd wr : Area) (base : Nat) : List (Nat × Op) → State → Prop
  | [],_ => True
  | (i,k)::ks,s => access rd wr s k ∧ k.apply base i s (fun _ => check rd wr base ks)

def ops (path : List Nat) := path.map fun i => (i,op i)

def Clear (b : Nat) (wr : Area) :=
  ∀ p, b ≤ p → p < b+65536 → Outside wr p

private theorem extend {m₁ m₂ m₃ : Process}
    (x : Preserves wr m₁ m₂) (y : Preserves wr m₂ m₃) : Preserves wr m₁ m₃ :=
  fun p off => (y p off).trans (x p off)

private theorem step {i : Nat} {s : State} {k : Op} {p q : IteratorFlat.Post} {goal : Post}
    (maps : Backed rd wr m s.mem) (allowed : access rd wr s k)
    (body : k.apply b i s p) (test : k.apply b i s q)
    (more : ∀ pc t next, p pc t → q pc t → Backed rd wr next t.mem →
      Preserves wr m next → goal pc (cpu t next)) :
    applyOp b i (cpu s m) goal k := by
  have same : Preserves wr m m := fun _ _ => rfl
  cases k <;> simp only [access,Op.apply] at allowed body test <;>
    simp only [applyOp,Op.apply,cpu]
  all_goals first
    | exact False.elim body
    | (have done := more _ _ _ body test maps same; exact done)
    | (have done := more _ _ _ body.2 test.2 maps same; exact ⟨body.1,done⟩)
    | skip
  case ldp =>
    exact ⟨body.1,body.2.1,_,_,maps.reads _ allowed.1 body.1,
      maps.reads _ allowed.2 body.2.1,more _ _ _ body.2.2 test.2.2 maps same⟩
  case stp =>
    have first := updated maps allowed.1 body.1 allowed.2.2.1
    have second := updated first allowed.2.1 body.2.1 allowed.2.2.2
    have done := more _ _ _ body.2.2 test.2.2 second (extend (saved allowed.1) (saved allowed.2.1))
    exact ⟨body.1,body.2.1,maps.writes _ allowed.1 body.1,first.writes _ allowed.2.1 body.2.1,done⟩
  case load =>
    exact ⟨body.1,body.2.1,_,maps.reads _ allowed body.2.1,
      more _ _ _ body.2.2 test.2.2 maps same⟩
  case store =>
    have done := more _ _ _ body.2.2 test.2.2 (updated maps allowed.1 body.2.1 allowed.2) (saved allowed.1)
    exact ⟨body.1,body.2.1,maps.writes _ allowed.1 body.2.1,done⟩

theorem preserved (keep : Changes b (load rest prior b) m)
    (clear : Clear b wr) (off : Preserves wr m m') :
    Changes b (load rest prior b) m' :=
  fun p c l h hit ro => (off p (clear p l h)).trans (keep p c l h hit ro)

/-- Transfer every step, including the postcondition, to the evolving byte map. -/
theorem simulate {s : State} {entry : Nat} {path : List Nat}
    {post : IteratorFlat.Post} {goal : Post}
    (v : Valid b) (keep : Changes b (load rest prior b) m)
    (clear : Clear b wr) (maps : Backed rd wr m s.mem)
    (tested : check rd wr b (ops path) s) (ran : IteratorFlat.executes b post path entry s)
    (finish : ∀ ret t next, post ret t → Backed rd wr next t.mem →
      Preserves wr m next → goal ret (cpu t next)) :
    run b goal path entry (cpu s m) := by
  induction path generalizing entry s m with
  | nil => exact finish entry s m ran maps (fun _ _ => rfl)
  | cons i is ih =>
    rw [run]
    have original := ran
    rw [IteratorFlat.executes] at original
    obtain ⟨rfl,w,read,_⟩ := original
    have align : b%4096 = 0 := by have := v.aligned; omega
    rw [pc,← Nat.add_assoc,IteratorRoute.reads _ align] at read
    have ix := (List.getElem?_eq_some_iff.mp read).choose
    rw [IteratorImage.total.1] at ix
    refine ⟨rfl,ix,w,(MappedSelection.fetched v keep i ix).trans read,?_⟩
    have shape : op i = IteratorFlat.decode w := by simp [op,read]
    rw [← shape]
    have action := ((IteratorFlat.step align ..).mp ran).2
    change check rd wr b ((i,op i)::ops is) s at tested
    rw [check] at tested
    apply step maps tested.1 action tested.2
    intro p t next body test back off
    exact ih (preserved keep clear off) back test body
      (fun r s m' ok maps' outside => finish r s m' ok maps' (extend off outside))

def localArea (sp ptr : Nat) : Area := fun a =>
  (sp ≤ a ∧ a+8 ≤ sp+112) ∨ (ptr ≤ a ∧ a+8 ≤ ptr+24)

def descriptor (frame : Nat) : Area := fun a => a = frame+8 ∨ a = frame+16
def noStores : Area := fun _ => False

theorem checked_deref (a : Placement b sp ptr) (m r : Bank) :
    check (descriptor ptr) noStores b (ops [68,69,70,71]) (enter m r sp ptr) := by
  have inst : ops [68,69,70,71] =
      [(68,.mov),(69,.load 0 8 8 false),(70,.load 1 8 16 false),(71,.ret)] := rfl
  simp [inst,check,access,descriptor,address,Op.apply,IteratorFlat.put,enter,IteratorFlat.set,safe]
  obtain ⟨_,_,_,_,_,_,_⟩ := a
  omega

/-- A single kernel reduction checks the instruction list used in
the footprint proof against all the captured words on this path. -/
private theorem advancing : ops takePath =
  [(26,.sub 31 31 80),(27,.stp),(28,.add 29 31 64),(29,.store 0 31 24 false),
    (30,.call 67108834),(0,.sub 31 31 32),(1,.store 0 31 0 false),(2,.load 8 0 0 false),
    (3,.store 8 31 8 false),(4,.load 8 0 8 false),(5,.store 8 31 16 false),(6,.jump 1),
    (7,.load 8 31 8 false),(8,.load 9 31 16 false),(9,.subReg),(10,.eq 7),
    (11,.jump 1),(12,.load 9 31 0 false),(13,.load 8 31 8 false),(14,.add 8 8 24),
    (15,.store 8 9 0 false),(16,.jump 3),(19,.load 8 31 8 false),(20,.store 8 31 24 false),
    (21,.jump 1),(22,.load 0 31 24 false),(23,.add 31 31 32),(24,.ret),
    (31,.store 0 29 8 true),(32,.load 8 29 8 true),(33,.subZero),(34,.cset),
    (35,.tbnz 2),(37,.load 8 31 24 false),(38,.load 9 29 8 true),(39,.store 9 29 16 true),
    (40,.load 9 29 16 true),(41,.store 9 31 0 false),(42,.load 9 8 16 false),(43,.store 9 31 8 false),
    (44,.load 9 8 16 false),(45,.add 8 9 1),(46,.store 8 31 16 false),(47,.subReg),
    (48,.lo 17),(49,.jump 8),(57,.load 8 31 0 false),(58,.load 9 31 8 false),
    (59,.load 10 31 16 false),(60,.load 11 31 24 false),(61,.store 10 11 16 false),(62,.store 9 31 32 false),
    (63,.store 8 31 40 false),(64,.jump 67108852),(52,.load 0 31 32 false),(53,.load 1 31 40 false),
    (54,.ldp),(55,.add 31 31 80),(56,.ret)] := rfl

theorem checked_next (a : Placement b sp ptr) (m r : Bank)
    (w : IteratorSource.Window (triple m ptr)) (more : m ptr ≠ m (ptr+8))
    (room : m (ptr+16)+1 < 2^64) (fp : r 29 < 2^64) (lr : r 30 < 2^64) :
    check (localArea sp ptr) (localArea sp ptr) b (ops takePath) (enter m r sp ptr) := by
  have inc : (m ptr+24)%2^64 = m ptr+24 := Nat.mod_eq_of_lt (Nat.lt_of_le_of_lt (w.fits more) w.bound)
  have counted := Nat.mod_eq_of_lt room
  obtain ⟨_,_,_,_,_,_,_⟩ := a
  have a1 (j : Nat) (hj : j < 112) : (ptr = sp+j) = False := by apply eq_false; omega
  have a2 (i j : Nat) (hi : i < 24) (hj : j < 112) : (ptr+i = sp+j) = False := by apply eq_false; omega
  have a3 (i : Nat) (hi : i < 24) : (ptr+i = sp) = False := by apply eq_false; omega
  have a4 (i j : Nat) (hi : i < 24) (hj : j < 112) : (sp+j = ptr+i) = False := by apply eq_false; omega
  have a5 (j : Nat) (hj : j < 112) : (sp+j = ptr) = False := by apply eq_false; omega
  have a6 (i : Nat) (hi : i < 24) : (sp = ptr+i) = False := by apply eq_false; omega
  have a7 : (sp = ptr) = False := by apply eq_false; omega
  have a8 : (ptr = sp) = False := by apply eq_false; omega
  have s96 : (sp+96)%2^64 = sp+96 := Nat.mod_eq_of_lt (by omega)
  have s32 : (sp+32)%2^64 = sp+32 := Nat.mod_eq_of_lt (by omega)
  have s112 : (sp+112)%2^64 = sp+112 := Nat.mod_eq_of_lt (by omega)
  have stop : m (ptr+8) < 2^64 := w.bound
  have here : m ptr < 2^64 := by have := w.fits more; omega
  rw [advancing]
  simp (config := {maxSteps := 600000}) (disch := first | decide | omega)
    [check,access,address,localArea,Op.apply,IteratorFlat.put,IteratorFlat.write,IteratorFlat.set,
     enter,safe, *,Nat.add_assoc]
  <;> omega


open IteratorAdmission (Input Prepared memory)
open MappedSelection (bank head linkReg)
variable {u : Input} {t : Prepared} {f : Nat}

def frame (u : Input) := u.layout.base + 24*u.position

structure Space (u : Input) (b sp ptr : Nat) : Prop where
  locations : IteratorSelected.Space u b sp ptr
  stack : sp+112 ≤ b ∨ b+65536 ≤ sp
  cursor : ptr+24 ≤ b ∨ b+65536 ≤ ptr
  buffer : frame u + 24 ≤ b ∨ b+65536 ≤ frame u

theorem clear (place : Space u b sp ptr) : Clear b (localArea sp ptr) := by
  intro p lo hi a inside
  have stack := place.stack
  have cursor := place.cursor
  unfold localArea at inside
  omega

/-- Initialize anonymous stack and cursor slots from their aligned words.
Map the admitted descriptor bytes read-only, preserving every other byte. -/
def mount (m : Process) (sp ptr f : Nat) (w : Bank) (bytes : ReturnBytes.Memory) : Process :=
  fun p =>
    if (sp ≤ p ∧ p < sp+112) ∨ (ptr ≤ p ∧ p < ptr+24) then
      some ⟨(writeLE 8 (w (p/8*8)))[p%8]?.getD 0,3,none⟩
    else if f ≤ p ∧ p < f+24 then
      (bytes p).map fun x => ⟨x,1,none⟩
    else m p

theorem mount_image (keep : Changes b (load rest prior b) m) (place : Space u b sp ptr)
    (w : Bank) (bytes : ReturnBytes.Memory) :
    Changes b (load rest prior b) (mount m sp ptr (frame u) w bytes) := by
  intro p c lo hi hit ro
  have stack := place.stack
  have cursor := place.cursor
  have buffer := place.buffer
  unfold mount
  split
  · omega
  split
  · omega
  exact keep _ _ lo hi hit ro

theorem mount_local (m : Process) (sp ptr f : Nat) (w : Bank) (bytes : ReturnBytes.Memory)
    (bound : ∀ p, w p < 2^64) :
    Backed (localArea sp ptr) (localArea sp ptr) (mount m sp ptr f w bytes) w := by
  have hit (a : Nat) (inBounds : localArea sp ptr a) (valid : safe a) (i : Nat) (hi : i < 8) :
      mount m sp ptr f w bytes (a+i) =
        some ⟨(writeLE 8 (w a))[i]?.getD 0,3,none⟩ := by
    have align := valid.1
    unfold localArea at inBounds
    unfold mount
    split
    · rw [show (a+i)/8*8 = a by omega,show (a+i)%8 = i by omega]
    · omega
  constructor
  · intro a within valid
    apply (HeapWrite.word_iff ..).mpr
    refine ⟨bound a,?_⟩
    intro i x read
    have hi := (List.getElem?_eq_some_iff.mp read).choose
    change i < 8 at hi
    rw [byte,hit _ within valid i hi,read]
    simp only [Option.getD_some,bind,Option.bind_some,show readable 3 = true by decide,↓reduceIte]
  · intro a within valid i hi
    exact ⟨_,hit _ within valid i hi,show writable 3 = true by decide,show readable 3 = true by decide⟩

theorem descriptor_outside (place : IteratorSelected.Space u b sp ptr)
    (i : Nat) (hi : i < 24) : Outside (localArea sp ptr) (frame u+i) := by
  intro a localSlot
  have st := place.2.1.separate
  have cr := place.2.2
  unfold IteratorSelected.Apart at cr
  unfold localArea at localSlot
  unfold frame
  omega

theorem descriptor_bytes (place : IteratorSelected.Space u b sp ptr)
    (m : Process) (w : Bank) (bytes : ReturnBytes.Memory) (i : Nat) (hi : i < 24) :
    byte (mount m sp ptr (frame u) w bytes) (frame u+i) = bytes (frame u+i) := by
  have st := place.2.1.separate
  have cr := place.2.2
  unfold IteratorSelected.Apart at cr
  unfold byte mount frame
  split
  · omega
  split
  · cases bytes (u.layout.base + 24*u.position + i) <;> rfl
  · omega

private theorem bounded (ok : IteratorAdmission.prepare u = some t) (ptr : Nat)
    (fill : Bank) (fits : ∀ p, fill p < 2^64) (p : Nat) : bank u t ptr fill p < 2^64 := by
  have live := (IteratorAdmission.issued ok).live
  have valid := (IteratorAdmission.stored ok).valid
  obtain ⟨_,_,capacity,extent,bound⟩ := valid
  simp only [IteratorMemory.array] at capacity extent bound
  have small : IteratorSelected.words (memory u t.wire) fill p < 2^64 := by
    unfold IteratorSelected.words
    cases eq : ReportDrop.word (memory u t.wire) p with
    | none => exact fits p
    | some n => exact ((HeapWrite.word_iff ..).mp eq).1
  simp only [bank,IteratorSelected.install,IteratorFlat.set,IteratorFrames.cursor,head,
    IteratorMemory.array]
  repeat' first | omega | split

private theorem descriptor_word (ok : IteratorAdmission.prepare u = some t)
    (a : Nat) (atSlot : descriptor (frame u) a) :
    ∃ n, ReportDrop.word (memory u t.wire) a = some n := by
  obtain ⟨bs,found,_⟩ := (IteratorAdmission.issued ok).proof
  obtain ⟨buf,header,_⟩ := (IteratorAdmission.stored ok).inner _ _ found
  obtain ⟨_,_,tail⟩ := Option.bind_eq_some_iff.mp header
  obtain ⟨_,data,tail⟩ := Option.bind_eq_some_iff.mp tail
  obtain ⟨_,size,_⟩ := Option.bind_eq_some_iff.mp tail
  rcases atSlot with rfl|rfl
  · exact ⟨_,data⟩
  · exact ⟨_,size⟩

theorem mount_descriptor (ok : IteratorAdmission.prepare u = some t)
    (place : IteratorSelected.Space u b sp ptr) (m : Process) (fill : Bank) :
    Backed (descriptor (frame u)) noStores
      (mount m sp ptr (frame u) (bank u t ptr fill) (memory u t.wire)) (bank u t ptr fill) := by
  refine ⟨?_,fun _ h => False.elim h⟩
  intro a atSlot _
  obtain ⟨n,found⟩ := descriptor_word ok a atSlot
  have off : a ≠ ptr ∧ a ≠ ptr+8 ∧ a ≠ ptr+16 := by
    have cr := place.2.2
    unfold IteratorSelected.Apart at cr
    unfold descriptor frame at atSlot
    omega
  have seen : bank u t ptr fill a = n := by
    simp [bank,IteratorSelected.install,IteratorFlat.set,off.1,off.2.1,off.2.2,
      IteratorSelected.words,found]
  rw [seen,← found]
  unfold word ReportDrop.word
  congr 1
  apply ReturnCleanup.load_eq
  intro i hi
  rcases atSlot with rfl|rfl <;> rw [Nat.add_assoc] <;>
    exact descriptor_bytes place _ _ _ _ (by omega)


theorem retain_descriptor {w' : Bank} (place : IteratorSelected.Space u b sp ptr)
    (desc : Backed (descriptor (frame u)) noStores m w)
    (off : Preserves (localArea sp ptr) m m') (same : IteratorFlat.Preserved sp ptr w w') :
    Backed (descriptor (frame u)) noStores m' w' := by
  refine ⟨?_,fun _ h => False.elim h⟩
  intro a inside aligned
  have st := place.2.1.separate
  have cr := place.2.2
  unfold IteratorSelected.Apart at cr
  have pos : a = u.layout.base+24*u.position+8 ∨ a = u.layout.base+24*u.position+16 := inside
  rw [untouched (m := m),desc.reads _ inside aligned,same a (by omega) (by omega)]
  intro i hi
  apply off
  intro p localSlot
  unfold localArea at localSlot
  omega

theorem no_stores (off : Preserves noStores m m') : m' = m := by
  funext p
  exact off p (fun _ h => False.elim h)

def launch (m : Process) (r : Bank) (sp ptr : Nat) : Cpu :=
  ⟨set (set r 31 (sp+112)) 0 ptr,m,false,false⟩

def returned (r : Bank) (sp ret : Nat) (s : Cpu) :=
  ret = r 30 ∧ s.reg 30 = r 30 ∧ s.reg 29 = r 29 ∧ s.reg 31 = sp+112

def cursorAt (m : Process) (ptr : Nat) (d : IteratorMachine.Triple) :=
  word m ptr = some d.first ∧ word m (ptr+8) = some d.middle ∧ word m (ptr+16) = some d.last

theorem cursor_at (a : Placement b sp ptr)
    (back : Backed (localArea sp ptr) (localArea sp ptr) m w) :
    cursorAt m ptr (triple w ptr) := by
  have align := a.arg
  have room := a.object
  refine ⟨back.reads _ ?_ ?_,back.reads _ ?_ ?_,back.reads _ ?_ ?_⟩ <;>
    simp only [localArea,safe] <;> omega

def dispatch (u : Input) (b : Nat) (m : Process) (x : IteratorLink.External) :=
  IteratorLink.dispatch .effect x u.slide (IteratorMapping.resolver m b) =
    some (IteratorRoute.address b x,IteratorLink.lr .effect x u.slide)

private theorem target (v : Valid b) (keep : Changes b (load rest prior b) m)
    (u : Input) (x : IteratorLink.External) : dispatch u b m x := by
  rw [dispatch,MappedSelection.resolved v keep]
  exact IteratorExports.dispatch _ _ u.mapped
    (by have := v.aligned; omega) (by have := v.room; omega)

/-- The next dispatch uses the initial image. The dereference resolves
again on the changed bytes after the first return. Both payload words,
the updated cursor and all unrelated bytes are observable in this map. -/
def Pair (u : Input) (t : Prepared) (b sp ptr : Nat) (m : Process) (r : Bank) : Prop :=
  let entry := set r 30 (linkReg u .next)
  dispatch u b m .next ∧
  cursorAt m ptr (IteratorFrames.cursor (head u t) u.position) ∧
  run b (fun ret s =>
    returned entry sp ret s ∧ s.reg 0 = t.args.ordinal.toNat ∧ s.reg 1 = t.args.frame.toNat ∧
    cursorAt s.mem ptr (IteratorFrames.cursor (head u t) (u.position+1)) ∧
    Preserves (localArea sp ptr) m s.mem ∧
    IteratorMapping.resolver s.mem b = IteratorExports.resolver b ∧
    (∀ i, i < 72 → fetch s.mem (pc b i) = IteratorImage.code[i]?) ∧
    dispatch u b s.mem .deref ∧
    run b (fun ret' s' =>
      returned (set s.reg 30 (linkReg u .deref)) sp ret' s' ∧
      s'.reg 0 = t.args.bytes.toNat ∧ s'.reg 1 = t.args.length.toNat ∧ s'.mem = s.mem)
      [68,69,70,71] (IteratorRoute.address b .deref).toNat
      (launch s.mem (set s.reg 30 (linkReg u .deref)) sp (s.reg 1)))
    takePath (IteratorRoute.address b .next).toNat (launch m entry sp ptr)

theorem calls (v : Valid b) (keep : Changes b (load rest prior b) m)
    (ok : IteratorAdmission.prepare u = some t) (place : Space u b sp ptr)
    (fill r : Bank) (fp : r 29 < 2^64)
    (locals : Backed (localArea sp ptr) (localArea sp ptr) m (bank u t ptr fill))
    (desc : Backed (descriptor (frame u)) noStores m (bank u t ptr fill)) :
    Pair u t b sp ptr m r := by
  have runs := MappedSelection.selected v keep ok place.locations fill r
  unfold MappedSelection.pair at runs
  rw [MappedSelection.runner v keep] at runs
  have a := place.locations.1
  let mem := bank u t ptr fill
  let entry := set r 30 (linkReg u .next)
  have cur : triple mem ptr = IteratorFrames.cursor (head u t) u.position :=
    IteratorSelected.cursor_read ..
  have valid : IteratorFrames.Valid (head u t) := (IteratorAdmission.stored ok).valid
  have live : u.position < (head u t).length := (IteratorAdmission.issued ok).live
  have win : IteratorSource.Window (triple mem ptr) :=
    cur.symm ▸ IteratorSource.window valid (Nat.le_of_lt live)
  have pos : mem ptr = (head u t).pointer+24*u.position := congrArg IteratorMachine.Triple.first cur
  have stop : mem (ptr+8) = (head u t).pointer+24*(head u t).length :=
    congrArg IteratorMachine.Triple.middle cur
  have count : mem (ptr+16) = u.position := congrArg IteratorMachine.Triple.last cur
  have room : mem (ptr+16)+1 < 2^64 := by have := valid.capacity; have := valid.extent; omega
  have tested := checked_next a mem entry win (by omega) room
    (by simpa [entry,IteratorFlat.set] using fp)
    (by simpa [entry,IteratorFlat.set,linkReg] using (IteratorLink.lr .effect .next u.slide).toNat_lt)
  refine ⟨target v keep _ _,cur ▸ cursor_at a locals,?_⟩
  apply simulate v keep (clear place) locals tested runs
  rintro ret s next ⟨back,num,addr,bumped,savedWords,borrow⟩ nextMap savedBytes
  have changed := preserved keep (clear place) savedBytes
  have result := cursor_at a nextMap
  rw [bumped] at result
  refine ⟨back,num,addr,result,savedBytes,MappedSelection.resolved v changed,
    MappedSelection.fetched v changed,target v changed _ _,?_⟩
  have frameAt : s.reg 1 = frame u := addr.trans (IteratorAdmission.issued ok).address
  have active : Placement b sp (s.reg 1) := by rw [frameAt]; exact place.locations.2.1
  have borrowed := retain_descriptor place.locations desc savedBytes savedWords
  rw [← frameAt] at borrowed
  have checked := checked_deref active s.mem (set s.reg 30 (linkReg u .deref))
  apply simulate (s := enter s.mem (set s.reg 30 (linkReg u .deref)) sp (s.reg 1))
    (wr := noStores) v changed (fun _ _ _ _ h => False.elim h) borrowed checked borrow
  rintro ret' s' final ⟨back',data,len,_⟩ _ unchanged
  exact ⟨back',data,len,no_stores unchanged⟩

/-- For each admitted selection, build the data pages on top of any
image preserving the read-only code and link-edit pages. -/
theorem selected (v : Valid b) (keep : Changes b (load rest prior b) m)
    (ok : IteratorAdmission.prepare u = some t) (place : Space u b sp ptr)
    (fill r : Bank) (fits : ∀ p, fill p < 2^64) (fp : r 29 < 2^64) :
    let initial := mount m sp ptr (frame u) (bank u t ptr fill) (memory u t.wire)
    Pair u t b sp ptr initial r ∧
    ∀ i, i < 24 → byte initial (frame u+i) = memory u t.wire (frame u+i) :=
  ⟨calls v (mount_image keep place _ _) ok place fill r fp
    (mount_local _ _ _ _ _ _ (bounded ok ptr fill fits)) (mount_descriptor ok place.locations m fill),
    descriptor_bytes place.locations _ _ _⟩

end
end Fastpq.Security.IteratorProcess
