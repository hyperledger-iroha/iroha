import FastpqDeployDalekFlowAccess

/-! Track the operands read by each scalar and SIMD instruction.
Overwriting a register can establish equality even when the old
destination differs. -/
namespace Fastpq.Security.DeployDalekFlow
open DeployDalekDecode (Op decode reg)
open DeployDalekMachine (State size half page sext)
open DeployDalekAbstract (mask field patch unit)
open DeployDalekWords
open DeployDalekCalls (top)
open DeployWords (blackBox blackBoxEntry step1 step1Entry decompress decompressEntry
  smallOrder smallOrderEntry)
set_option maxRecDepth 35000
set_option maxHeartbeats 3000000

variable {a b : T} {s t u v : State} {x y z i : Nat}


theorem register (w shift : Nat) : reg w shift < 32 := Nat.mod_lt _ (by decide)

theorem Rel.op (m : Rel a s t) (pc w : Nat) (kind : Op) :
    Sim (DeployDalekFlow.op pc w a kind) (DeployDalekMachine.op pc w s kind)
      (DeployDalekMachine.op pc w t kind) := by
  have gd := m.clean _ (register w 0)
  have gn := m.clean _ (register w 5)
  have gm := m.clean _ (register w 16)
  have ga := m.clean _ (register w 10)
  have vd := m.vecs _ (register w 0)
  have vn := m.vecs _ (register w 5)
  have vm := m.vecs _ (register w 16)
  cases kind <;> simp only [DeployDalekFlow.op,DeployDalekMachine.op]
  case loadStore => exact m.single _ _ _
  case pair => exact m.double _ _
  case addr =>
    have bound : page pc w < size := Nat.mod_lt _ (by decide)
    exact (m.put _ (Agree.constant _ bound).norm).sim
  case literal => exact (m.constPut _ _).sim
  case plus => exact (m.shift _ _ (register w 5) (fun v => v + (w >>> 10)%4096)).sim
  case minus => exact (m.shift _ _ (register w 5) (fun v => v + size - (w >>> 10)%4096)).sim
  case orX =>
    split
    · rename_i h
      rw [h,show s.x 31 ||| s.x (reg w 16) = s.x (reg w 16) from Nat.zero_or _,
        show t.x 31 ||| t.x (reg w 16) = t.x (reg w 16) from Nat.zero_or _]
      exact (m.put _ (m.scalar _ (register w 16)).norm).sim
    · refine Rel.sim (m.data _ _ ?_)
      intro h
      obtain ⟨l,r⟩ := Bool.and_eq_true_iff.mp h
      rw [gn l,gm r]
  case adds =>
    refine Rel.sim (Rel.conditions (m.data _ _ ?_) _ _ _ _ _ ?_) <;>
      intro h <;> obtain ⟨l,r⟩ := Bool.and_eq_true_iff.mp h <;>
      rw [gn l,gm r] <;> simp
  case cmp =>
    refine Rel.sim (m.conditions _ _ _ _ _ ?_)
    intro h
    obtain ⟨l,r⟩ := Bool.and_eq_true_iff.mp h
    rw [gn l,gm r];exact ⟨rfl,rfl⟩
  case testByte =>
    refine Rel.sim (m.conditions _ _ _ _ _ ?_)
    intro h;rw [gn h];exact ⟨rfl,rfl⟩
  case eq | ne =>
    refine Rel.sim (m.data _ _ ?_)
    intro h
    rw [(m.flags h).2]
  case adc =>
    refine Rel.sim (m.data _ _ ?_)
    intro h
    simp only [Bool.and_eq_true] at h
    rw [gn h.1.1,gm h.1.2,(m.flags h.2).1]
  case inc =>
    refine Rel.sim (m.data _ _ ?_)
    intro h
    simp only [Bool.and_eq_true] at h
    rw [gn h.1,(m.flags h.2).1]
  case insert =>
    refine Rel.sim (m.data _ _ ?_)
    intro h
    rw [gd h]
  case invert | bias =>
    refine Rel.sim (m.data _ _ ?_)
    intro h
    rfl
  case mask51 | mask8 | mask1 | bitfield | narrow =>
    refine Rel.sim (m.data _ _ ?_)
    intro h
    rw [gn h]
  case bfi =>
    refine Rel.sim (m.data _ _ ?_)
    intro h
    simp only [Bool.and_eq_true] at h
    rw [gd h.1,gn h.2]
  case timesAdd | wide =>
    refine Rel.sim (m.data _ _ ?_)
    intro h
    simp only [Bool.and_eq_true] at h
    rw [gn h.1.1,gm h.1.2,ga h.2]
  case timesHi | extract | add | sub | andX | andW | orW =>
    refine Rel.sim (m.data _ _ ?_)
    intro h
    simp only [Bool.and_eq_true] at h
    rw [gn h.1,gm h.2]
  case low | high =>
    refine Rel.sim (m.data _ _ ?_)
    intro h
    rw [vn h]
  case fromX | dup =>
    refine Rel.sim (m.vec _ _ ?_)
    intro h
    rw [gn h]
  case zero =>
    refine Rel.sim (m.vec _ _ ?_)
    intro h
    rfl
  case zip | ext | vsub | vadd | vand | vor =>
    refine Rel.sim (m.vec _ _ ?_)
    intro h
    simp only [Bool.and_eq_true] at h
    rw [vn h.1,vm h.2]
  case acc =>
    refine Rel.sim (m.vec _ _ ?_)
    intro h
    simp only [Bool.and_eq_true] at h
    rw [vd h.1,vn h.2]
  case sel | keep | replace =>
    refine Rel.sim (m.vec _ _ ?_)
    intro h
    simp only [Bool.and_eq_true] at h
    rw [vd h.1.1,vn h.1.2,vm h.2]
  all_goals exact Sim.empty _ _

#print axioms Rel.op
end Fastpq.Security.DeployDalekFlow
