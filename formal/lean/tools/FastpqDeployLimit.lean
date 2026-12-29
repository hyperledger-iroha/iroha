import Std

/-! The read guard protecting the allocation limit in the arm64 deploy
build. Unit 0 acquires the lock, unit 1 reads the poison flag and drops
the guard, and unit 0 builds the three-word result. Each failed weak
exchange feeds its observed pointer into the next iteration.

TODO: justify the queue slow paths and atomic observations from the
target library and architecture, including the provenance of masked
pointers. A finite prefix with no return gives no progress guarantee. -/

-- Rust: crates/iroha_allocation/src/lib.rs::fn reserve_bytes(
namespace Fastpq.Security.DeployLimit
abbrev Word := BitVec 64
set_option maxHeartbeats 1200000
set_option maxRecDepth 4096

/-- Block 14, followed by the proposed exchange in 23. -/
def acquire (w : Word) : Option Word :=
  if w &&& 2 = 0 ∧ w ≠ 1 ∧ w ≤ -17 then some ((w ||| 1) + 16)
  else none

/-- The queued tail with flag 8 clear needs read_unlock_contended.
On the other queued branch the pointer mask is -10, clearing bits 0 and 3. -/
def release (w : Word) : Option Word :=
  if w &&& 2 = 0 then
    let sub := w + (-17)
    some (if sub = 0 then 0 else sub ||| 1)
  else if w &&& 8 = 0 then none else some (w &&& (-10))

/-- A legal unqueued, nonsaturated lock holds zero or a nonempty
reader count. The low nibble is 1 when at least one reader is present. -/
def ordinary (w : Word) : Prop :=
  w = 0 ∨ (w &&& 15 = 1 ∧ w ≠ 1 ∧ w ≤ -17)

theorem low (w : Word) (one : w.toNat % 16 = 1) : w &&& 2 = 0 := by
  have mask : w &&& 15 = 1 := by
    apply BitVec.eq_of_toNat_eq
    rw [BitVec.toNat_and]
    exact (Nat.and_two_pow_sub_one_eq_mod w.toNat 4).trans one
  rw [show (2 : Word) = 15 &&& 2 from rfl,← BitVec.and_assoc,mask]
  rfl

theorem mark (w : Word) : (w ||| 1).toNat = w.toNat / 2 * 2 + 1 := by
  rw [BitVec.toNat_or]
  change (w.toNat ||| 1) = _
  have h := Nat.or_div_two_pow (a := w.toNat) (b := 1) (n := 1)
  have t : (w.toNat ||| 1) % 2 = 1 := Nat.or_mod_two_eq_one.mpr (.inr rfl)
  rw [show 1 / 2^1 = 0 from rfl,Nat.or_zero] at h
  omega

theorem inverse (w : Word) (ok : ordinary w) :
    acquire w = some ((w ||| 1) + 16) ∧
    release ((w ||| 1) + 16) = some w := by
  rcases ok with rfl | ⟨mask,ne,bound⟩
  · decide
  have bits := congrArg BitVec.toNat mask
  rw [BitVec.toNat_and] at bits
  have one : w.toNat % 16 = 1 := (Nat.and_two_pow_sub_one_eq_mod w.toNat 4).symm.trans bits
  have large : w.toNat ≠ 1 := fun h => ne (BitVec.eq_of_toNat_eq h)
  have le : w.toNat ≤ 2^64-17 := bound
  have next : ((w ||| 1) + 16).toNat = w.toNat + 16 := by
    rw [BitVec.toNat_add,mark]
    change (_ + 16) % 2^64 = _
    omega
  have last : ((w ||| 1) + 16 + (-17)).toNat = w.toNat-1 := by
    rw [BitVec.toNat_add,next]
    rw [show ((-17 : Word).toNat) = 2^64-17 by decide]
    rw [show w.toNat + 16 + (2^64-17) = w.toNat - 1 + 2^64 by omega,
      Nat.add_mod_right,Nat.mod_eq_of_lt (by omega)]
  have nz : ((w ||| 1) + 16 + (-17)) ≠ 0 := by
    intro h
    rw [h] at last
    change 0 = _ at last
    omega
  constructor
  · unfold acquire
    split
    · rfl
    · next h => exact (h ⟨low w one,ne,bound⟩).elim
  · unfold release
    have off : ((w ||| 1) + 16) &&& 2 = 0 := low _ (by rw [next]; omega)
    simp only [off,ite_true,nz,ite_false]
    apply congrArg some
    apply BitVec.eq_of_toNat_eq
    rw [mark,last]
    omega

theorem queued (w : Word) (busy : w &&& 2 ≠ 0) :
    acquire w = none ∧
    release w = (if w &&& 8 = 0 then none else some (w &&& (-10))) := by
  simp only [acquire,release,busy,false_and,ite_false,and_self]

theorem writer : acquire 1 = none ∧ acquire 0 = some 17 ∧ release 17 = some 0 := by decide

structure Observation where
  current : Word
  spurious : Bool

inductive Exit where
  | exchanged (old installed : Word)
  | contended (seen : Word)
  deriving DecidableEq

def step (op : Word → Option Word) (seen : Word) : List Observation → Option Exit
  | [] => if (op seen).isNone then some (.contended seen) else none
  | a :: rest =>
    match op seen with
    | none => some (.contended seen)
    | some next =>
      if a.current = seen ∧ a.spurious = false then some (.exchanged seen next)
      else step op a.current rest

inductive Failed (op : Word → Option Word) : Word → List Observation → Word → Prop
  | start (seen) : Failed op seen [] seen
  | next {seen a more last next} (cas : op seen = some next)
      (failed : ¬(a.current = seen ∧ a.spurious = false))
      (tail : Failed op a.current more last) : Failed op seen (a :: more) last

theorem retries {op seen last pre} (path : Failed op seen pre last) (tail : List Observation) :
    step op seen (pre ++ tail) = step op last tail := by
  induction path with
  | start => rfl
  | next cas failed _ ih => simp only [List.cons_append,step,cas,failed,↓reduceIte,ih]

theorem exchange {op seen history old new} :
    step op seen history = some (.exchanged old new) ↔
    ∃ pre post, history = pre ++ ⟨old,false⟩ :: post ∧ Failed op seen pre old ∧
      op old = some new := by
  constructor
  · induction history generalizing seen with
    | nil => simp [step]
    | cons a more ih =>
      rw [step]
      split
      · intro h; cases h
      · next next cas =>
        split
        · next hit =>
          intro h
          cases h
          have eq : a = ⟨old,false⟩ := by cases a; simp_all
          exact ⟨[],more,by rw [eq]; rfl,.start _,cas⟩
        · next miss =>
          intro h
          obtain ⟨pre,post,eq,path,result⟩ := ih h
          exact ⟨a::pre,post,by rw [eq]; rfl,.next cas miss path,result⟩
  · rintro ⟨pre,post,rfl,path,result⟩
    rw [retries path]
    simp [step,result]

theorem waited {op seen history old} :
    step op seen history = some (.contended old) ↔
    ∃ pre post, history = pre ++ post ∧ Failed op seen pre old ∧ op old = none := by
  constructor
  · induction history generalizing seen with
    | nil =>
      rw [step]
      cases h : op seen <;> simp only [Option.isNone,↓reduceIte] <;>
        intro hit
      · cases hit
        exact ⟨[],[],rfl,.start _,h⟩
      · contradiction
    | cons a more ih =>
      rw [step]
      split
      · next cas =>
        intro h
        cases h
        exact ⟨[],a::more,rfl,.start _,cas⟩
      · next next cas =>
        split
        · intro h; cases h
        · next miss =>
          intro h
          obtain ⟨pre,post,eq,path,result⟩ := ih h
          exact ⟨a::pre,post,by rw [eq]; rfl,.next cas miss path,result⟩
  · rintro ⟨pre,post,rfl,path,result⟩
    rw [retries path]
    cases post <;> simp [step,result]

/-- The original counter does not change during an uncontended
acquire and release with any number of spurious failures. -/
def tryAgain (w : Word) (n : Nat) := List.replicate n (Observation.mk w true) ++ [⟨w,false⟩]

theorem unchanged {op w new} (n : Nat) (proposed : op w = some new) :
    step op w (tryAgain w n) = some (.exchanged w new) := by
  apply exchange.mpr
  refine ⟨List.replicate n ⟨w,true⟩,[],rfl,?_,proposed⟩
  induction n with
  | zero => exact .start w
  | succ n ih =>
    rw [List.replicate_succ]
    exact .next proposed (by simp) ih

theorem roundTrip (w : Word) (ok : ordinary w) (n m : Nat) :
    ∃ next, step acquire w (tryAgain w n) = some (.exchanged w next) ∧
      step release next (tryAgain next m) = some (.exchanged next w) :=
  ⟨_,unchanged n (inverse w ok).1,unchanged m (inverse w ok).2⟩

/-- Primitive loads on the lock, poison byte, value and reserved count
must all use the pool behind the budget's refund route. -/
abbrev Load := Nat → Nat
def pool (m : Load) (budget : Nat) := m (m budget + 8)
def guard (m : Load) (budget : Nat) : Nat → Nat :=
  let mutex := pool m budget + 48
  fun i => if i = 0 then (if m (mutex+8) = 0 then 0 else 1)
    else if i = 8 then mutex+16 else if i = 16 then mutex else 0

theorem fields (m : Load) (budget : Nat) :
    let p := pool m budget
    let g := guard m budget
    (g 0 = 0 ↔ m (p+56) = 0) ∧ g 8 = p+64 ∧ g 16 = p+48 := by
  simp [guard,Nat.add_assoc]

#print axioms low
#print axioms mark
#print axioms inverse
#print axioms queued
#print axioms writer
#print axioms retries
#print axioms exchange
#print axioms waited
#print axioms unchanged
#print axioms roundTrip
#print axioms fields
end Fastpq.Security.DeployLimit
