import SaltedPower

/-!
Byte-domain specialization of the classical experiment. The finite table
contains every 1,186-byte string, including noncanonical ones. The salt
must have an injective 32-byte encoding. This hiding statement does not
require any other segment to be injective, and proves no binding claim.
-/
namespace PowerInput
open Lean.Grind ClassicalTable SaltedPower
noncomputable section

def privateTag : List UInt8 := "KP/PRIVATE-POWER/1".toUTF8.data.toList
def treeTag : List UInt8 := "KP/POWER-TREE/1".toUTF8.data.toList

theorem tagSize : privateTag.length = 18 := by decide
theorem treeSize : treeTag.length = 15 := by decide

/-- Each internal part in tree.rs hashes canonical eight-byte words
    and 118 by 32-byte pages. The final hash absorbs its dedicated tag
    followed by 48-byte subdigests. -/
theorem separate (words pages parts : Nat) :
    privateTag.length + 32 + 48 + (2*33+2)*16 = 1186 ∧
    1186 ≠ 8*words + (118*32)*pages ∧
    1186 ≠ treeTag.length + 48*parts := by
  rw [tagSize,treeSize]
  omega

abbrev Input := {xs : List UInt8 // xs.length = 1186}
abbrev Tables := World Input Digest

structure Format (K : Type) where
  salt : Salt → Vector UInt8 32
  trace : Digest → Vector UInt8 48
  words : Masks K → Vector UInt8 ((2*33+2)*16)
  unique : Function.Injective salt

variable {K : Type} {q : Nat} (f : Format K)

def input (v : Private K) (p : Masks K) (s : Salt) : Input :=
  ⟨privateTag ++ ((f.salt s).toList ++ ((f.trace v.trace).toList ++ (f.words p).toList)),
    by simp only [List.length_append,Vector.length_toList,tagSize]⟩

theorem injectiveSalt (v : Private K) (p : Masks K) :
    Function.Injective (input f v p) := by
  intro s t eq
  have h := congrArg Subtype.val eq
  simp only [input] at h
  have first := List.append_inj_left (List.append_cancel_left h)
    (by rw [Vector.length_toList,Vector.length_toList])
  exact f.unique (Vector.toList_inj.mp first)

variable [Field K]

/-- For any uniform set of distinct salts the acceptance-count difference
    is at most 2q times the number of world/mask pairs. The observer can
    make arbitrary adaptive queries throughout this byte-length domain. -/
theorem byteHybrid (pub : Public K) (a b : Private K)
    (worlds : List Tables) (once : worlds.Nodup) (every : ∀ w, w ∈ worlds)
    (salts : List Salt) (unique : salts.Nodup)
    (masks : List (Masks K)) (nodup : masks.Nodup) (full : ∀ p, p ∈ masks)
    (odd : (2 : K) ≠ 0)
    (observe : Digest → Option (Masks K) → Test Input Digest q) :
    Near
      (real worlds salts masks observe (input f a) (message pub a))
      (real worlds salts masks observe (input f b) (message pub b))
      (2*(worlds.length*(masks.length*q))) :=
  both _ _ _ _ _ _ once every unique (injectiveSalt f a) _ _
    (injectiveSalt f b) (eachDigest pub a b masks odd nodup full)

#print axioms separate
#print axioms injectiveSalt
#print axioms byteHybrid
end
end PowerInput
