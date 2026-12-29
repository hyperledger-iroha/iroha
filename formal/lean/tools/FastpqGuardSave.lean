import FastpqGuardCopy

/-! Stack frame of the arm64 public-key validator. The paired stores save
the incoming link before BL writes the continuation address. The final
two loads recover the caller's four registers from byte-addressed memory. -/
namespace Fastpq.Security.GuardSave
open WideStack (Stack get)
open GuardText (validate validateEntry strictEntry)
open ReturnSave (load store)
set_option maxRecDepth 8192
set_option maxHeartbeats 1000000

structure Saved where
  x20 : UInt64
  x19 : UInt64
  x29 : UInt64
  x30 : UInt64
  deriving DecidableEq, Repr

/-- SP denotes the base after SUB. The two pairs occupy the last 32
bytes of the allocated frame. -/
def save (s : Stack) (sp : Nat) (regs : Saved) : Stack :=
  store (store s (sp+368) (regs.x20,regs.x19)) (sp+384) (regs.x29,regs.x30)

def restore (s : Stack) (sp : Nat) : Saved :=
  let high := load s (sp+384)
  let low := load s (sp+368)
  ⟨low.1,low.2,high.1,high.2⟩

theorem outside (s : Stack) (sp : Nat) (regs : Saved) (i : Nat)
    (h : i < sp+368 ∨ sp+400 ≤ i) : save s sp regs i = s i := by
  simp (disch := simp only [CompactFields.width]; omega) only
    [save,store,ChallengeStack.pair,WideStack.outside]

theorem key (s : Stack) (sp : Nat) (regs : Saved) (p : Nat)
    (safe : p+32 ≤ sp+368 ∨ sp+400 ≤ p) :
    get (save s sp regs) p 32 = get s p 32 := by
  simp (disch := omega) only [save,ReturnSave.elsewhere]

private theorem kept (s m : Stack) (sp p : Nat)
    (h : ∀ i, sp+368 ≤ i → i < sp+400 → m i = s i)
    (lo : sp+368 ≤ p) (hi : p+16 ≤ sp+400) : load m p = load s p := by
  have word (a : Nat) (a0 : p ≤ a) (a1 : a+8 ≤ p+16) : get m a 8 = get s a 8 := by
    apply List.map_congr_left
    intro j hj
    have b := List.mem_range.mp hj
    exact h _ (by omega) (by omega)
  simp (disch := omega) only [load,ChallengeStack.word,word]

/-- Only the 32 saved bytes have to survive the body. The key buffer,
indirect result, diagnostic point and any deeper frames may change. -/
theorem restore_range (s : Stack) (sp : Nat) (regs : Saved) (m : Stack)
    (h : ∀ i, sp+368 ≤ i → i < sp+400 → m i = save s sp regs i) :
    restore m sp = regs := by
  rw [restore,kept _ _ _ _ h (by omega) (by omega),kept _ _ _ _ h (by omega) (by omega)]
  simp (disch := omega) only [save,ReturnSave.stored,ReturnSave.disjoint]

theorem restore_eq (s : Stack) (sp : Nat) (regs : Saved) (m : Stack)
    (h : ∀ i, sp+368 ≤ i → m i = save s sp regs i) : restore m sp = regs :=
  restore_range s sp regs m fun i lo _ => h i lo

/-- Decode the forms in the two straight-line slices. Pair immediates
and BL displacements in these slices are nonnegative. Unimplemented
addressing modes, shifted immediates and register 31 as data fail. -/
inductive Op where
  | subSP (n : Nat)
  | addSP (d n : Nat)
  | stp (a b off : Nat)
  | ldp (a b off : Nat)
  | mov (d a : Nat)
  | call (bytes : Nat)
  | ret (a : Nat)
  deriving DecidableEq, Repr

def decode (w : Nat) : Option Op :=
  let d := w%32
  let n := w/32%32
  let b := w/1024%32
  let k := w/32768%128
  let imm := w/1024%4096
  if w/2^22 = 0xd1000000/2^22 ∧ n = 31 ∧ d = 31 then some (.subSP imm)
  else if w/2^22 = 0x91000000/2^22 ∧ n = 31 then some (.addSP d imm)
  else if w/2^22 = 0xa9000000/2^22 ∧ n = 31 ∧ k < 64 ∧ d < 31 ∧ b < 31 then
    some (.stp d b (8*k))
  else if w/2^22 = 0xa9400000/2^22 ∧ n = 31 ∧ k < 64 ∧ d < 31 ∧ b < 31 ∧ d ≠ b then
    some (.ldp d b (8*k))
  else if w/2^21 = 0xaa000000/2^21 ∧ w/32%2048 = 31 ∧ d < 31 ∧ w/65536%32 < 31 then
    some (.mov d (w/65536%32))
  else if w/2^25 = 0x94000000/2^25 then some (.call (4*(w%2^26)))
  else if w/1024 = 0xd65f0000/1024 ∧ d = 0 ∧ n < 31 then some (.ret n)
  else none

def opening : List Op := [.subSP 400,.stp 20 19 368,.stp 29 30 384,.addSP 29 384,
    .mov 19 0,.call 928]
def closing : List Op := [.ldp 29 30 384,.ldp 20 19 368,.addSP 31 400,.ret 30]

def Linked : Prop :=
  (validate.take 6).mapM decode = some opening ∧ (validate.drop 64).mapM decode = some closing

theorem sites : Linked := ⟨rfl,rfl⟩

abbrev Bank := Nat → UInt64

structure CPU where
  sp : Nat
  pc : Nat
  reg : Bank
  mem : Stack

def set (r : Bank) (d : Nat) (v : UInt64) : Bank := fun i => if i = d then v else r i

def step (s : CPU) (op : Op) : CPU :=
  let t := { s with pc := s.pc+4 }
  match op with
  | .subSP k => { t with sp := s.sp-k }
  | .addSP d k =>
    if d = 31 then { t with sp := s.sp+k }
    else { t with reg := set s.reg d (s.sp+k).toUInt64 }
  | .stp a b k => { t with mem := store s.mem (s.sp+k) (s.reg a,s.reg b) }
  | .ldp a b k =>
    let row := load s.mem (s.sp+k)
    { t with reg := set (set s.reg a row.1) b row.2 }
  | .mov d a => { t with reg := set s.reg d (s.reg a) }
  | .call k => { t with pc := s.pc+k, reg := set s.reg 30 t.pc.toUInt64 }
  | .ret a => { t with pc := (s.reg a).toNat }

def run (s : CPU) (ws : List Nat) : Option CPU :=
  (ws.mapM decode).map fun ops => ops.foldl step s

def saved (r : Bank) : Saved := ⟨r 20,r 19,r 29,r 30⟩

def enter (s : Stack) (sp slide : Nat) (r : Bank) :=
  run ⟨sp+400,slide+validateEntry,r,s⟩ (validate.take 6)

def leave (m : Stack) (sp slide : Nat) (r : Bank) :=
  run ⟨sp,slide+validateEntry+4*64,r,m⟩ (validate.drop 64)

def resume (slide : Nat) := slide+validateEntry+4*6
def active (r : Bank) (sp slide : Nat) :=
  set (set (set r 29 (sp+384).toUInt64) 19 (r 0)) 30 (resume slide).toUInt64

def reload (r : Bank) (regs : Saved) :=
  set (set (set (set r 29 regs.x29) 30 regs.x30) 20 regs.x20) 19 regs.x19

theorem entered (s : Stack) (sp slide : Nat) (r : Bank) :
    enter s sp slide r =
      some ⟨sp,slide+strictEntry,active r sp slide,save s sp (saved r)⟩ := by
  rw [enter,run,sites.1]
  simp only [Option.map_some,opening,List.foldl_cons,List.foldl_nil,step,
    Nat.add_sub_cancel,Nat.add_assoc,↓reduceIte,show (29 : Nat) ≠ 31 by decide]
  rfl

theorem left (m : Stack) (sp slide : Nat) (r : Bank) :
    leave m sp slide r =
      some ⟨sp+400,(restore m sp).x30.toNat,reload r (restore m sp),m⟩ := by
  rw [leave,run,sites.2]
  rfl

/-- Address arithmetic in the two blocks is exact. The largest stack
transfer ends at the caller's SP and the BL lands later in the image
than either block. X19 receives the original pointer even if X0
subsequently changes. -/
def Live (r : Bank) (sp slide : Nat) : Prop :=
  let x := active r sp slide
  x 0 = r 0 ∧ x 19 = r 0 ∧ x 20 = r 20 ∧ (x 29).toNat = sp+384 ∧
  (x 30).toNat = resume slide ∧ sp%16 = 0 ∧ sp+384+16 = sp+400 ∧
  sp+400 < 2^64 ∧ slide+validateEntry+4*68 ≤ slide+strictEntry ∧ slide+strictEntry < 2^64

theorem live (r : Bank) (sp slide : Nat) (aligned : (sp+400)%16 = 0)
    (room : sp+400 < 2^64) (valid : ScalarLink.Valid slide) : Live r sp slide := by
  have hi := valid.2
  unfold ScalarLink.base ScalarLink.span at hi
  have word (n : Nat) (small : n < 2^64) : n.toUInt64.toNat = n := by
    rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt small]
  refine ⟨rfl,rfl,rfl,word (sp+384) (by omega),word (resume slide) ?_,by omega,rfl,room,?_,?_⟩
  · unfold resume validateEntry; omega
  · unfold validateEntry strictEntry; omega
  · unfold strictEntry; omega

/-- The callee may return any X0. RET uses the link that arrived at
the validator, regardless of the last call made inside it. -/
theorem returned (s : Stack) (sp slide : Nat) (regs : Saved) (m : Stack) (r : Bank)
    (h : ∀ i, sp+368 ≤ i → i < sp+400 → m i = save s sp regs i) :
    leave m sp slide r = some ⟨sp+400,regs.x30.toNat,reload r regs,m⟩ ∧
    saved (reload r regs) = regs ∧ reload r regs 0 = r 0 := by
  rw [left,restore_range _ _ _ _ h]
  exact ⟨rfl,rfl,rfl⟩

/-- The prologue and epilogue share the same bytes. The only condition
on writes between them concerns the two saved pairs. -/
theorem roundtrip (s : Stack) (sp slide : Nat) (r : Bank) (m : Stack) (last : Bank)
    (h : ∀ i, sp+368 ≤ i → i < sp+400 → m i = save s sp (saved r) i) :
    (do
      let first ← enter s sp slide r
      let final ← leave m first.sp slide last
      return (first.reg 19,final.sp,final.pc,saved final.reg,final.reg 0)) =
      some (r 0,sp+400,(r 30).toNat,saved r,last 0) := by
  rw [entered]
  simp only [bind,pure,Option.bind_some,(returned s sp slide (saved r) m last h).1]
  rfl

structure Checked : Prop where
  code : Linked
  entry : ∀ s sp slide r, enter s sp slide r =
    some ⟨sp,slide+strictEntry,active r sp slide,save s sp (saved r)⟩
  registers : ∀ r sp slide, (sp+400)%16 = 0 → sp+400 < 2^64 → ScalarLink.Valid slide →
    Live r sp slide
  footprint : ∀ s sp regs i, i < sp+368 ∨ sp+400 ≤ i → save s sp regs i = s i
  input : ∀ s sp regs p, p+32 ≤ sp+368 ∨ sp+400 ≤ p →
    get (save s sp regs) p 32 = get s p 32
  pairs : ∀ s sp regs m, (∀ i, sp+368 ≤ i → m i = save s sp regs i) → restore m sp = regs
  exit : ∀ m sp slide r, leave m sp slide r =
    some ⟨sp+400,(restore m sp).x30.toNat,reload r (restore m sp),m⟩
  both : ∀ s sp slide r m last,
    (∀ i, sp+368 ≤ i → i < sp+400 → m i = save s sp (saved r) i) →
    (do
      let first ← enter s sp slide r
      let final ← leave m first.sp slide last
      return (first.reg 19,final.sp,final.pc,saved final.reg,final.reg 0)) =
    some (r 0,sp+400,(r 30).toNat,saved r,last 0)

theorem checked : Checked := ⟨sites,entered,live,outside,key,restore_eq,left,roundtrip⟩

end Fastpq.Security.GuardSave
