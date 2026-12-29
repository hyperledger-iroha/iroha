import FastpqPlatformAccess
import FastpqPlatformLocal

/-! Carry the live data, program text and binder stack permissions
through each mutation of one process. The representation by a base map
and a lazy-slot overlay is used only in the proof. -/
namespace Fastpq.Security.PlatformCoherence
open ScalarMachine (Caller)
open IteratorMapping (Process Completion)
open ImportMemory (Memory)
open ImportDispatch (Bound view after)
open ImportFrames (frame Space)
open ImportCalls (Site)
open PlatformProcess (bytes replace)
open PlatformAccess (Stored)
open PlatformLocal (Local)
open PlatformSlices (Live Ready)
set_option maxRecDepth 16384
set_option maxHeartbeats 280000
noncomputable section

structure Resident (a : Caller) (slide cache : Nat) (m : Process) (s : Memory) : Prop where
  code : GuardDalekLink.Mapped m slide
  host : PlatformLink.Mapped m cache
  data : Stored a m s
  stacks : ∀ site, ImportStack.Stack m slide (frame a site)

def changeData (m : Process) (f : Memory → Memory) := replace m (f (bytes m))

variable {a : Caller} {m : Process} {s : Memory} {slide cache : Nat} {f : Memory → Memory}

theorem visible (ok : Ready a slide) (h : Stored a m s) (cache : Nat)
    (rest : Completion) (b : Bound) : Stored a (view m slide cache rest b) s := by
  intro p live
  rw [PlatformResident.view _ _ _ _ _ (ok p live).1]
  exact h p live

private theorem outside (m : Process) (hf : Local a f) {p} (gap : ¬ Live a p) :
    changeData m f p = m p := by
  rw [changeData,PlatformProcess.replace_at,hf.outside _ _ gap,
    ← PlatformProcess.replace_at,PlatformProcess.replace_bytes]

private theorem changed (h : Stored a m s) (hf : Local a f) : Stored a (changeData m f) (f s) := by
  have eq : ∀ p, Live a p → bytes m p = s p :=
    fun p hp => PlatformProcess.bytes_at (h p hp)
  intro p live
  rw [changeData,PlatformProcess.replace_at,h p live,hf.agree _ _ eq _ live]
  rfl

private theorem writable {p} (h : IteratorProcess.CanStore m p) (v : Memory) :
    IteratorProcess.CanStore (replace m v) p := by
  intro i hi
  obtain ⟨c,found,wr,rd⟩ := h i hi
  rw [PlatformProcess.replace_at,found]
  exact ⟨_,rfl,wr,rd⟩

theorem updated (h : Resident a slide cache m s) (hf : Local a f) :
    Resident a slide cache (changeData m f) (f s) := by
  have ro : ∀ p c, m p = some c → IteratorMapping.writable c.perm = false →
      changeData m f p = m p := by
    intro p c found perm
    apply outside m hf
    intro live
    rw [h.data p live] at found
    cases found
    simp [IteratorMapping.writable] at perm
  refine ⟨GuardDalekLink.preserved h.code ro,
    PlatformLink.retained h.host (fun p c _ _ => ro p c),changed h.data hf,?_⟩
  intro site
  have t := h.stacks site
  exact ⟨t.room,t.aligned,t.fits,writable t.low _,writable t.high _,t.sep⟩

theorem commute (ok : Ready a slide) (h : Stored a m s) (hf : Local a f)
    (cache : Nat) (rest : Completion) (b : Bound) :
    changeData (view m slide cache rest b) f = view (changeData m f) slide cache rest b := by
  funext p
  by_cases hp : Live a p
  · rw [changed (visible ok h cache rest b) hf p hp,
      visible ok (changed h hf) cache rest b p hp]
  · rw [outside _ hf hp]
    simp only [view,ImportStack.image,ImportLink.overlay,ImportLink.first,IteratorProcess.store,
      ImportLink.initial,ImportGot.install,ImportGot.protect,ImportGot.initial,outside m hf hp]

private theorem gapAt {p : Nat} (site : Site) (depth : 2560 ≤ a.sp)
    (side : p < a.sp-1344 ∨ WideStack.sp a ≤ p) :
    p < frame a site-16 ∨ frame a site ≤ p := by
  have width : ImportFrames.extra site ≤ 464 := by cases site <;> decide
  unfold frame WideStack.sp at *
  omega

theorem dispatched (h : Resident a slide cache m s) (ok : Ready a slide)
    (space : Space a slide) (b : Bound) (site : Site) :
    Resident a slide cache (after m slide (frame a site) b site) s := by
  let c : ImportHistory.Call := ⟨site,frame a site,fun _ => 0⟩
  have stk := h.stacks site
  refine ⟨ImportHistory.code h.code b c stk,PlatformKeep.after h.host stk b site,?_,
    fun x => ImportHistory.keep (h.stacks x) b c⟩
  intro p live
  have side := (ok p live).2
  have gap := gapAt site space.1 side
  rw [PlatformResident.after _ _ _ _ _ stk.room gap]
  exact h.data p live

end
end Fastpq.Security.PlatformCoherence
