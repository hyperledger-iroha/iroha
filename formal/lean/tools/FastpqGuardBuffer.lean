import FastpqGuardDalekStore
import FastpqGuardBranch

/-! Byte effects of the validator's four call sites. Arithmetic
responses are arbitrary functions of the actual borrowed bytes.
The private scratch at each call may change independently.
TODO: derive the remaining Dalek arithmetic and the scratch contents. -/
namespace Fastpq.Security.GuardBuffer
open WideStack (Stack get)
open NoritoProof (Bytes)
open GuardCopy (stage input result copy)
open GuardDalekStore (transfer write)
set_option maxRecDepth 16384
set_option maxHeartbeats 1000000

structure Effects where
  ratio : Bytes → Stack
  point : Bytes → Stack
  comparisons : Bytes → UInt32 × UInt32
  scratch : Nat → Stack
  vectors : GuardCopy.Bank

/-- The upper limit excludes both register pairs in the validator.
The lower limit is the bottom of the caller's 2,848-byte reservation. -/
def Keeps (sp : Nat) (s t : Stack) :=
  ∀ i, i < sp-2176 ∨ sp+368 ≤ i → t i = s i

theorem Keeps.thenKept {sp : Nat} {s t m : Stack} (h : Keeps sp s t) (k : Keeps sp t m) :
    Keeps sp s m := fun i b => (k i b).trans (h i b)

theorem slice {sp : Nat} {s t : Stack} (h : Keeps sp s t) (p n : Nat)
    (sep : p+n ≤ sp-2176 ∨ sp+368 ≤ p) : get t p n = get s p n := by
  apply List.map_congr_left
  intro i hi
  have lt := List.mem_range.mp hi
  exact h _ (by omega)

def localBytes (e : Effects) (sp site : Nat) (s : Stack) :=
  ReturnSave.scratch s (e.scratch site) (sp-2176) sp

theorem scratch (e : Effects) (sp site : Nat) (s : Stack) :
    Keeps sp s (localBytes e sp site s) := by
  intro i b
  simp only [localBytes,ReturnSave.scratch]
  split <;> first | omega | rfl

def flag (e : Effects) (sp : Nat) (key : Bytes) :=
  e.ratio key (sp-176-304+176)

def unpack (e : Effects) (sp ptr : Nat) (s : Stack) :=
  let t := stage s sp ptr
  let key := get t (input sp) 32
  let y := transfer (e.ratio key) t (sp-176-304) (sp-176)
  let f := y (sp-176+80)
  write (localBytes e sp 31 t) (result sp) f (e.point key)

theorem decoded (e : Effects) (sp ptr : Nat) (s : Stack) :
    unpack e sp ptr s = write (localBytes e sp 31 (stage s sp ptr)) (result sp)
      (flag e sp (get s ptr 32)) (e.point (get s ptr 32)) := by
  simp only [unpack,(GuardCopy.arguments s sp ptr).2.2.2,GuardDalekStore.flagLoad,flag]

theorem footprint (e : Effects) (sp ptr : Nat) (s : Stack) :
    Keeps sp s (unpack e sp ptr s) := by
  intro i hi
  rw [decoded,GuardDalekStore.outside _ _ _ _ i (by unfold result;omega),
    scratch e sp 31 _ i hi,(GuardCopy.arguments s sp ptr).2.2.1,
    WideStack.outside _ _ _ _ (by rw [KeyStoreOps.width];omega)]

def tag (sp : Nat) (s : Stack) := (GuardCopy.tag s sp).toUInt64

theorem loaded (e : Effects) (sp ptr : Nat) (s : Stack) :
    tag sp (unpack e sp ptr s) = GuardDalekStore.tag (flag e sp (get s ptr 32)) := by
  rw [tag,decoded,GuardDalekStore.observed]
  simp

def canonical (e : Effects) (sp : Nat) (s : Stack) :=
  localBytes e sp 51 (copy s sp e.vectors)

theorem copied (e : Effects) (sp : Nat) (s : Stack) :
    Keeps sp s (canonical e sp s) :=
  Keeps.thenKept (fun i h => GuardCopy.preserved s sp e.vectors i (by omega)) (scratch e sp 51 _)

theorem coordinates (e : Effects) (sp ptr : Nat) (s : Stack)
    (h : tag sp (unpack e sp ptr s) ≠ 0) :
    get (canonical e sp (unpack e sp ptr s)) sp 160 =
      get (e.point (get s ptr 32)) 0 160 := by
  have nz : flag e sp (get s ptr 32) ≠ 0 := by
    intro z
    rw [loaded,z] at h
    exact h rfl
  rw [canonical,localBytes,ReturnSave.clear _ _ _ _ _ _ (Or.inr (Nat.le_refl _)),
    GuardCopy.region,decoded,GuardDalekStore.point _ _ _ _ nz]

end Fastpq.Security.GuardBuffer
