import Fastpq.Security.ReportInputs

/-! Successful Result::branch for the two tuples consumed by verify_bound.
The frame is private, with the caller stack temporarily named .result.
The transfer returns the visible memory and forgets volatile registers.
Uninitialized padding is represented by an arbitrary word. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_chains(

namespace Fastpq.Security.ReportTry
open Native.Abi (Relation)
open ReportMachine ReportInputs ReportCode
set_option maxRecDepth 16384
set_option maxHeartbeats 15000000

def body : Nat → List Nat
  | 3773984 => [0xd10483ff,0xa9106ffc,0xa9117bfd,0x910443fd,0xf90013e8,0xf90017e0,0x79400008,0x53003d08,0x529fffe9,0x6b090108,0x9a9f07e8,0x37000048,0x14000012,0xf94017e1,0x9100c3e0,0xf90007e0,0x52800d08,0xaa0803e2,0xf9000fe2,0x94009345,0xf94007e1,0xf9400fe2,0xd101e3a0,0xf9000be0,0x94009340,0xf94013e0,0xf9400be1,0xf9400fe2,0x9400933c,0x1400000a,0xf94013e9,0xf94017e8,0xf940050a,0xf9400908,0xf900052a,0xf9000928,0x529fffe8,0x79000128,0x14000001,0xa9517bfd,0xa9506ffc,0x910483ff,0xd65f03c0]
  | 3774320 => [0xd10503ff,0xa9126ffc,0xa9137bfd,0x9104c3fd,0xf90013e8,0xf90017e0,0x79400008,0x53003d08,0x529fffe9,0x6b090108,0x9a9f07e8,0x37000048,0x14000012,0xf94017e1,0x910143e0,0xf90007e0,0x52800d08,0xaa0803e2,0xf9000fe2,0x940092f1,0xf94007e1,0xf9400fe2,0xd101e3a0,0xf9000be0,0x940092ec,0xf94013e0,0xf9400be1,0xf9400fe2,0x940092e8,0x1400000e,0xf94013e9,0xf94017e8,0x3cc08100,0x3d800fe0,0xf9400d08,0xf90023e8,0x3dc00fe0,0x3c808120,0xf94023e8,0xf9000d28,0x529fffe8,0x79000128,0x14000001,0xa9537bfd,0xa9526ffc,0x910503ff,0xd65f03c0]
  | _ => []

def bytes (pc : Nat) := (body pc).flatMap Link.LoadedImage.little

def read : List UInt8 → Option (List Nat)
  | [] => some []
  | a::b::c::d::rest => (read rest).map ((Link.LoadedImage.decode a b c d).toNat :: ·)
  | _ => none

theorem fetched (pc : Nat) : read (bytes pc) = some (body pc) := by
  by_cases h : pc = 3773984
  · subst pc; rfl
  by_cases h' : pc = 3774320
  · subst pc; rfl
  simp [bytes,body,read]

/-- Each frame saves two pairs above the local scratch space. Match the
inverse instructions and RET before abstracting the paired operations. -/
def framed (ws : List Nat) : Bool :=
  let tail := ws.drop (ws.length-4)
  (ws.take 4 == [0xd10483ff,0xa9106ffc,0xa9117bfd,0x910443fd] &&
    tail == [0xa9517bfd,0xa9506ffc,0x910483ff,0xd65f03c0]) ||
  (ws.take 4 == [0xd10503ff,0xa9126ffc,0xa9137bfd,0x9104c3fd] &&
    tail == [0xa9537bfd,0xa9526ffc,0x910503ff,0xd65f03c0])

/-- Only volatile registers, X0/X8/X9-based caller accesses and
private frame slots strictly below the first saved pair. -/
def scratchSafe : Op → Bool
  | .ldr d a k | .str d a k =>
    decide (d ≤ 10 ∧ ((a = 31 ∧ k+8 ≤ 0x100) ∨ a = 0 ∨ a = 8 ∨ a = 9))
  | .ldrQ 0 a k | .strQ 0 a k =>
    decide ((a = 31 ∧ k+16 ≤ 0x100) ∨ a = 8 ∨ a = 9)
  | _ => false

/-- Decode the LDRH through X0 and the two control transfers. The
successful target precedes MOV W8,#65535, STRH W8,[X9] and B epilogue. -/
def actions (ws : List Nat) : Option (List Op) := do
  guard (framed ws)
  let save := (ws.drop 4).take 2
  guard (save == [0xf90013e8,0xf90017e0] && ws[6]? == some 0x79400008)
  let .tag16 _ ← BodyDecoder.step ((ws.drop 6).take 5).reverse 11 (← ws[11]?) | none
  let .jump j ← BodyDecoder.step [] 12 (← ws[12]?) | none
  let stop := ws.length-7
  guard (13 ≤ j ∧ j ≤ stop)
  guard ((ws.drop stop).take 3 == [0x529fffe8,0x79000128,0x14000001])
  let work := (ws.drop j).take (stop-j)
  let ops := (save ++ work).map fun w =>
    if w = 0x3c808120 then .strQ 0 9 8 else decode 0 0 w
  guard (ops.all scratchSafe)
  return ops

def rebase : Value → Value
  | .ptr .stack i => .ptr .result i
  | _ => .absent

def frame (s : State) : State :=
  {mem := fun a i => if a = .result then s.mem .stack i else .absent,
   regs := fun i => rebase (s.regs i)}

def tagWord (v : Value) (padding : UInt64) :=
  let bits := match v with
    | .num n => n
    | _ => padding.toNat
  Value.num ((bits / 65536 % 2^48)*65536 + 65535)

theorem tag_ok (v : Value) (padding : UInt64) : OkTag (tagWord v padding) := by
  let n := match v with
    | .num w => w
    | _ => padding.toNat
  let k := n / 65536 % 2^48 * 65536 + 65535
  have small : k < 2^64 := by unfold k; omega
  refine ⟨k.toUInt64,?_,?_⟩
  · rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt small]
    rfl
  · rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt small]
    unfold k
    omega

theorem tag_padding (old padding : UInt64) :
    tagWord (.num old.toNat) padding = .num (old.toNat / 65536 * 65536 + 65535) := by
  have bound := old.toNat_lt
  have high : old.toNat / 65536 < 2^48 := by omega
  exact congrArg (fun n => Value.num (n*65536+65535)) (Nat.mod_eq_of_lt high)

def copy (pc : Nat) (s : State) (padding : UInt64) : Option Memory := do
  let ops ← actions (← read (bytes pc))
  let saved ← (ops.take 2).foldlM instruction (frame s)
  -- Equality clears X8 in CSET NE, leaving the comparison constant in W9.
  let compared := setReg (setReg saved 8 (.num 0)) 9 (.num 65535)
  let t ← (ops.drop 2).foldlM instruction compared
  let .ptr .result d := t.regs 9 | none
  let m := store t.mem .result d (tagWord (t.mem .result d) padding)
  return fun a i => if a = .stack then m .result i else s.mem a i

def execute (pc : Nat) (s : State) (padding : UInt64) : Option Memory := do
  let .num tag := cell s.mem (s.regs 0) 0 | none
  guard (tag % 65536 = 65535)
  copy pc s padding

theorem execute_ok (pc : Nat) (s : State) (padding : UInt64)
    (h : OkTag (cell s.mem (s.regs 0) 0)) :
    execute pc s padding = copy pc s padding := by
  obtain ⟨tag,e,h⟩ := h
  simp [execute,e,h,guard]

theorem unsuccessful (pc : Nat) (s : State) (padding tag : UInt64)
    (h : cell s.mem (s.regs 0) 0 = .num tag.toNat) (bad : tag.toNat % 65536 ≠ 65535) :
    execute pc s padding = none := by
  simp [execute,h,bad,guard]

/-- Overlay exactly the source fields. The next lemma proves this
rewrite leaves the supplied machine state unchanged. -/
def inject (s : State) (src : Nat) (xs : List UInt64) : State :=
  {s with mem := fun a i =>
    if a = .stack ∧ src+8 ≤ i ∧ i%8 = 0 then
      match xs[(i-src)/8-1]? with
      | some v => .num v.toNat
      | none => s.mem a i
    else s.mem a i}

/-- Input from authenticate or check_chains. No destination facts. -/
structure Source (a : State) (src : Nat) (xs : List UInt64) : Prop where
  tag : OkTag (a.mem .stack src)
  words : ∀ j v, xs[j]? = some v → a.mem .stack (src+8+8*j) = .num v.toNat

theorem inject_eq (s : State) (src : Nat) (xs : List UInt64) (align : src%8 = 0)
    (h : Source s src xs) : inject s src xs = s := by
  have memory : (inject s src xs).mem = s.mem := by
    funext a i
    unfold inject
    dsimp
    split
    · rename_i ok
      obtain ⟨rfl,lo,al⟩ := ok
      split
      · rename_i v hv
        have e := h.words _ v hv
        rw [show src+8+8*((i-src)/8-1) = i by omega] at e
        exact e.symm
      · rfl
    · rfl
  exact congrArg (fun m => {s with mem := m}) memory

theorem pair_success (a : State) (c : Counts) (pad : UInt64) (h : Source a 0x1f78 (pair c)) :
    ∃ m, execute 3773984 (setup a 0x1f78 0x1f10) pad = some m ∧
      SuccessfulTry (setup a 0x1f78 0x1f10) {mem := m} (pair c) ∧
      m .stack 0x188 = a.mem .stack 0x188 := by
  rw [execute_ok 3773984 (setup a 0x1f78 0x1f10) pad h.tag,← inject_eq a _ _ (by decide) h]
  refine ⟨_,rfl,⟨?_,h.tag,tag_ok _ pad,?_⟩,rfl⟩
  · constructor
    · intro i lo hi al
      have pos : i = 0x328 ∨ i = 0x330 ∨ i = 0x338 ∨ i = 0x340 ∨ i = 0x348 ∨ i = 0x350 := by omega
      rcases pos with rfl|rfl|rfl|rfl|rfl|rfl <;> rfl
    · intro j hj; rfl
  · intro j v hv
    match j with
    | 0 | 1 => cases hv; exact ⟨rfl,rfl⟩
    | _+2 => contradiction

theorem triple_success (a : State) (c : Counts) (pad : UInt64) (h : Source a 0x20b0 (triple c)) :
    ∃ m, execute 3774320 (setup a 0x20b0 0x2048) pad = some m ∧
      SuccessfulTry (setup a 0x20b0 0x2048) {mem := m} (triple c) ∧
      m .stack 0xb8 = a.mem .stack 0xb8 ∧ m .stack 0xc0 = a.mem .stack 0xc0 := by
  rw [execute_ok 3774320 (setup a 0x20b0 0x2048) pad h.tag,← inject_eq a _ _ (by decide) h]
  refine ⟨_,rfl,⟨?_,h.tag,tag_ok _ pad,?_⟩,rfl,rfl⟩
  · constructor
    · intro i lo hi al
      have pos : i = 0x328 ∨ i = 0x330 ∨ i = 0x338 ∨ i = 0x340 ∨ i = 0x348 ∨ i = 0x350 := by omega
      rcases pos with rfl|rfl|rfl|rfl|rfl|rfl <;> rfl
    · intro j hj; rfl
  · intro j v hv
    match j with
    | 0 | 1 | 2 => cases hv; exact ⟨rfl,rfl⟩
    | _+3 => contradiction

/-- External boundary at authenticate and check_chains. Each producer
supplies just its own successful Rust result. The intervening code
preserves the proof, saved arguments and the two new spills. -/
structure Leaves (r : Relation) (x : BodyArguments.Inputs UInt64) (c : Counts)
    (a d : State) (padding : UInt64) : Prop where
  saved : ∀ start, BodyArguments.prelude r x = some start → Preserved (memory start) a.mem
  initial : Source a 0x1f78 (pair c)
  plans : a.mem .stack 0x188 ≠ .absent
  between : ∀ m u, execute 3773984 (setup a 0x1f78 0x1f10) padding = some m →
    straight r 925 5 {mem := m} = some u → Carried u.mem d.mem
  chains : Source d 0x20b0 (triple c)

theorem path_from_leaves (r : Relation) (x : BodyArguments.Inputs UInt64) (c : Counts)
    (a d : State) (pad₁ pad₂ : UInt64) (h : Leaves r x c a d pad₁) :
    ∃ m, execute 3774320 (setup d 0x20b0 0x2048) pad₂ = some m ∧ Path r x c {mem := m} := by
  obtain ⟨start,entered,_⟩ := prelude_memory r x
  obtain ⟨first,done₁,ok₁,plans⟩ := pair_success a c pad₁ h.initial
  obtain ⟨last,done₂,ok₂,l,p⟩ := triple_success d c pad₂ h.chains
  refine ⟨last,done₂,start,a,{mem := first},d,entered,h.saved start entered,?_,
    ?_,(fun u => h.between first u done₁),?_,l,p⟩
  · intro t eq
    rw [(try_targets r a).1] at eq
    cases (Prod.mk.inj (Prod.mk.inj (Option.some.inj eq)).2).2
    exact ok₁
  · change first .stack 0x188 ≠ _
    rw [plans]
    exact h.plans
  · intro t eq
    rw [(try_targets r d).2] at eq
    cases (Prod.mk.inj (Prod.mk.inj (Option.some.inj eq)).2).2
    exact ok₂

theorem report_from_leaves (r : Relation) (x : BodyArguments.Inputs UInt64) (c : Counts)
    (a d : State) (pad₁ pad₂ : UInt64) (h : Leaves r x c a d pad₁) :
    ∃ m, execute 3774320 (setup d 0x20b0 0x2048) pad₂ = some m ∧
      (run (code r) 114 991 {mem := m}).map ReportExecution.inspect =
        ReportExecution.execute r (args x c) := by
  obtain ⟨m,done,path⟩ := path_from_leaves r x c a d pad₁ pad₂ h
  exact ⟨m,done,execute_from_prelude r x c {mem := m} path⟩

end Fastpq.Security.ReportTry
