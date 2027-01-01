import FastpqPendingWide
import FastpqPendingCPU
import FastpqPendingLink
import FastpqPendingReply
import FastpqPendingSite

/-! Combine the pending-buffer call site, platform instruction fetches,
permission checks and return to the writer. Both paths use the original
copy arguments and the same resolved platform symbol. -/
namespace Fastpq.Security.PendingCopy.Call
open GuardSave (CPU)
open WideStack (Stack)
open NoritoProof (Bytes)
open IteratorMapping (Process)
open PayloadNative (Checked Start Workspace Lower)
open PayloadNative.Middle (Issued used)
open DeployService (Locations)
set_option maxRecDepth 20000
set_option maxHeartbeats 900000

structure Permitted (allow : Wide.Access) (call : CPU) : Prop where
  wr : ∀ i n, i+n ≤ (call.reg 2).toNat → (n = 1 ∨ n = 8 ∨ n = 32) →
    allow true ((call.reg 0).toNat+i) n = true
  rd : ∀ i n, i+n ≤ (call.reg 2).toNat → (n = 1 ∨ n = 8 ∨ n = 32) →
    allow false ((call.reg 1).toNat+i) n = true

/-- Writes use the destination range, reads the source range. Permit
only widths used by the scalar loop and the paired vector transfers. -/
def ranges (call : CPU) : Wide.Access := fun wr p n =>
  let base := (call.reg (if wr then 0 else 1)).toNat
  decide ((n = 1 ∨ n = 8 ∨ n = 32) ∧ base ≤ p ∧ p+n ≤ base+(call.reg 2).toNat)

theorem permitted (call : CPU) : Permitted (ranges call) call := by
  constructor <;> intro i n fit width <;>
    simp only [ranges,↓reduceIte,Bool.false_eq_true,decide_eq_true_eq] <;>
    exact ⟨width,by omega,by omega⟩

noncomputable def run (m : Process) (cache : Nat) (call : CPU) (allow : Wide.Access) :
    Option CPU :=
  let t := Reply.state call
  let fetch := PlatformLink.fetch m cache .copy
  let r := if t.x2 < 64 then PlatformBus.run allow fetch t 67
           else Wide.run allow fetch t (Wide.start t) 67
  r.map (Reply.restore call)

variable {disk : Stack} {s cache f : Nat} {a b call : CPU}
    {kp sigp tx : UInt64} {k sig : Bytes} {m : Process} {allow : Wide.Access}

theorem execute
    (ok : Checked disk) (x : Start disk s cache f a kp sigp tx k sig)
    (w : Workspace disk s cache f b kp sigp tx k sig)
    (issue : Issued s b call) (loc : Locations s cache)
    (bound : used b ≤ 128) (h : Link.Mapped m cache) (grant : Permitted allow call) :
    ∃ ret, Route.via call.mem s call.pc = some (ImportLoader.entry cache .copy) ∧
      run m cache call allow = some ret ∧ PayloadNative.Middle.Reply call ret ∧
      Lower kp sigp tx b.sp call ret := by
  let t := Reply.state call
  let fetch := PlatformLink.fetch m cache .copy
  let r : PlatformCPU.Result := ⟨t.lr,t.sp,t.x0,ImportMemory.copy t.mem t.x0 t.x1 t.x2⟩
  obtain ⟨sep,dst,ptr⟩ := Route.bounds x w issue bound
  have reached : (if t.x2 < 64 then PlatformBus.run allow fetch t 67
      else Wide.run allow fetch t (Wide.start t) 67) = some r := by
    split
    · rename_i short
      exact PlatformCopy.checked allow h.base t rfl short ptr (by
        change (call.reg 1).toNat+(call.reg 2).toNat ≤ 2^64
        omega) dst (.inl sep) (Nat.le_refl _)
        (fun i n fit small => grant.wr i n fit (small.imp_right Or.inl))
        (fun i n fit small => grant.rd i n fit (small.imp_right Or.inl))
    · rename_i long
      have hi : t.x2 ≤ 128 := by
        change (call.reg 2).toNat ≤ 128
        rw [issue.x2];exact bound
      exact Wide.executed h ⟨Nat.le_of_not_gt long,hi,sep,dst,
        fun i fit => grant.wr i 32 fit (.inr (.inr rfl)),
        fun i fit => grant.rd i 32 fit (.inr (.inr rfl))⟩ rfl
  refine ⟨Reply.restore call r,Route.site ok x w issue loc,?_,
    Reply.returned issue (Workspace.apart x w) bound kp sigp tx⟩
  exact congrArg (Option.map (Reply.restore call)) reached

#print axioms permitted
#print axioms execute
end Fastpq.Security.PendingCopy.Call
