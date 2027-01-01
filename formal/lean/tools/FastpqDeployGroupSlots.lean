import FastpqDeployGroupSpace
import FastpqDeployGroupField
import FastpqDeployGroupOperands

/-! Project the three source fields of the final coordinate products
from the completed local limb stack to the mapped group frame. The
writes occur in order. Both X23 fields and the shared X24 operand
must still be readable after the third write. -/
namespace Fastpq.Security.DeployGroup
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (get sp)
open PlatformProcess (allow bytes)
open GroupScan (Field unpack)
open GroupVariable (field)
open ReturnFrame (groupSP)
open DecoderRefinement (writeLE)
open DeployService (Resident)
open DeployPadReturn (Space Access frameStart frameLayout productPermissions
  patch patch_live patch_allow patch_away patch_read)
set_option maxRecDepth 24000
set_option maxHeartbeats 800000

/-- The first two operands are adjacent. The inverse lies at offset
288, leaving the intervening 64 bytes untouched. -/
def stage (a : Caller) (m : Process) (out : GroupLookup.Stack) : Option Process := do
  let base := groupSP a
  let first ← putField m (base+160) (field out 160)
  let second ← putField first (base+192) (field out 192)
  putField second (base+288) (field out 288)

variable {a : Caller} {m : Process} {s cache ptr : Nat} {b d : WideStack.Stack}

private theorem storeSlot {off : Nat} {x : Field} (fit : GroupWords.Fits x)
    (room : Space a s cache) (acc : Access a m) (live : Resident a s cache b m d)
    (slot : off = 160 ∨ off = 192 ∨ off = 288) :
    ∃ t, putField m (groupSP a+off) x = some t ∧
      (∃ d', Resident a s cache b t d') ∧ Access a t ∧
      get (bytes t) (groupSP a+off) 32 = writeLE 32 (unpack x) ∧
      ∀ q, q+32 ≤ groupSP a+off ∨ groupSP a+off+32 ≤ q →
        get (bytes t) q 32 = get (bytes m) q 32 := by
  obtain ⟨_,wr,hi⟩ := productPermissions room acc off slot
  let p := groupSP a+off
  let v := writeLE 32 (unpack x)
  have size : v.length = 32 := CompactFields.width ..
  have lo : sp a-1696 ≤ p := by unfold p; rw [frameStart]; omega
  have high : p+v.length ≤ sp a+641 := by unfold p; omega
  refine ⟨patch m p v,putField_eq fit wr,⟨_,patch_live room live p v lo high⟩,
    acc.same (patch_allow m p v),?_,?_⟩
  · have read := patch_read (m:=m) (p:=p) (v:=v) (by rw [size]; exact wr)
    rw [size] at read
    exact read
  · intro q apart
    exact patch_away m p v q 32 (by unfold p; omega)

theorem staged {out : GroupLookup.Stack} (fit : OperandsFit out)
    (room : Space a s cache) (acc : Access a m) (live : Resident a s cache b m d)
    (apart : ptr+32 ≤ groupSP a ∨ sp a+641 ≤ ptr) :
    ∃ t, stage a m out = some t ∧
      (∃ d', Resident a s cache b t d') ∧ Access a t ∧
      get (bytes t) ptr 32 = get (bytes m) ptr 32 ∧
      ∀ off, off = 160 ∨ off = 192 ∨ off = 288 →
        getField t (groupSP a+off) = some (field out off) := by
  obtain ⟨u,hx,⟨_,lu⟩,au,x,kx⟩ := storeSlot (off:=160) fit.1 room acc live (by decide)
  obtain ⟨v,hy,⟨_,lv⟩,av,y,ky⟩ := storeSlot (off:=192) fit.2.1 room au lu (by decide)
  obtain ⟨t,hz,lt,atEnd,z,kz⟩ := storeSlot (off:=288) fit.2.2 room av lv (by decide)
  refine ⟨t,?_,lt,atEnd,?_,?_⟩
  · simp only [stage,Option.bind_eq_bind,Option.bind_some,hx,hy,hz]
  · have := frameLayout room
    rw [kz ptr (by omega),ky ptr (by omega),kx ptr (by omega)]
  · intro off slot
    have read := (productPermissions room atEnd off slot).1
    rcases slot with rfl|rfl|rfl
    · exact getField_eq fit.1 read ((kz _ (by omega)).trans ((ky _ (by omega)).trans x))
    · exact getField_eq fit.2.1 read ((kz _ (by omega)).trans y)
    · exact getField_eq fit.2.2 read z

#print axioms staged
end Fastpq.Security.DeployGroup
