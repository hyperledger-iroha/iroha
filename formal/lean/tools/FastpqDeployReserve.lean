import FastpqDeployLimit
import FastpqDeployContext

/-! AllocationBudget::reserve_bytes, unit 0 at e3ab3bf1dc1a. The two
loops start from separate atomic loads. A missing exchange event is an
unfinished execution. The capacity reply retains the observed release
token, while a grant drops that token after writing the return slot.

TODO: derive the atomic observations, stable memory, exception transfers,
contention and external calls from the linked executable. The machine
uses the target's 64-bit pointer and unsigned integer layout. -/

-- Rust: crates/iroha_allocation/src/lib.rs::fn reserve_bytes(
namespace Fastpq.Security.DeployReserve

open DeployContext (read64 encode readWritten)
open DeployResult (Image)
open DeployLimit (Load pool guard)
set_option maxHeartbeats 750000
set_option maxRecDepth 4096

def sentinel := 2^64-1
def maxBeforeClone := 9223372036854775806

structure Sample where
  current : UInt64
  spurious : Bool

inductive Stop where
  | short (seen available : Nat)
  | won (seen installed : Nat)
  deriving DecidableEq

/-- The add at 105 is a wrapping machine add. The capacity test
compares the shortfall with usub.sat, even if the limit shrank. -/
def attempt (limit retained needed : Nat) (seen : UInt64) : List Sample → Option Stop
  | [] =>
    if needed > limit - seen.toNat then some (.short seen.toNat (seen.toNat-retained))
    else none
  | a :: more =>
    if needed > limit - seen.toNat then some (.short seen.toNat (seen.toNat-retained))
    else if a.current = seen ∧ a.spurious = false then
      some (.won seen.toNat ((seen.toNat + needed) % 2^64))
    else attempt limit retained needed a.current more

theorem within {limit retained needed seen history old new}
    (fits : limit < 2^64)
    (ok : attempt limit retained needed seen history = some (.won old new)) :
    new = old + needed ∧ new < 2^64 ∧ (new ≤ limit ∨ (needed = 0 ∧ new = old)) := by
  induction history generalizing seen with
  | nil => rw [attempt] at ok; split at ok <;> cases ok
  | cons a more ih =>
    rw [attempt] at ok
    split at ok
    · cases ok
    · split at ok
      · cases ok
        have := seen.toNat_lt
        rw [Nat.mod_eq_of_lt (by omega)]
        omega
      · exact ih ok

theorem short {limit retained needed seen history old visible}
    (ok : attempt limit retained needed seen history = some (.short old visible)) :
    needed > limit - old ∧ visible = old - retained := by
  induction history generalizing seen with
  | nil =>
    rw [attempt] at ok
    split at ok <;> cases ok
    exact ⟨by assumption,rfl⟩
  | cons a more ih =>
    rw [attempt] at ok
    split at ok
    · cases ok
      exact ⟨by assumption,rfl⟩
    · split at ok
      · cases ok
      · exact ih ok

structure Inputs where
  m : Load
  budget : Nat
  scope : Nat
  bytes : UInt64
  initial : UInt64
  history : List Sample
  strong : UInt64
  token : Image
  scratch : Image

def root (x : Inputs) := pool x.m x.budget
def limit (x : Inputs) := (UInt64.ofNat (x.m (guard x.m x.budget 8))).toNat
def route (x : Inputs) := x.m (if x.scope = 0 then x.budget else x.scope)
def snapshot (x : Inputs) := UInt64.ofNat (x.m (x.m x.scope+16))
def retained (x : Inputs) :=
  if x.scope = 0 then 0 else min x.bytes.toNat (snapshot x).toNat
def needed (x : Inputs) := x.bytes.toNat - retained x
def prepaid (x : Inputs) := x.scope ≠ 0 ∧ x.bytes.toNat ≤ (snapshot x).toNat
instance (x : Inputs) : Decidable (prepaid x) := by unfold prepaid; infer_instance
def race (x : Inputs) := attempt (limit x) (retained x) (needed x) x.initial x.history

theorem addresses (x : Inputs) :
    let p := x.m (x.m x.budget+8)
    root x = p ∧ limit x = (UInt64.ofNat (x.m (p+64))).toNat ∧
    (x.scope = 0 → route x = x.m x.budget) ∧
    (x.scope ≠ 0 → route x = x.m x.scope) := by
  have h := (DeployLimit.fields x.m x.budget).2.1
  unfold limit
  rw [h]
  exact ⟨rfl,rfl,fun eq => by simp [route,eq],fun ne => by simp [route,ne]⟩

theorem balance (x : Inputs) :
    needed x + retained x = x.bytes.toNat ∧
    (prepaid x ↔ x.scope ≠ 0 ∧ needed x = 0) := by
  unfold prepaid needed retained
  split
  · simp_all
  · omega

theorem peakBound (x : Inputs) (old installed : Nat)
    (hit : race x = some (.won old installed)) :
    installed = old + needed x ∧ installed < 2^64 ∧
      (installed ≤ limit x ∨ (needed x = 0 ∧ installed = old)) :=
  within (UInt64.toNat_lt _) hit

/-- The data written before dropping the guard. Unused tail bytes
are preserved. The capacity payload moves all 48 release-token bytes. -/
inductive Answer where
  | exceeds
  | capacity (visible : Nat)
  | grant
  deriving DecidableEq

def tag : Answer → Nat
  | .exceeds => 1
  | .capacity _ => 2
  | .grant => sentinel

def reply (x : Inputs) (a : Answer) : Image := fun i =>
  if i < 8 then encode (tag a) i
  else if i < 16 then encode (if a = .grant then route x else x.bytes.toNat) (i-8)
  else if i < 24 then
    encode (match a with
      | .exceeds => limit x
      | .capacity visible => visible
      | .grant => x.bytes.toNat) (i-16)
  else match a with
  | .capacity _ =>
    if i < 32 then encode (limit x) (i-24)
    else if i < 80 then x.token (i-32) else x.scratch i
  | _ => x.scratch i

theorem first (x : Inputs) (a : Answer) : read64 (reply x a) 0 = tag a := by
  apply readWritten
  · intro i h
    simp [reply,h]
  · cases a <;> simp [tag,sentinel]

theorem header (x : Inputs) (a : Answer) :
    read64 (reply x a) 0 = sentinel ↔ a = .grant := by
  rw [first]
  cases a <;> simp [tag,sentinel]

theorem granted (x : Inputs) (addr : route x < 2^64) :
    read64 (reply x .grant) 8 = route x ∧
    read64 (reply x .grant) 16 = x.bytes.toNat := by
  constructor
  · refine readWritten _ _ _ _ ?_ addr
    intro i lt
    simp [reply,show ¬ 8+i < 8 by omega,show 8+i < 16 by omega]
  · refine readWritten _ _ _ _ ?_ x.bytes.toNat_lt
    intro i lt
    simp [reply,show ¬ 16+i < 8 by omega,show ¬ 16+i < 16 by omega,show 16+i < 24 by omega]

theorem refused (x : Inputs) (a : Answer) (no : a ≠ .grant) :
    read64 (reply x a) 8 = x.bytes.toNat := by
  refine readWritten _ _ _ _ ?_ x.bytes.toNat_lt
  intro i lt
  simp [reply,no,show ¬ 8+i < 8 by omega,show 8+i < 16 by omega]

theorem payload (x : Inputs) (visible : Nat) (fits : visible < 2^64) :
    read64 (reply x .exceeds) 16 = limit x ∧
    read64 (reply x (.capacity visible)) 16 = visible ∧
    read64 (reply x (.capacity visible)) 24 = limit x ∧
    (∀ i : Fin 48, reply x (.capacity visible) (32+i.val) = x.token i.val) := by
  have lt : limit x < 2^64 := UInt64.toNat_lt _
  refine ⟨readWritten _ _ _ _ ?_ lt,readWritten _ _ _ _ ?_ fits,readWritten _ _ _ _ ?_ lt,?_⟩
  · intro i hi; simp [reply,show ¬ 16+i < 8 by omega,show ¬ 16+i < 16 by omega,show 16+i < 24 by omega]
  · intro i hi; simp [reply,show ¬ 16+i < 8 by omega,show ¬ 16+i < 16 by omega,show 16+i < 24 by omega]
  · intro i hi; simp [reply,show ¬ 24+i < 8 by omega,show ¬ 24+i < 16 by omega,show ¬ 24+i < 24 by omega,show 24+i < 32 by omega]
  · intro i; simp [reply,show ¬ 32+i.val < 8 by omega,show ¬ 32+i.val < 16 by omega,show ¬ 32+i.val < 24 by omega,show ¬ 32+i.val < 32 by omega,show 32+i.val < 80 by omega]

#print axioms within
#print axioms short
#print axioms addresses
#print axioms balance
#print axioms peakBound
#print axioms first
#print axioms header
#print axioms granted
#print axioms refused
#print axioms payload
end Fastpq.Security.DeployReserve
