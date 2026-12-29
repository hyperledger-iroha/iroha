import Std

/-! Release of the Norito decode counters on normal and exceptional exits.

FASTPQ unit 00 inlines the normal drop. Its unwind edge calls drop glue
in the same unit. Both can call the Arc slow path in Norito unit 04.
The two definitions in FastpqDeployRelease.ll keep their original bodies.
Addresses are byte offsets in the arm64 target's address space. Each old
count is the value observed at that atomic RMW, including any concurrent
updates ordered before it. The model records a call to the allocator.

TODO: derive valid, aligned addresses and the observations from Rust thread
executions, prove allocator behavior and connect the projection to linked
machine code. A prepared counter has a separate Shared destructor. -/

-- Rust: crates/norito/src/core.rs::struct DecodeBudgetCounters
-- Rust: crates/norito/src/core.rs::impl DecodeBudgetLayer
-- Rust: crates/norito/src/core/budget_scope.rs::pub(super) enum CounterOwner
namespace Fastpq.Security.DeployRelease

inductive Event where
  | word (addr value : Nat)
  | pointer (addr value : Nat)
  | release (addr old newValue : Nat)
  | acquire
  | dealloc (addr size align : Nat)
  | shared (field : Nat)
  deriving DecidableEq

/-- LLVM atomicrmw sub with an i64 operand wraps at zero. -/
def dec (old : Nat) := (old + (2^64 - 1)) % 2^64

def slow (field p weak : Nat) : List Event :=
  [.pointer field p] ++
    if p = 2^64 - 1 then [] else
      [.release (p+8) weak (dec weak)] ++
        if weak = 1 then [.acquire, .dealloc p 40 8] else []

/-- Unit 00 blocks 9, 13, 17, 18 up to the outer lifetime.end in 19. -/
def normal (ctx tag p strong weak : Nat) : List Event :=
  [.word ctx tag] ++
    if tag = 0 then
      [.pointer (ctx+8) p, .release p strong (dec strong)] ++
        if strong = 1 then [.acquire] ++ slow (ctx+8) p weak else []
    else [.shared (ctx+8)]

/-- Loop-free SSA fragment. Each comparison has a single use in the
immediately following branch. A tail call is followed by the indicated
return block. The labels identify the original basic blocks. -/
inductive Code where
  | block (label : Nat) (body : Code)
  | word (dst src : Nat) (next : Code)
  | pointer (dst src : Nat) (next : Code)
  | gep (dst src bytes : Nat) (next : Code)
  | subRelease (dst src : Nat) (next : Code)
  | eq (reg value : Nat) (yes no : Code)
  | acquire (next : Code)
  | dealloc (reg size align : Nat) (next : Code)
  | slow (reg exitLabel : Nat)
  | shared (reg exitLabel : Nat)
  | ret

def slowIR : Code :=
  .block 1 <| .pointer 2 0 <| .eq 2 (2^64 - 1)
    (.block 9 .ret)
    (.block 4 <| .gep 5 2 8 <| .subRelease 6 5 <| .eq 6 1
      (.block 8 <| .acquire <| .dealloc 2 40 8 (.block 9 .ret))
      (.block 9 .ret))

def glueIR : Code :=
  .block 1 <| .word 2 0 <| .gep 3 0 8 <| .eq 2 0
    (.block 5 <| .pointer 6 3 <| .subRelease 7 6 <| .eq 7 1
      (.block 9 <| .acquire (.slow 3 11))
      (.block 11 .ret))
    (.block 10 <| .shared 3 11)

structure Reads where
  word : Nat → Nat
  pointer : Nat → Nat
  old : Nat → Nat

abbrev Reg := Nat → Nat

def put (r : Reg) (dst value : Nat) : Reg :=
  fun i => if i = dst then value else r i

/-- The word and pointer are stable over the drop. No path performs two
RMWs at one address. The two old counts need not be a joint snapshot. -/
def execute (m : Reads) (dropSlow : Nat → List Event) : Code → Reg → List Event
  | .block _ body, r => execute m dropSlow body r
  | .word dst src k, r =>
    let x := m.word (r src)
    .word (r src) x :: execute m dropSlow k (put r dst x)
  | .pointer dst src k, r =>
    let x := m.pointer (r src)
    .pointer (r src) x :: execute m dropSlow k (put r dst x)
  | .gep dst src bytes k, r => execute m dropSlow k (put r dst (r src + bytes))
  | .subRelease dst src k, r =>
    let x := m.old (r src)
    .release (r src) x (dec x) :: execute m dropSlow k (put r dst x)
  | .eq reg value yes no, r =>
    if r reg = value then execute m dropSlow yes r else execute m dropSlow no r
  | .acquire k, r => .acquire :: execute m dropSlow k r
  | .dealloc reg size align k, r =>
    .dealloc (r reg) size align :: execute m dropSlow k r
  | .slow reg _, r => dropSlow (r reg)
  | .shared reg _, r => [.shared (r reg)]
  | .ret, _ => []

def args (arg : Nat) : Reg := put (fun _ => 0) 0 arg

def dropSlow (m : Reads) (field : Nat) : List Event :=
  execute m (fun _ => []) slowIR (args field)

theorem slow_exact (m : Reads) (field : Nat) (recurse : Nat → List Event) :
    execute m recurse slowIR (args field) =
      slow field (m.pointer field) (m.old (m.pointer field + 8)) := by rfl

theorem glue_exact (m : Reads) (ctx : Nat) :
    execute m (dropSlow m) glueIR (args ctx) =
      normal ctx (m.word ctx) (m.pointer (ctx+8))
        (m.old (m.pointer (ctx+8))) (m.old (m.pointer (ctx+8) + 8)) := by rfl

def observed (ctx tag p strong weak : Nat) : Reads :=
  ⟨fun a => if a = ctx then tag else 0,
   fun a => if a = ctx + 8 then p else 0,
   fun a => if a = p then strong else if a = p+8 then weak else 0⟩

def cleanup (ctx tag p strong weak : Nat) :=
  let m := observed ctx tag p strong weak
  execute m (dropSlow m) glueIR (args ctx)

private theorem yes {P : Prop} [d : Decidable P] {α : Type} {x y : α} (h : P) :
    (if P then x else y) = x := by
  cases d with
  | isTrue _ => rfl
  | isFalse hn => exact False.elim (hn h)

private theorem no {P : Prop} [d : Decidable P] {α : Type} {x y : α} (h : ¬P) :
    (if P then x else y) = y := by
  cases d with
  | isFalse _ => rfl
  | isTrue hp => exact False.elim (h hp)

theorem same (ctx tag p strong weak : Nat) :
    cleanup ctx tag p strong weak = normal ctx tag p strong weak := by
  unfold cleanup
  rw [glue_exact]
  dsimp only [observed]
  have ne : p + 8 ≠ p := Nat.ne_of_gt (Nat.lt_add_of_pos_right (by decide))
  rw [yes rfl, yes rfl, yes rfl, no ne, yes rfl]

theorem owned_same (ctx p strong weak : Nat) :
    cleanup ctx 0 p strong weak = normal ctx 0 p strong weak :=
  same ..

def uniqueTrace (ctx p : Nat) : List Event :=
  [.word ctx 0, .pointer (ctx+8) p, .release p 1 0, .acquire,
   .pointer (ctx+8) p, .release (p+8) 1 0, .acquire, .dealloc p 40 8]

theorem unique (ctx p : Nat) (live : p < 2^64 - 1) :
    normal ctx 0 p 1 1 = uniqueTrace ctx p := by
  unfold normal slow
  rw [no (Nat.ne_of_lt live)]
  rfl

theorem decrement (n : Nat) (bound : n < 2^64) : dec (n+1) = n := by
  unfold dec
  rw [Nat.add_assoc, show 1 + (2^64 - 1) = 2^64 by rfl,
      Nat.add_mod_right, Nat.mod_eq_of_lt bound]

theorem strong_retained (ctx p strong weak : Nat) (more : 1 < strong) :
    normal ctx 0 p strong weak =
      [.word ctx 0, .pointer (ctx+8) p, .release p strong (dec strong)] := by
  unfold normal
  rw [no (Nat.ne_of_gt more)]
  rfl

theorem weak_retained (ctx p weak : Nat) (live : p < 2^64 - 1) (more : 1 < weak) :
    normal ctx 0 p 1 weak =
      [.word ctx 0, .pointer (ctx+8) p, .release p 1 0, .acquire,
       .pointer (ctx+8) p, .release (p+8) weak (dec weak)] := by
  unfold normal slow
  rw [no (Nat.ne_of_lt live), no (Nat.ne_of_gt more)]
  rfl

def freeCalls : List Event → List (Nat × Nat × Nat)
  | [] => []
  | .dealloc p size align :: rest => (p,size,align) :: freeCalls rest
  | _ :: rest => freeCalls rest

/-- The complete allocator call list for every pair of observed counts,
including the -1 sentinel and i64 wrap cases. -/
theorem allocator (ctx p strong weak : Nat) :
    freeCalls (normal ctx 0 p strong weak) =
      if strong = 1 then
        if p = 2^64 - 1 then [] else if weak = 1 then [(p,40,8)] else []
      else [] := by
  unfold normal slow
  cases Nat.decEq strong 1 with
  | isFalse h => rw [no h, no h]; rfl
  | isTrue h =>
    rw [yes h, yes h]
    cases Nat.decEq p (2^64 - 1) with
    | isTrue sentinel => rw [yes sentinel, yes sentinel]; rfl
    | isFalse live =>
      rw [no live, no live]
      cases Nat.decEq weak 1 with
      | isTrue last => rw [yes last, yes last]; rfl
      | isFalse other => rw [no other, no other]; rfl

#print axioms slow_exact
#print axioms glue_exact
#print axioms same
#print axioms owned_same
#print axioms unique
#print axioms decrement
#print axioms strong_retained
#print axioms weak_retained
#print axioms allocator
end Fastpq.Security.DeployRelease
