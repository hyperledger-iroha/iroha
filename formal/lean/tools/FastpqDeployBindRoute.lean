import FastpqDeployBindFetch
import FastpqDeployBindRecords

/-! Follow the two B instructions and the stub's indirect tail transfer.
If the word still names a lazy helper, follow its LDR and the shared
stub to the binder. No postcondition is imposed on the binder PC. -/
namespace Fastpq.Security.DeployBind
open DeployFile (instructions)
open DeployMachFix (lazyBytes eagerBytes)
open WideStack (Stack get)
open DecoderRefinement (writeLE little)
open GuardControl (target shifted)
open ImportProvider (ascii)
set_option maxRecDepth 30000
set_option maxHeartbeats 1400000
variable {m : Stack} {s : Nat}

def jump (m : Stack) (s pc : Nat) : Option Nat := do
  let [w] ← instructions m s pc 1 | none
  guard (w/2^26 = 5)
  return target pc w

def via (m : Stack) (s pc : Nat) : Option Nat := do
  let p ← jump m s pc
  let q ← jump m s p
  ContextStubs.stub q (← instructions m s q 3)

def tail (m : Stack) (s pc : Nat) : Option Nat := do
  let a ← via m s pc
  return little (get m a 8)

structure Transfer where
  offset : Nat
  owner : Nat
  pc : Nat
  request : Request
  deriving DecidableEq

def resolveAt (m : Stack) (s helper : Nat) : Option Transfer := do
  let ws ← instructions m s helper 2
  let (entry,offset) ← ContextStubs.literal helper (ws ++ [little (get m (helper+8) 4)])
  let (owner,slot) ← binder entry (← instructions m s entry 6)
  let req ← lazyAt offset lazyBytes
  return ⟨offset,owner,little (get m slot 8),req⟩

private theorem step {pc w dst : Nat} (h : instructions m s (s+pc) 1 = some [w])
    (safe : pc ≥ 2^28) (op : w/2^26 = 5) (toDst : target pc w = dst) :
    jump m s (s+pc) = some (s+dst) := by
  rw [jump,h]
  simp only [Option.bind_eq_bind,Option.bind_some,op,guard,↓reduceIte,GuardControl.shifted s pc w safe,toDst]
  rfl

private theorem chain {α β : Type} {x : Option α} {y : α} {f : α → Option β} {out : Option β}
    (ok : x = some y) (rest : f y = out) : x.bind f = out := by rw [ok]; exact rest

theorem routes (f : Fetched m s) (page : s%16384 = 0) :
    via m s (s+DeployHash.zero) = some (s+0x117e8c288) ∧
    via m s (s+DeployHash.copy) = some (s+0x117e8c4f0) := by
  obtain ⟨z,c,_⟩ := addresses page
  constructor
  · have a := step (dst:=0x10f8209b8) f.z₀ (by decide) rfl rfl
    have b := step (dst:=0x11209db40) f.z₁ (by decide) rfl rfl
    unfold via
    refine chain a ?_
    refine chain b ?_
    exact chain f.z₂ z
  · have a := step (dst:=0x10f820a4c) f.c₀ (by decide) rfl rfl
    have b := step (dst:=0x11209dedc) f.c₁ (by decide) rfl rfl
    unfold via
    refine chain a ?_
    refine chain b ?_
    exact chain f.c₂ c

theorem destination {pc a v : Nat} (path : via m s pc = some a)
    (raw : get m a 8 = writeLE 8 v) (fit : v < 2^64) : tail m s pc = some v := by
  unfold tail
  refine chain path ?_
  change some (little (get m a 8)) = _
  rw [raw, CompactFields.little_write 8 v fit]

theorem cold (f : Fetched m s) (page : s%16384 = 0) {v : UInt64}
    (binderPC : get m (s+0x117e88b88) 8 = writeLE 8 v.toNat) :
    resolveAt m s (s+0x11209e860) = some
      ⟨0x83e,s+0x117ed2e70,v.toNat,⟨0x117e8c288,2,ascii "_bzero"⟩⟩ ∧
    resolveAt m s (s+0x11209ebfc) = some
      ⟨0xddc,s+0x117ed2e70,v.toNat,⟨0x117e8c4f0,2,ascii "_memcpy"⟩⟩ := by
  obtain ⟨_,_,z,c,b⟩ := addresses page
  have read : little (get m (s+0x117e88b88) 8) = v.toNat := by
    rw [binderPC,CompactFields.little_write _ _ v.toNat_lt]
  constructor
  · unfold resolveAt
    refine chain f.z₃ ?_
    rw [f.z₄]
    refine chain z ?_
    refine chain f.shared ?_
    refine chain b ?_
    refine chain records.bzero ?_
    rw [read]; rfl
  · unfold resolveAt
    refine chain f.c₃ ?_
    rw [f.c₄]
    refine chain c ?_
    refine chain f.shared ?_
    refine chain b ?_
    refine chain records.memcpy ?_
    rw [read]; rfl

#print axioms routes
#print axioms destination
#print axioms cold
end Fastpq.Security.DeployBind
