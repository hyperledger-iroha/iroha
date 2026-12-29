import FastpqFundedMemory
import FastpqFundedCell
import FastpqFundedPointers
import FastpqFundedBatch

/-! The stored slots of a completed batch or retained prefix, seen
through a 64-bit byte address. The parent supplies a block satisfying
the measured layout contract. A load beyond the initialized prefix
returns none without examining the uninitialized capacity. -/
namespace Fastpq.Security.FundedBytes
open FundedArena
open FundedMemory (Memory Block Safe Stores Reflects address)
open FundedCell (byte decode)
open FundedStorage (Holds)
open FundedBatch (Retained)
open FundedDictionary (ordered)
open FundedStatement (keys)
set_option maxHeartbeats 1800000
set_option maxRecDepth 8192

def load (mem : Memory) (base len i : Nat) : Option Interval :=
  if i < len then some (decode (fun k => mem (UInt64.ofNat (address base i + k))))
  else none

variable {a b : Arena} {t : FundedTree.Tree} {start m : Memory}
  {budget pool count credits rem : Nat} {loc : Option Nat}

theorem loaded (h : Holds b t) (image : Reflects byte b m) (i : Nat) :
    load m b.backing.address b.nodes.length i = b.nodes[i]? := by
  unfold load
  split
  · rename_i index
    have hit := List.getElem?_eq_getElem (l := b.nodes) index
    obtain ⟨left,right⟩ := FundedPointers.fields h hit
    rw [hit,FundedCell.decoded left right (image _ _ hit)]
  · rename_i away
    exact (List.getElem?_eq_none (Nat.le_of_not_gt away)).symm

structure Image (a b : Arena) (start m : Memory) : Prop where
  stores : Stores byte a.backing start m
  fields : Reflects byte b m
  slots : ∀ i, load m b.backing.address b.nodes.length i = b.nodes[i]?
  safe : ∀ i, i < b.nodes.length → Safe b.backing (address b.backing.address i)
  outside : ∀ ptr : UInt64,
    ptr.toNat < a.backing.address ∨ a.backing.address + a.backing.held ≤ ptr.toNat →
    m ptr = start ptr

theorem empty (hold : reserve budget pool count credits loc = .ready a rem) :
    a.nodes = [] := by
  have h := FundedStorage.initial hold
  obtain ⟨valid,_⟩ := prepaid hold
  have size := valid.count
  rw [h.live] at size
  exact List.eq_nil_of_length_eq_zero size.symm

/-- The same conclusion applies to a fully constructed table and to
the unchanged successful prefix returned on work-limit refusal. -/
theorem retained (hold : reserve budget pool count credits loc = .ready a rem)
    (block : Block a.backing) (final : Retained a b budget credits rem count t) (start : Memory) :
    ∃ m, Image a b start m := by
  have blank : Reflects byte a start := by
    intro i n hit
    simp [empty hold] at hit
  have valid := (prepaid hold).1
  obtain ⟨m,writes,image⟩ := FundedMemory.realized valid block blank final.edits
  obtain ⟨same,_,last⟩ := FundedArena.retained valid final.edits
  exact ⟨m,writes,image,loaded final.holds image,
    fun _ ix => FundedMemory.safe last (by rw [same];exact block) ix,
    FundedMemory.outside writes⟩

theorem allocated {c x o} (made : FundedRuntime.Allocated c x o)
    (hold : reserve budget pool (ordered (keys c x)).length credits loc = .ready a rem)
    (block : Block a.backing) (start : Memory) :
    let ks := ordered (keys c x)
    ∃ b t m, FundedBatch.run c.maxSteps a (fun _ => none) 0 ks =
        some ⟨b,o.table.path,o.table.steps,none⟩ ∧
      Retained a b budget credits rem ks.length t ∧ FundedTree.Covers t o.table ∧
      Image a b start m := by
  obtain ⟨b,t,done,keep,cover,_⟩ := FundedBatch.allocated made hold
  obtain ⟨m,stored⟩ := retained hold block keep start
  exact ⟨b,t,m,done,keep,cover,stored⟩

/-- Explicit inhabitation of the model for the whole key space with
exact credits. Address 8 is a witness in the abstract address space. -/
theorem possible (budget count : Nat) (width : count ≤ 2^32) :
    ∃ a, reserve budget budget count (32*count) (some 8) = .ready a 0 ∧ Block a.backing := by
  have small : ¬ 9223372036854775807 < 32 * count := by omega
  by_cases z : count = 0
  · subst count
    exact ⟨initial budget 0 0,by simp [reserve],.inl rfl⟩
  have nonzero : 32 * count ≠ 0 := by omega
  refine ⟨initial budget 8 count,by simp [reserve,small,nonzero],.inr ⟨by simp [initial],by simp [initial],?_⟩⟩
  change 8 + 32 * count ≤ 2^64
  omega

end Fastpq.Security.FundedBytes
