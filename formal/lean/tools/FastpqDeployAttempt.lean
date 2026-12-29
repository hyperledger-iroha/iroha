import Std

/-! The deploy allocation unit 0 at e3ab3bf1dc1a inlines
AttemptCreditScope::innermost into AllocationBudget::try_reserve_bytes.
A thread selects one head address. The remaining pointer loads use the
same stable view. The test compares the Arc allocation bases, while the
argument of reserve_bytes is the matching frame address or null.

TODO: derive thread-local addresses, downwards links and defined pointer
loads from live Rust storage and prove the lifetime of the enclosing
attempt frames. Calls share a word-addressable view indexed by byte
addresses. Arithmetic uses natural numbers for in-bounds pointer offsets.
The reserve_bytes call itself is a parameter of dispatch. -/

-- Rust: crates/iroha_allocation/src/lib.rs::fn innermost(pool: &Pool)
-- Rust: crates/iroha_allocation/src/lib.rs::pub fn try_reserve_bytes(
-- Rust: crates/iroha_allocation/src/lib.rs::fn reserve_bytes(
namespace Fastpq.Security.DeployAttempt

abbrev Load := Nat → Nat
abbrev Registers := Nat → Nat
abbrev Incoming := List (Nat × Option Nat)

inductive Op where
  | load (dst src : Nat)
  | offset (dst src bytes : Nat)
  | tls (dst : Nat)
  | phi (dst : Nat) (arms : Incoming)

structure Branch where
  left : Nat
  right : Option Nat
  yes : Nat
  no : Nat

/-- The TLS address is supplied by llvm.threadlocal.address.p0 for
ATTEMPT_CREDITS. The initial value of its eight bytes is zero. -/
def entry : List Op :=
  [.load 4 1, .offset 5 4 8, .load 6 5, .tls 7, .load 8 7]
def initial : Branch := ⟨8,none,20,10⟩
def visit : List Op :=
  [.phi 11 [(16,some 18),(3,some 8)], .load 12 11, .offset 13 12 8, .load 14 13]
def matchesPool : Branch := ⟨14,some 6,20,16⟩
def follow : List Op := [.offset 17 11 8, .load 18 17]
def last : Branch := ⟨18,none,20,10⟩
def result : List Op := [.phi 21 [(3,none),(16,none),(10,some 11)]]
def tailArgs : List Nat := [0,1,2,21]
def coreArgs : List Nat := [27,87,152]

def operand (r : Registers) : Option Nat → Nat
  | none => 0
  | some i => r i

def write (r : Registers) (dst value : Nat) : Registers :=
  fun i => if i = dst then value else r i

def applyOp (m : Load) (tls pred : Nat) (r : Registers) : Op → Registers
  | .load dst src => write r dst (m (r src))
  | .offset dst src bytes => write r dst (r src + bytes)
  | .tls dst => write r dst tls
  | .phi dst arms => write r dst (operand r ((arms.lookup pred).getD none))

def exec (m : Load) (tls pred : Nat) (r : Registers) (ops : List Op) :=
  ops.foldl (applyOp m tls pred) r

def edge (r : Registers) (b : Branch) :=
  if r b.left = operand r b.right then b.yes else b.no

def beginCall (m : Load) (out budget bytes tls : Nat) : Registers :=
  exec m tls 0 (fun | 0 => out | 1 => budget | 2 => bytes | _ => 0) entry

def finish (m : Load) (tls pred : Nat) (r : Registers) :=
  tailArgs.map (exec m tls pred r result)

inductive From where | start | back

def prior : From → Nat | .start => 3 | .back => 16
def check : From → Branch | .start => initial | .back => last
def cursor (r : Registers) : From → Nat | .start => r 8 | .back => r 18

def probe (m : Load) (tls : Nat) (src : From) (r : Registers) :=
  exec m tls (prior src) r visit

def advance (m : Load) (tls : Nat) (src : From) (r : Registers) :=
  exec m tls 10 (probe m tls src r) follow

/-- Fuel counts visits to block 10. The empty-list and end-of-list
branches go directly to the tail call, even with no fuel left. -/
def walk (m : Load) (tls : Nat) (src : From) (r : Registers) (fuel : Nat) :
    Option (List Nat) :=
  if edge r (check src) = 20 then some (finish m tls (prior src) r)
  else if edge r (check src) = 10 then
    match fuel with
    | 0 => none
    | n+1 =>
      let p := probe m tls src r
      if edge p matchesPool = 20 then some (finish m tls 10 p)
      else if edge p matchesPool = 16 then walk m tls .back (advance m tls src r) n
      else none
  else none

def call (m : Load) (out budget bytes tls fuel : Nat) : Option (List Nat) :=
  walk m tls .start (beginCall m out budget bytes tls) fuel

def dispatch {α : Type} (reserve : Nat → Nat → Nat → Nat → α)
    (m : Load) (out budget bytes tls fuel : Nat) : Option α :=
  match call m out budget bytes tls fuel with
  | some [o,b,n,a] => some (reserve o b n a)
  | _ => none

/-- The same layout is used for the budget and retained route. The
owner is the first word. The Arc base is its word at byte offset 8. -/
def pool (m : Load) (slot : Nat) := m (m slot + 8)

def slot (budget attempt : Nat) := if attempt = 0 then budget else attempt

/-- A finite chain lists the innermost frame first. The previous link
of the last frame is null. Nonnull loads are required only on frames. -/
inductive Chain (m : Load) : Nat → List Nat → Prop where
  | nil : Chain m 0 []
  | cons {x : Nat} {xs : List Nat} (live : x ≠ 0) (owner : m x ≠ 0)
      (base : pool m x ≠ 0) (tail : Chain m (m (x+8)) xs) : Chain m x (x::xs)

def findPool (m : Load) (target : Nat) : List Nat → Nat
  | [] => 0
  | x :: more => if pool m x = target then x else findPool m target more

def pick (m : Load) (budget : Nat) (frames : List Nat) :=
  findPool m (pool m budget) frames

theorem roots (m : Load) (out budget bytes tls : Nat) :
    let r := beginCall m out budget bytes tls
    (r 0, r 1, r 2, r 6, r 8) = (out,budget,bytes,pool m budget,m tls) := rfl

theorem exhausted (m : Load) (tls : Nat) (src : From) (r : Registers) (fuel : Nat)
    (h : cursor r src = 0) :
    walk m tls src r fuel = some [r 0, r 1, r 2, 0] := by
  rw [walk.eq_def]
  have e : edge r (check src) = 20 := by
    cases src <;> simp only [cursor] at h <;> simp [edge,check,initial,last,operand,h]
  simp only [e, ite_true]
  cases src <;> rfl

theorem observed (m : Load) (tls : Nat) (src : From) (r : Registers) :
    let p := probe m tls src r
    let a := advance m tls src r
    p 11 = cursor r src ∧ p 14 = pool m (cursor r src) ∧ p 6 = r 6 ∧
    a 0 = r 0 ∧ a 1 = r 1 ∧ a 2 = r 2 ∧ a 6 = r 6 ∧ a 18 = m (cursor r src + 8) := by
  cases src <;> exact ⟨rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl⟩

theorem visitFrame (m : Load) (tls : Nat) (src : From) (r : Registers) (fuel : Nat)
    (live : cursor r src ≠ 0) :
    walk m tls src r (fuel+1) =
    if pool m (cursor r src) = r 6 then some [r 0,r 1,r 2,cursor r src]
    else walk m tls .back (advance m tls src r) fuel := by
  have toVisit : edge r (check src) = 10 := by
    cases src <;> simp only [cursor] at live <;> simp [edge,check,initial,last,operand,live]
  have cmp : edge (probe m tls src r) matchesPool =
      (if pool m (cursor r src) = r 6 then 20 else 16) := by
    cases src <;> rfl
  rw [walk, toVisit]
  dsimp only
  by_cases hit : pool m (cursor r src) = r 6
  · simp only [cmp, hit, ite_true, show (10:Nat) ≠ 20 by decide, ite_false]
    cases src <;> rfl
  · simp only [cmp, hit, ite_false, show (10:Nat) ≠ 20 by decide,
      show (16:Nat) ≠ 20 by decide, ite_true]

/-- Number of non-null frames read, up to and including a match. -/
def visits (m : Load) (target : Nat) : List Nat → Nat
  | [] => 0
  | x::xs => if pool m x = target then 1 else visits m target xs + 1

theorem bounded (m : Load) (target : Nat) (xs : List Nat) :
    visits m target xs ≤ xs.length := by
  induction xs with
  | nil => exact Nat.le_refl _
  | cons x xs ih =>
    rw [visits,List.length_cons]
    split <;> omega

/-- The lookup consumes exactly one visit per examined frame. In
particular no capacity for visiting outer frames is needed after a hit. -/
theorem measured (m : Load) (tls head : Nat) (frames : List Nat) (valid : Chain m head frames)
    (src : From) (r : Registers) (fuel : Nat) (cur : cursor r src = head) :
    walk m tls src r fuel =
      if visits m (r 6) frames ≤ fuel then some [r 0,r 1,r 2,findPool m (r 6) frames]
      else none := by
  induction valid generalizing src r fuel with
  | nil => simpa [visits,findPool] using exhausted m tls src r fuel cur
  | @cons x xs live owner base tail ih =>
    have active : cursor r src ≠ 0 := by rw [cur]; exact live
    cases fuel with
    | zero =>
      have toVisit : edge r (check src) = 10 := by
        cases src <;> simp only [cursor] at active <;> simp [edge,check,initial,last,operand,active]
      have need : ¬ visits m (r 6) (x::xs) ≤ 0 := by rw [visits]; split <;> omega
      rw [walk, toVisit]
      simp only [need, ite_false, ite_true, show (10:Nat) ≠ 20 by decide]
    | succ n =>
      rw [visitFrame _ _ _ _ _ active, cur, findPool, visits]
      by_cases found : pool m x = r 6
      · simp [found]
      · obtain ⟨_,_,_,out,budget,bytes,target,prev⟩ := observed m tls src r
        have use := ih .back (advance m tls src r) n (by rw [cursor,prev,cur])
        simp only [found,ite_false]
        rw [use,out,budget,bytes,target]
        simp

theorem walked (m : Load) (tls head : Nat) (frames : List Nat) (valid : Chain m head frames)
    (src : From) (r : Registers) (fuel : Nat) (cur : cursor r src = head)
    (enough : frames.length ≤ fuel) :
    walk m tls src r fuel = some [r 0,r 1,r 2,findPool m (r 6) frames] := by
  rw [measured m tls head frames valid src r fuel cur]
  simp only [Nat.le_trans (bounded m (r 6) frames) enough,ite_true]

theorem invoke (m : Load) (out budget bytes tls fuel : Nat) (frames : List Nat)
    (valid : Chain m (m tls) frames) (enough : frames.length ≤ fuel) :
    call m out budget bytes tls fuel = some [out,budget,bytes,pick m budget frames] :=
  walked m tls (m tls) frames valid .start (beginCall m out budget bytes tls) fuel rfl enough

theorem forwarded {α : Type} (reserve : Nat → Nat → Nat → Nat → α)
    (m : Load) (out budget bytes tls fuel : Nat) (frames : List Nat)
    (valid : Chain m (m tls) frames) (enough : frames.length ≤ fuel) :
    dispatch reserve m out budget bytes tls fuel =
      some (reserve out budget bytes (pick m budget frames)) := by
  unfold dispatch
  rw [invoke _ _ _ _ _ _ _ valid enough]

/-- The caller in Core unit 62 passes the preparation result slot,
the borrowed pool from %87 and the checked demand from %152. -/
def fromSource (m : Load) (r : Registers) (tls fuel : Nat) :=
  match coreArgs.map r with
  | [out,budget,bytes] => call m out budget bytes tls fuel
  | _ => none

theorem submitted (m : Load) (r : Registers) (tls fuel : Nat) (frames : List Nat)
    (valid : Chain m (m tls) frames) (enough : frames.length ≤ fuel) :
    fromSource m r tls fuel = some [r 27,r 87,r 152,pick m (r 87) frames] :=
  invoke m (r 27) (r 87) (r 152) tls fuel frames valid enough

/-- Rust compares the payload addresses of Arc<Pool>. A common
in-bounds offset from the allocation base preserves pointer equality. -/
theorem addresses (m : Load) (a b offset : Nat) :
    pool m a + offset = pool m b + offset ↔ pool m a = pool m b := by omega

def innermost (m : Load) (budget offset : Nat) (frames : List Nat) : Option Nat :=
  frames.find? (fun f => decide (pool m f + offset = pool m budget + offset))

theorem agrees (m : Load) (budget offset : Nat) (frames : List Nat) :
    pick m budget frames = (innermost m budget offset frames).getD 0 := by
  unfold pick innermost
  induction frames with
  | nil => rfl
  | cons x xs ih =>
    by_cases eq : pool m x = pool m budget
    · simp [findPool,List.find?,eq]
    · simp [findPool,List.find?,eq,ih]

theorem absent (m : Load) (budget head : Nat) (frames : List Nat)
    (valid : Chain m head frames) :
    pick m budget frames = 0 ↔ ∀ x ∈ frames, pool m x ≠ pool m budget := by
  unfold pick
  induction valid with
  | nil => simp [findPool]
  | @cons x xs live owner base tail ih =>
    by_cases eq : pool m x = pool m budget <;> simp [findPool,eq,ih,live]

theorem first (m : Load) (budget x : Nat) (before after : List Nat)
    (miss : ∀ y ∈ before, pool m y ≠ pool m budget) (hit : pool m x = pool m budget) :
    pick m budget (before ++ x :: after) = x := by
  unfold pick
  induction before with
  | nil => simp [findPool,hit]
  | cons f fs ih =>
    have skip := miss f (by simp)
    have more : ∀ y ∈ fs, pool m y ≠ pool m budget :=
      fun y h => miss y (List.mem_cons_of_mem f h)
    simp [findPool,skip,ih more]

theorem samePool (m : Load) (budget : Nat) (frames : List Nat) :
    pool m (slot budget (pick m budget frames)) = pool m budget := by
  unfold pick
  induction frames with
  | nil => rfl
  | cons x xs ih =>
    by_cases hit : pool m x = pool m budget
    · simp only [findPool,hit,ite_true]
      unfold slot
      split
      · rfl
      · exact hit
    · simpa [findPool,hit] using ih

/-- Two distinct refund-owner slots can refer to one shared pool. A
match returns the retained route stored in the frame, even if this is
a different pointer from the budget's default route. -/
theorem retained (m : Load) (budget x : Nat) (before after : List Nat)
    (live : x ≠ 0) (miss : ∀ y ∈ before, pool m y ≠ pool m budget)
    (hit : pool m x = pool m budget) :
    let chosen := slot budget (pick m budget (before ++ x :: after))
    chosen = x ∧ m chosen = m x ∧ m chosen + 16 = m x + 16 := by
  simp [first m budget x before after miss hit,slot,live]

theorem defaults (m : Load) (budget head : Nat) (frames : List Nat)
    (valid : Chain m head frames) (miss : ∀ y ∈ frames, pool m y ≠ pool m budget) :
    slot budget (pick m budget frames) = budget ∧
    m (slot budget (pick m budget frames)) = m budget := by
  simp [slot, (absent _ _ _ _ valid).mpr miss]

/-- Reading an initialized, empty TLS slot needs no loop visits. -/
theorem initialized (m : Load) (out budget bytes tls fuel : Nat) (zero : m tls = 0) :
    call m out budget bytes tls fuel = some [out,budget,bytes,0] :=
  invoke m out budget bytes tls fuel [] (by rw [zero]; exact .nil) (Nat.zero_le _)

/-- Different thread heads can select different refund owners for one
pool. Neither lookup follows the previous link once the head matches. -/
theorem views (m : Load) (out budget bytes a b : Nat)
    (left : m a ≠ 0) (right : m b ≠ 0)
    (sameA : pool m (m a) = pool m budget) (sameB : pool m (m b) = pool m budget)
    (distinct : m (m a) ≠ m (m b)) :
    call m out budget bytes a 1 = some [out,budget,bytes,m a] ∧
    call m out budget bytes b 1 = some [out,budget,bytes,m b] ∧
    m (slot budget (m a)) ≠ m (slot budget (m b)) := by
  have immediate (tls : Nat) (live : m tls ≠ 0) (eq : pool m (m tls) = pool m budget) :
      call m out budget bytes tls 1 = some [out,budget,bytes,m tls] := by
    let r := beginCall m out budget bytes tls
    change walk m tls .start r (0+1) = _
    rw [visitFrame m tls .start r 0 live]
    simp only [show pool m (cursor r .start) = r 6 from eq,ite_true]
    rfl
  exact ⟨immediate a left sameA,immediate b right sameB,by simpa [slot,left,right] using distinct⟩

/-- Other thread-local cells may vary. Agreement on the selected
chain and pool bases is enough to give the same tail-call arguments. -/
theorem independent (m n : Load) (out budget bytes a b fuel : Nat) (frames : List Nat)
    (left : Chain m (m a) frames) (right : Chain n (n b) frames)
    (enough : frames.length ≤ fuel) (target : pool m budget = pool n budget)
    (localPools : ∀ x ∈ frames, pool m x = pool n x) :
    call m out budget bytes a fuel = call n out budget bytes b fuel := by
  rw [invoke _ _ _ _ _ _ _ left enough,invoke _ _ _ _ _ _ _ right enough]
  have same : pick m budget frames = pick n budget frames := by
    unfold pick
    clear left right enough
    induction frames with
    | nil => rfl
    | cons x xs ih =>
      have one := localPools x (by simp)
      have more : ∀ y ∈ xs, pool m y = pool n y :=
        fun y h => localPools y (List.mem_cons_of_mem x h)
      rw [findPool, findPool, ih more, one, target]
  rw [same]

/-- An actual non-null argument comes from the linked thread-local
frames. Its retained refund owner is live and names the requested pool. -/
theorem matched (m : Load) (budget head : Nat) (frames : List Nat)
    (valid : Chain m head frames) (chosen : pick m budget frames ≠ 0) :
    pick m budget frames ∈ frames ∧ m (pick m budget frames) ≠ 0 ∧
    pool m (pick m budget frames) = pool m budget := by
  unfold pick at chosen ⊢
  induction valid with
  | nil => exact False.elim (chosen rfl)
  | @cons x xs live owner base tail ih =>
    by_cases hit : pool m x = pool m budget
    · simp [findPool,hit,owner]
    · simp only [findPool,hit,ite_false] at chosen ⊢
      have h := ih chosen
      exact ⟨List.mem_cons_of_mem _ h.1,h.2⟩

/-- A valid stable view cannot supply two different frame lists for the
same TLS head. This also fixes the selected frame for every budget. -/
theorem unique (m : Load) (head : Nat) (a b : List Nat) (left : Chain m head a)
    (right : Chain m head b) : a = b := by
  induction left generalizing b with
  | nil =>
    cases right with
    | nil => rfl
    | cons live => exact False.elim (live rfl)
  | @cons x xs live owner base tail ih =>
    cases right with
    | nil => exact False.elim (live rfl)
    | cons _ _ _ next => rw [ih _ next]

#print axioms roots
#print axioms exhausted
#print axioms observed
#print axioms visitFrame
#print axioms bounded
#print axioms measured
#print axioms walked
#print axioms invoke
#print axioms forwarded
#print axioms submitted
#print axioms addresses
#print axioms agrees
#print axioms absent
#print axioms first
#print axioms samePool
#print axioms retained
#print axioms defaults
#print axioms initialized
#print axioms views
#print axioms independent
#print axioms matched
#print axioms unique
end Fastpq.Security.DeployAttempt
