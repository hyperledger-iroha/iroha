import FastpqGuardTrace
import FastpqGuardDalek
import FastpqGuardBorrow

/-! Identify every input to the validator's error codes. Decompression
takes the caller's bytes. Both comparisons use the point that passed
through the option payload and the second, nonsequential vector copy. -/
namespace Fastpq.Security.GuardStatus
open WideStack (Stack get)
open NoritoProof (Bytes)
open GuardBuffer (Effects tag localBytes unpack canonical)
open GuardTrace (observe finish strictBytes strict_kept)
set_option maxRecDepth 16384
set_option maxHeartbeats 1500000

def small (e : Effects) (key : Bytes) : UInt32 :=
  let p := e.comparisons (get (e.point key) 0 160)
  if (p.1 &&& p.2).toUInt8 = 0 then 0 else 1

def expected (e : Effects) (sp : Nat) (key : Bytes) : GuardBranch.Result :=
  let t := GuardDalekStore.tag (GuardBuffer.flag e sp key)
  let k := GuardDecision.strict key
  ⟨GuardDecision.reason key t (small e key),
   GuardBranch.path k (GuardZero.run key) t (GuardCanonical.run key),k⟩

theorem comparison (e : Effects) (sp ptr : Nat) (s : Stack)
    (ok : tag sp (unpack e sp ptr s) ≠ 0) :
    GuardTrace.test e GuardDalek.small sp (canonical e sp (unpack e sp ptr s)) =
      small e (get s ptr 32) := by
  simp only [GuardTrace.test,GuardBuffer.coordinates e sp ptr s ok,
    GuardDalek.small_eq,small]

private theorem result (key : Bytes) (n : key.length = 32) (t : UInt64) (x y : UInt32)
    (agree : t ≠ 0 → x = y) :
    GuardDecision.status (GuardDecision.strict key) (GuardZero.run key) t
      (GuardCanonical.run key) x = GuardDecision.reason key t y := by
  simp only [← GuardDecision.classification,GuardDecision.result,n,↓reduceIte]
  by_cases nz : t = 0
  · simp only [GuardDecision.status,nz,↓reduceIte]
  · rw [agree nz]

theorem observed (e : Effects) (bank : GuardSave.Bank) (sp ptr : Nat) (s : Stack)
    (sep : GuardBorrow.Outside sp ptr) :
    observe e GuardDalek.small bank sp ptr s = expected e sp (get s ptr 32) := by
  let t := strictBytes bank sp ptr s
  let d := unpack e sp ptr t
  let c := GuardCopy.copy d sp e.vectors
  unfold GuardBorrow.Outside at sep
  have a : get t ptr 32 = get s ptr 32 :=
    GuardBuffer.slice (strict_kept bank sp ptr s) ptr 32 (by omega)
  have b : get c ptr 32 = get s ptr 32 := by
    rw [show get c ptr 32 = get d ptr 32 by
      rw [show c = GuardCopy.copy d sp e.vectors from rfl,GuardCopy.copied,
          AffineFrame.apart _ _ _ _ _ (by rw [KeyStoreOps.width];omega)]]
    exact (GuardBuffer.slice (GuardBuffer.footprint e sp ptr t) ptr 32 (by omega)).trans a
  have k : tag sp d = GuardDalekStore.tag (GuardBuffer.flag e sp (get s ptr 32)) := by
    rw [← a]; exact GuardBuffer.loaded e sp ptr t
  have eq : tag sp d ≠ 0 →
      GuardTrace.test e GuardDalek.small sp (localBytes e sp 51 c) = small e (get s ptr 32) := by
    intro nz
    rw [← a]
    exact comparison e sp ptr t nz
  rw [observe,GuardBranch.exact_run]
  simp only [show strictBytes bank sp ptr s = t from rfl,show unpack e sp ptr t = d from rfl,
    show GuardCopy.copy d sp e.vectors = c from rfl,a,b]
  rw [result _ (KeyStoreOps.width ..) _ _ _ eq,k]
  rfl

theorem executed (e : Effects) (bank : GuardSave.Bank) (sp ptr : Nat) (s : Stack) (sep : GuardBorrow.Outside sp ptr) :
    GuardTrace.run e GuardDalek.small bank sp ptr s =
      some (finish e bank sp ptr s (expected e sp (get s ptr 32)).calls,expected e sp (get s ptr 32)) := by
  rw [GuardTrace.trace,observed e bank sp ptr s sep]

theorem proceeds (e : Effects) (sp : Nat) (key : Bytes) :
    (GuardBranch.resume (expected e sp key).status == 16) = GuardDecision.strict key := by
  simp only [expected,GuardBranch.resume_eq,← GuardDecision.classification,GuardDecision.observed]
  cases GuardDecision.strict key <;> rfl

end Fastpq.Security.GuardStatus
