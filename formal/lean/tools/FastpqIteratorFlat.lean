import FastpqIteratorSource
import FastpqIteratorRoute

/-! A separate word-addressed interpreter for the three captured functions.
The argument and the stack share one flat memory. Every access is to a
full eight-byte word. A path lists the executed instruction indices. Its
certificate checks every PC against a fetch, including both returns. -/
namespace Fastpq.Security.IteratorFlat
open IteratorMachine (Triple)
set_option maxHeartbeats 3200000
set_option maxRecDepth 16384

abbrev Bank := Nat → Nat

structure State where
  reg : Bank
  mem : Bank
  zero : Bool
  low : Bool

def set (m : Bank) (a v : Nat) : Bank := fun p => if p = a then v else m p

def put (s : State) (n v : Nat) : State := {s with reg := set s.reg n v}

def write (s : State) (p v : Nat) : State := {s with mem := set s.mem p v}

def pc (b i : Nat) := b + (1456+4*i)

/-- Only the aligned, nonwrapping data paths. The witness bounds
every address used by a load or a store. Register adds wrap at 64 bits. -/
def safe (a : Nat) := a%8 = 0 ∧ a+8 ≤ 2^64

inductive Op where
  | dead
  | ret
  | ldp | stp
  | mov | cset | adrp
  | subReg | subZero
  | load (rt rn off : Nat) (neg : Bool)
  | store (rt rn off : Nat) (neg : Bool)
  | sub (rt rn imm : Nat)
  | add (rt rn imm : Nat)
  | call (imm : Nat)
  | jump (imm : Nat)
  | eq (imm : Nat)
  | lo (imm : Nat)
  | tbnz (imm : Nat)
  deriving DecidableEq, Repr

def decode (w : Nat) : Op :=
  let rt := w%32
  let rn := w/32%32
  let imm := w/1024%4096
  match w with
  | 0xd65f03c0 => .ret
  | 0xa9047bfd => .stp
  | 0xa9447bfd => .ldp
  | 0xaa0003e8 => .mov
  | 0x90000020 => .adrp
  | 0x9a9f07e8 => .cset
  | 0xeb090108 => .subReg
  | 0xf1000108 => .subZero
  | 0x540000e0 => .eq (w/32%2^19)
  | 0x54000223 => .lo (w/32%2^19)
  | 0x37000048 => .tbnz (w/32%2^14)
  | _ =>
    if w/2^26 = 37 then .call (w%2^26)
    else if w/2^26 = 5 then .jump (w%2^26)
    else if w/2^22 = 0xf9400000/2^22 then .load rt rn (8*imm) false
    else if w/2^22 = 0xf9000000/2^22 then .store rt rn (8*imm) false
    else if w/2^21 = 0xf8400000/2^21 ∧ w/1024%4 = 0 ∧ 256 ≤ w/4096%512 then
      .load rt rn (512-w/4096%512) true
    else if w/2^21 = 0xf8000000/2^21 ∧ w/1024%4 = 0 ∧ 256 ≤ w/4096%512 then
      .store rt rn (512-w/4096%512) true
    else if w/2^22 = 0xd1000000/2^22 then .sub rt rn imm
    else if w/2^22 = 0x91000000/2^22 then .add rt rn imm
    else .dead

abbrev Post := Nat → State → Prop

def Op.apply (b i : Nat) (s : State) (post : Post) : Op → Prop
  | .dead => False
  | .ret => post (s.reg 30) s
  | .mov => post (pc b (i+1)) (put s 8 (s.reg 0))
  | .adrp => post (pc b (i+1)) (put s 0 ((pc b i)/4096*4096+16384))
  | .cset => post (pc b (i+1)) (put s 8 (if s.zero then 0 else 1))
  | .subReg =>
    let a := s.reg 8
    let c := s.reg 9
    post (pc b (i+1)) {(put s 8 ((a+2^64-c)%2^64)) with zero := a == c, low := decide (a < c)}
  | .subZero =>
    post (pc b (i+1)) {s with zero := s.reg 8 == 0, low := false}
  | .stp =>
    let a := s.reg 31+64
    safe a ∧ safe (a+8) ∧ post (pc b (i+1)) (write (write s a (s.reg 29)) (a+8) (s.reg 30))
  | .ldp =>
    let a := s.reg 31+64
    safe a ∧ safe (a+8) ∧ post (pc b (i+1)) (put (put s 29 (s.mem a)) 30 (s.mem (a+8)))
  | .load t n off neg =>
    let a := if neg then s.reg n-off else s.reg n+off
    (neg = true → off ≤ s.reg n) ∧ safe a ∧ post (pc b (i+1)) (put s t (s.mem a))
  | .store t n off neg =>
    let a := if neg then s.reg n-off else s.reg n+off
    (neg = true → off ≤ s.reg n) ∧ safe a ∧
      post (pc b (i+1)) (write s a (if t = 31 then 0 else s.reg t))
  | .sub t n u => u ≤ s.reg n ∧ post (pc b (i+1)) (put s t (s.reg n-u))
  | .add t n u => post (pc b (i+1)) (put s t ((s.reg n+u)%2^64))
  | .call u => post (pc b (IteratorMachine.relative i u 26)) (put s 30 (pc b (i+1)))
  | .jump u => post (pc b (IteratorMachine.relative i u 26)) s
  | .eq u => post (pc b (if s.zero then i+u else i+1)) s
  | .lo u => post (pc b (if s.low then i+u else i+1)) s
  | .tbnz u => post (pc b (if s.reg 8%2 = 1 then i+u else i+1)) s

/-- Each step reads the instruction at the actual PC from the retained
provider text. The next step cannot choose an unrelated jump target. -/
def executes (base : Nat) (post : Post) : List Nat → Post
  | [],p,s => post p s
  | i::is,p,s => p = pc base i ∧ ∃ w, IteratorImage.fetch base p = some w ∧
      (decode w).apply base i s (executes base post is)

def op (i : Nat) := (IteratorImage.code[i]?.map decode).getD .dead

theorem step {base : Nat} (aligned : base%4096 = 0) (post : Post) (i : Nat)
    (is : List Nat) (p : Nat) (s : State) :
    executes base post (i::is) p s ↔
    p = pc base i ∧ (op i).apply base i s (executes base post is) := by
  rw [executes]
  apply and_congr_right
  intro eq
  rw [eq,pc,← Nat.add_assoc,IteratorRoute.reads _ aligned]
  cases fetch : IteratorImage.code[i]? <;> simp [op,fetch,Op.apply]

structure Placement (b sp ptr : Nat) : Prop where
  aligned : b%4096 = 0
  room : b+16408 ≤ 2^64
  stack : sp%16 = 0
  top : sp+112 < 2^64
  arg : ptr%8 = 0
  object : ptr+24 ≤ 2^64
  separate : sp+112 ≤ ptr ∨ ptr+24 ≤ sp

def enter (m r : Bank) (sp ptr : Nat) : State :=
  ⟨set (set r 31 (sp+112)) 0 ptr,m,false,false⟩

def triple (m : Bank) (p : Nat) : Triple := ⟨m p,m (p+8),m (p+16)⟩

def restored (r : Bank) (sp ret : Nat) (s : State) :=
  ret = r 30 ∧ s.reg 30 = r 30 ∧ s.reg 29 = r 29 ∧ s.reg 31 = sp+112

variable {b sp ptr : Nat}

private theorem done (base : Nat) (post : Post) (p : Nat) (s : State) :
    executes base post [] p s = post p s := rfl

/- Decoded once per instruction. Each equation reduces against the linked
text and carries an independent kernel proof. -/
@[local simp] private theorem at0 : op 0 = .sub 31 31 32 := by rfl
@[local simp] private theorem at1 : op 1 = .store 0 31 0 false := by rfl
@[local simp] private theorem at2 : op 2 = .load 8 0 0 false := by rfl
@[local simp] private theorem at3 : op 3 = .store 8 31 8 false := by rfl
@[local simp] private theorem at4 : op 4 = .load 8 0 8 false := by rfl
@[local simp] private theorem at5 : op 5 = .store 8 31 16 false := by rfl
@[local simp] private theorem at6 : op 6 = .jump 1 := by rfl
@[local simp] private theorem at7 : op 7 = .load 8 31 8 false := by rfl
@[local simp] private theorem at8 : op 8 = .load 9 31 16 false := by rfl
@[local simp] private theorem at9 : op 9 = .subReg := by rfl
@[local simp] private theorem at10 : op 10 = .eq 7 := by rfl
@[local simp] private theorem at11 : op 11 = .jump 1 := by rfl
@[local simp] private theorem at12 : op 12 = .load 9 31 0 false := by rfl
@[local simp] private theorem at13 : op 13 = .load 8 31 8 false := by rfl
@[local simp] private theorem at14 : op 14 = .add 8 8 24 := by rfl
@[local simp] private theorem at15 : op 15 = .store 8 9 0 false := by rfl
@[local simp] private theorem at16 : op 16 = .jump 3 := by rfl
@[local simp] private theorem at17 : op 17 = .store 31 31 24 false := by rfl
@[local simp] private theorem at18 : op 18 = .jump 7 := by rfl
@[local simp] private theorem at19 : op 19 = .load 8 31 8 false := by rfl
@[local simp] private theorem at20 : op 20 = .store 8 31 24 false := by rfl
@[local simp] private theorem at21 : op 21 = .jump 1 := by rfl
@[local simp] private theorem at22 : op 22 = .load 0 31 24 false := by rfl
@[local simp] private theorem at23 : op 23 = .add 31 31 32 := by rfl
@[local simp] private theorem at24 : op 24 = .ret := by rfl
@[local simp] private theorem at25 : op 25 = .jump 67108861 := by rfl
@[local simp] private theorem at26 : op 26 = .sub 31 31 80 := by rfl
@[local simp] private theorem at27 : op 27 = .stp := by rfl
@[local simp] private theorem at28 : op 28 = .add 29 31 64 := by rfl
@[local simp] private theorem at29 : op 29 = .store 0 31 24 false := by rfl
@[local simp] private theorem at30 : op 30 = .call 67108834 := by rfl
@[local simp] private theorem at31 : op 31 = .store 0 29 8 true := by rfl
@[local simp] private theorem at32 : op 32 = .load 8 29 8 true := by rfl
@[local simp] private theorem at33 : op 33 = .subZero := by rfl
@[local simp] private theorem at34 : op 34 = .cset := by rfl
@[local simp] private theorem at35 : op 35 = .tbnz 2 := by rfl
@[local simp] private theorem at36 : op 36 = .jump 14 := by rfl
@[local simp] private theorem at37 : op 37 = .load 8 31 24 false := by rfl
@[local simp] private theorem at38 : op 38 = .load 9 29 8 true := by rfl
@[local simp] private theorem at39 : op 39 = .store 9 29 16 true := by rfl
@[local simp] private theorem at40 : op 40 = .load 9 29 16 true := by rfl
@[local simp] private theorem at41 : op 41 = .store 9 31 0 false := by rfl
@[local simp] private theorem at42 : op 42 = .load 9 8 16 false := by rfl
@[local simp] private theorem at43 : op 43 = .store 9 31 8 false := by rfl
@[local simp] private theorem at44 : op 44 = .load 9 8 16 false := by rfl
@[local simp] private theorem at45 : op 45 = .add 8 9 1 := by rfl
@[local simp] private theorem at46 : op 46 = .store 8 31 16 false := by rfl
@[local simp] private theorem at47 : op 47 = .subReg := by rfl
@[local simp] private theorem at48 : op 48 = .lo 17 := by rfl
@[local simp] private theorem at49 : op 49 = .jump 8 := by rfl
@[local simp] private theorem at50 : op 50 = .store 31 31 40 false := by rfl
@[local simp] private theorem at51 : op 51 = .jump 1 := by rfl
@[local simp] private theorem at52 : op 52 = .load 0 31 32 false := by rfl
@[local simp] private theorem at53 : op 53 = .load 1 31 40 false := by rfl
@[local simp] private theorem at54 : op 54 = .ldp := by rfl
@[local simp] private theorem at55 : op 55 = .add 31 31 80 := by rfl
@[local simp] private theorem at56 : op 56 = .ret := by rfl
@[local simp] private theorem at57 : op 57 = .load 8 31 0 false := by rfl
@[local simp] private theorem at58 : op 58 = .load 9 31 8 false := by rfl
@[local simp] private theorem at59 : op 59 = .load 10 31 16 false := by rfl
@[local simp] private theorem at60 : op 60 = .load 11 31 24 false := by rfl
@[local simp] private theorem at61 : op 61 = .store 10 11 16 false := by rfl
@[local simp] private theorem at62 : op 62 = .store 9 31 32 false := by rfl
@[local simp] private theorem at63 : op 63 = .store 8 31 40 false := by rfl
@[local simp] private theorem at64 : op 64 = .jump 67108852 := by rfl
@[local simp] private theorem at65 : op 65 = .adrp := by rfl
@[local simp] private theorem at66 : op 66 = .add 0 0 0 := by rfl
@[local simp] private theorem at67 : op 67 = .call 5 := by rfl
@[local simp] private theorem at68 : op 68 = .mov := by rfl
@[local simp] private theorem at69 : op 69 = .load 0 8 8 false := by rfl
@[local simp] private theorem at70 : op 70 = .load 1 8 16 false := by rfl
@[local simp] private theorem at71 : op 71 = .ret := by rfl

theorem deref (a : Placement b sp ptr) (m r : Bank) :
    executes b (fun ret s => restored r sp ret s ∧ s.reg 0 = m (ptr+8) ∧
      s.reg 1 = m (ptr+16) ∧ s.mem = m) [68,69,70,71] (pc b 68) (enter m r sp ptr) := by
  simp [step a.aligned,Op.apply,put,set,enter,restored,done,safe]
  obtain ⟨_,_,_,_,_,_,_⟩ := a
  omega

def takePath := [26,27,28,29,30,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,
  19,20,21,22,23,24,31,32,33,34,35,37,38,39,40,41,42,43,44,45,46,47,48,
  49,57,58,59,60,61,62,63,64,52,53,54,55,56]

def stopPath := [26,27,28,29,30,0,1,2,3,4,5,6,7,8,9,10,17,18,25,22,23,24,
  31,32,33,34,35,36,50,51,52,53,54,55,56]

def panicPath := takePath.take 45 ++ [65,66,67]

theorem exhausted (a : Placement b sp ptr) (m r : Bank) (endPos : m ptr = m (ptr+8)) :
    executes b (fun ret s => restored r sp ret s ∧ s.reg 0 = m (sp+64) ∧ s.reg 1 = 0 ∧
      triple s.mem ptr = triple m ptr) stopPath (pc b 26) (enter m r sp ptr) := by
  have start := a.aligned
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
  simp (config := {maxSteps := 240000}) (disch := decide) [step start,
    stopPath,Op.apply,put,set,enter,restored,done,safe,write,IteratorMachine.relative,
    triple, *,Nat.add_assoc]
  <;> omega

/-- Weaken the final assertion without changing the trace. -/
theorem weaken {base : Nat} {p q : Post} (stepPost : ∀ ret s, p ret s → q ret s)
    {path : List Nat} {entry : Nat} {start : State}
    (ran : executes base p path entry start) : executes base q path entry start := by
  induction path generalizing entry start with
  | nil => exact stepPost _ _ ran
  | cons i is ih =>
    rw [executes] at ran ⊢
    obtain ⟨atPC,w,read,ok⟩ := ran
    refine ⟨atPC,w,read,?_⟩
    generalize decode w = instr at ok ⊢
    cases instr <;> simp only [Op.apply] at ok ⊢ <;>
      first | exact ok | exact ih ok | exact ⟨ok.1,ih ok.2⟩ | exact ⟨ok.1,ok.2.1,ih ok.2.2⟩

def Preserved (sp ptr : Nat) (old now : Bank) :=
  ∀ k, (k < sp ∨ sp+112 ≤ k) → (k < ptr ∨ ptr+24 ≤ k) → now k = old k

private theorem readSet (m : Bank) (a v k : Nat) :
    set m a v k = if k = a then v else m k := rfl

@[local simp] private theorem kept (old : Bank) : Preserved sp ptr old old :=
  fun _ _ _ => rfl

@[local simp↓] private theorem written (old m : Bank) (a x : Nat)
    (inside : (sp ≤ a ∧ a < sp+112) ∨ (ptr ≤ a ∧ a < ptr+24)) :
    Preserved sp ptr old (set m a x) ↔ Preserved sp ptr old m := by
  unfold Preserved
  apply forall_congr'
  intro k
  apply forall_congr'
  intro hs
  apply forall_congr'
  intro hp
  simp only [readSet,show k ≠ a by omega,↓reduceIte]

theorem advanced (a : Placement b sp ptr) (m r : Bank)
    (w : IteratorSource.Window (triple m ptr)) (more : m ptr ≠ m (ptr+8))
    (room : m (ptr+16)+1 < 2^64) :
    executes b (fun ret s => restored r sp ret s ∧ s.reg 0 = m (ptr+16) ∧
      s.reg 1 = m ptr ∧ triple s.mem ptr = ⟨m ptr+24,m (ptr+8),m (ptr+16)+1⟩ ∧
      Preserved sp ptr m s.mem)
      takePath (pc b 26) (enter m r sp ptr) := by
  have nz : m ptr ≠ 0 := Nat.ne_of_gt w.nonnull
  have inc : (m ptr+24)%2^64 = m ptr+24 := Nat.mod_eq_of_lt (Nat.lt_of_le_of_lt (w.fits more) w.bound)
  have counted := Nat.mod_eq_of_lt room
  have clear : ¬ m (ptr+16)+1 < m (ptr+16) := by omega
  have start := a.aligned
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
  simp (config := {maxSteps := 540000}) (disch := first | decide | omega) [step start,
    takePath,restored,Op.apply,put,readSet,enter,done,safe,write,IteratorMachine.relative,
    triple, *,Nat.add_assoc]
  <;> omega

theorem yielded (a : Placement b sp ptr) (m r : Bank)
    (w : IteratorSource.Window (triple m ptr)) (more : m ptr ≠ m (ptr+8))
    (room : m (ptr+16)+1 < 2^64) :
    executes b (fun ret s => restored r sp ret s ∧ s.reg 0 = m (ptr+16) ∧
      s.reg 1 = m ptr ∧ triple s.mem ptr = ⟨m ptr+24,m (ptr+8),m (ptr+16)+1⟩)
      takePath (pc b 26) (enter m r sp ptr) := by
  exact weaken (fun _ _ h => ⟨h.1,h.2.1,h.2.2.1,h.2.2.2.1⟩) (advanced a m r w more room)

theorem overflow (a : Placement b sp ptr) (m r : Bank)
    (w : IteratorSource.Window (triple m ptr)) (more : m ptr ≠ m (ptr+8))
    (full : m (ptr+16) = 2^64-1) :
    executes b (fun dest s => dest = b+1744 ∧ s.reg 0 = b+16384 ∧
      s.reg 30 = b+1728 ∧ triple s.mem ptr = ⟨m ptr+24,m (ptr+8),m (ptr+16)⟩)
      panicPath (pc b 26) (enter m r sp ptr) := by
  have nz : m ptr ≠ 0 := Nat.ne_of_gt w.nonnull
  have inc : (m ptr+24)%2^64 = m ptr+24 := Nat.mod_eq_of_lt (Nat.lt_of_le_of_lt (w.fits more) w.bound)
  have paged : (b+1684)/4096*4096 = b := by have := a.aligned;omega
  have target : (b+16384)%2^64 = b+16384 := Nat.mod_eq_of_lt (by have := a.room;omega)
  have start := a.aligned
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
  simp (config := {maxSteps := 480000}) (disch := decide) [step start,
    panicPath,takePath,pc,Op.apply,put,set,enter,done,safe,write,IteratorMachine.relative,
    triple, *,Nat.add_assoc]
  <;> omega

end Fastpq.Security.IteratorFlat
