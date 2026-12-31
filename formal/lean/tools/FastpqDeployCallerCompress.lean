import FastpqDeployCallerMachine

/-! Two residents of the same image can have different private frame
bytes. Equal block reads suffice for their compression results to agree,
including when the block is unavailable. -/
namespace Fastpq.Security.DeployCaller
open WideStack (Stack)
open IteratorMapping (Process readX)
open PlatformProcess (bytes allow)
open DeployHash (compressEntry compress table)
open DeployService (Resident Inside)
open DeployConsumer (Image)
open ScalarMachine (Caller)
set_option maxRecDepth 24000
set_option maxHeartbeats 1100000

private theorem sameGuard {x y : Bool} {f g : Unit → Option α}
    (agree : x = y) (next : f () = g ()) :
    (guard x >>= f) = (guard y >>= g) := by
  rw [agree,show f = g by funext u; cases u; exact next]

private theorem sameCode {x y : Option α} {f g : α → Option β} {v : α}
    (left : x = some v) (right : y = some v) (next : f v = g v) :
    (x >>= f) = (y >>= g) := by
  rw [left,right]
  exact next

theorem sameCompression {disk b d d' : Stack} {sp s cache : Nat} {a : Caller} {m m' : Process}
    (img : Image disk b sp s) (ok : DeployBind.check DeployMach.fileSize disk = true)
    (h : Resident a s cache b m d) (h' : Resident a s cache b m' d')
    (same : PlatformMapped.readBlock a m = PlatformMapped.readBlock a m') :
    DeployPost.entered s a m = DeployPost.entered s a m' := by
  have cell (p : Nat) (lo : s+0x100000000 ≤ p) (hi : p < s+0x118d08000) : m p = m' p :=
    (h.image p ⟨lo,hi⟩).trans (h'.image p ⟨lo,hi⟩).symm
  have ex : ((List.range (4*117)).all fun i => (readX m (s+compressEntry+i)).isSome) =
      ((List.range (4*117)).all fun i => (readX m' (s+compressEntry+i)).isSome) := by
    rw [Bool.eq_iff_iff,List.all_eq_true,List.all_eq_true]
    apply forall_congr'
    intro i
    apply forall_congr'
    intro mem
    have bound := List.mem_range.mp mem
    unfold readX compressEntry
    rw [cell _ (by omega) (by omega)]
  have rd (p n : Nat) (lo : 0x100000000 ≤ p) (hi : p+n ≤ 0x118d08000) :
      allow m false (s+p) n = allow m' false (s+p) n := by
    rw [Bool.eq_iff_iff,PlatformProcess.allow_iff,PlatformProcess.allow_iff]
    apply and_congr_right
    intro _
    apply forall_congr'
    intro i
    apply forall_congr'
    intro small
    rw [cell _ (by omega) (by omega)]
  have left : Image disk (bytes m) sp s := ⟨img.accepted,img.layout,img.text.afterReturn h.same⟩
  have right : Image disk (bytes m') sp s := ⟨img.accepted,img.layout,img.text.afterReturn h'.same⟩
  have good := (DeployBind.accepted ok).1
  have code {v : Stack} (image : Image disk v sp s) :
      DeployFile.instructions v s (s+compressEntry) 117 = some compress := by
    have words := DeployVerify.readCode image DeployHash.lengths.2.2.2.2.1 (by decide)
      DeployHash.lengths.2.2.2.2.2.2.2 (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp good).1).2
    rw [DeployHash.lengths.2.1] at words
    exact words
  have seed := (DeployHash.read left good).1.trans (DeployHash.read right good).1.symm
  have ks := (DeployHash.read left good).2.trans (DeployHash.read right good).2.symm
  unfold DeployHash.constants at ks
  unfold DeployPost.entered
  rw [same]
  apply bind_congr
  intro block
  congr 1
  refine sameGuard ex ?_
  refine sameCode (code left) (code right) ?_
  simp only [(DeployHash.operands img.layout.page).deployed,seed,ks,
    rd 0x113695be0 16 (by decide) (by decide),rd 0x11362dea0 48 (by decide) (by decide),
    rd table 640 (by decide) (by decide)]

#print axioms sameCompression
end Fastpq.Security.DeployCaller
