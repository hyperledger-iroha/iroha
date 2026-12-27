import Fastpq.Security.LinkedSemantics

/-! Check arm64 branch targets with a 32-bit instruction and a wrapping
64-bit program counter. The relocation proof works for any load offset.
Whether the loader maps those addresses is a separate condition. -/

namespace Fastpq.Security.Link.Loaded
open Native Live
set_option maxRecDepth 8192
set_option maxHeartbeats 4500000

/-- Sign-extend the low 26 bits of a BL instruction and scale by four. -/
def delta (word : UInt32) : UInt64 :=
  let n := (word &&& 0x03ffffff).toUInt64
  4 * (if n < 0x02000000 then n else n - 0x04000000)

/-- The branch writes the address of the next instruction to X30. -/
def bl (pc : UInt64) (word : UInt32) : Option (UInt64 × UInt64) :=
  if word >>> 26 == 37 then some (pc + delta word,pc + 4) else none

def symbol (s : Slot) (i : Nat) (id : Nat) : Bool :=
  match (words s)[i]?, symbols.find? (fun pair => pair.2.1 == id) with
  | some w, some (dest,tag,kind) =>
    tag == id && w.toUInt32.toNat == w && dest.toUInt64.toNat == dest &&
    symbols.lookup dest == some (id,kind) &&
    bl (pcAt s i).toUInt64 w.toUInt32 == some (dest.toUInt64,(pcAt s (i+1)).toUInt64)
  | _,_ => false

theorem all_symbols (s : Slot) : (fixups s).all (fun x => symbol s x.1 x.2) = true := by
  cases s <;> rfl

theorem translated {pc target ret : UInt64} {word : UInt32}
    (h : bl pc word = some (target,ret)) (offset : UInt64) :
    bl (pc + offset) word = some (target + offset,ret + offset) := by
  unfold bl at *
  split at h
  · rename_i ok
    simp only [ok,↓reduceIte]
    obtain ⟨rfl,rfl⟩ := Prod.mk.inj (Option.some.inj h)
    rw [UInt64.add_assoc pc offset,UInt64.add_comm offset (delta word),
      ← UInt64.add_assoc,UInt64.add_assoc pc offset,UInt64.add_comm offset 4,← UInt64.add_assoc]
  · contradiction

/-- Recover the Mach-O symbol by subtracting the same slide from the
computed target. Neither the address nor the link register uses a Nat. -/
theorem every_call (s : Slot) (offset : UInt64) {i id : Nat} (h : (i,id) ∈ fixups s) :
    ∃ (word : UInt32) (target : UInt64) (kind : Call),
      (words s)[i]? = some word.toNat ∧
      bl ((pcAt s i).toUInt64 + offset) word =
        some (target,(pcAt s (i+1)).toUInt64 + offset) ∧
      symbols.lookup (target - offset).toNat = some (id,kind) := by
  have ok := List.all_eq_true.mp (all_symbols s) (i,id) h
  simp only [symbol] at ok
  split at ok
  · rename_i w dest tag kind hw _
    simp only [Bool.and_eq_true,beq_iff_eq] at ok
    obtain ⟨⟨⟨⟨_,width⟩,addr⟩,found⟩,land⟩ := ok
    refine ⟨w.toUInt32,dest.toUInt64 + offset,kind,?_,translated land offset,?_⟩
    · rw [width]; exact hw
    · rw [UInt64.add_sub_cancel,addr,found]
  · contradiction

#check every_call
#print axioms all_symbols
#print axioms translated
#print axioms every_call

end Fastpq.Security.Link.Loaded
