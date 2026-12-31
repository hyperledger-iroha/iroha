import FastpqDeployDalekBlocks
import FastpqDeployDalekPaths

/-! Recover the initialized output and the return bit. The concrete
decompression test chooses a branch. The kernel certificate covers
both choices, without predicting the test from any key bytes. -/
namespace Fastpq.Security.DeployDalekSimulation
open DeployDalekDecode (Op reg decode)
open DeployDalekAbstract (A)
open DeployDalekMachine (State size half)
set_option maxRecDepth 20000
set_option maxHeartbeats 3000000

variable {a : A} {σ : Env} {s : State}
variable {abs : DeployDalekAbstract.Calls} {real : DeployDalekCalls.Calls}

open NoritoProof (Bytes)
open DeployDalekCalls (top)
open DeployDalekMachine (load)

theorem found {r : Option A} {f : A → Bool} (h : (r.map f).getD false = true) :
    ∃ b, r = some b ∧ f b = true := by
  cases r with
  | none => cases h
  | some b => exact ⟨b,rfl,h⟩

theorem selection (s : State) : (DeployDalekCalls.conclude s).x 0 ≤ 1 := by
  change (DeployDalekCalls.conclude s).raw 0 ≤ 1
  rw [DeployDalekReturn.last]
  generalize DeployDalekReturn.test (DeployDalekReturn.call s) = u
  unfold DeployDalekReturn.select
  simp only [State.raw,State.base,Array.getElem?_setIfInBounds_self]
  split <;> cases u.z <;> decide

theorem Models.inspect (m : Models a σ s)
    (frame : Models DeployDalekAbstract.pointFrame (fun _ => 0) t)
    (e : Ext (fun _ => 0) DeployDalekAbstract.pointFrame.clock σ a.clock)
    (h : DeployDalekAbstract.small a = true) :
    ∃ u, DeployDalekCalls.inspect t s = some u ∧ (DeployDalekCalls.conclude s).x 0 ≤ 1 := by
  obtain ⟨sp,endp⟩ := Bool.and_eq_true_iff.mp h
  obtain ⟨b,hb,pr⟩ := found endp
  obtain ⟨τ,e',mt⟩ := m.conclude hb
  have preserved := frame.preserved mt (e.trans e') pr
  have eq : a.sp = 1440 := beq_iff_eq.mp sp
  have stack := m.sp.known (by rw [eq];decide)
  have pos := stack.symm.trans eq
  have ok := mt.ok
  have bit := selection s
  refine ⟨((DeployDalekCalls.conclude s).x 0).toUInt32,?_,bit⟩
  simp only [DeployDalekCalls.inspect,m.width,m.capacity,pos,ok,preserved,bit,and_self,↓reduceIte]

theorem small (p : Bytes) (h : p.length = 160) :
    ∃ b, DeployDalekCalls.inspect (DeployDalekCalls.pointFrame p)
      (DeployDalekCalls.compareXY (DeployDalekCalls.pointFrame p)) = some b := by
  obtain ⟨a,ha,ha'⟩ := found (Bool.and_eq_true_iff.mp DeployDalekAbstract.universal).2
  obtain ⟨σ,e,m⟩ := compareXY p h ha
  obtain ⟨b,hb,_⟩ := m.inspect (pointFrame p h) e ha'
  exact ⟨b,hb⟩

structure Complete (frame s : State) : Prop where
  capacity : s.mem.size = 2560
  ok : s.ok = true
  preserved : DeployDalekCalls.preserved frame s = true
  option : (load s.mem (top+168) 8).2 = true
  status : DeployDalekCalls.tag s = 0 ∨
    (DeployDalekCalls.tag s = 1 ∧ (load s.mem (top+176) 160).2 = true)

theorem Models.tag (m : Models a σ s) (v : Nat) (lt : v < size)
    (h : DeployDalekAbstract.tag a = v+1) :
    (load s.mem (top+168) 8).2 = true ∧ DeployDalekCalls.tag s = v := by
  unfold DeployDalekAbstract.tag at h
  obtain ⟨rep,valid⟩ := m.slots ((top+168)/8) (by rw [h];exact Nat.succ_ne_zero _)
  rw [h,Nat.add_sub_cancel] at rep
  exact ⟨valid,(rep.known lt).symm⟩

theorem Models.complete (m : Models a σ s)
    (frame : Models DeployDalekAbstract.keyFrame (fun _ => 0) t)
    (e : Ext (fun _ => 0) DeployDalekAbstract.keyFrame.clock σ a.clock)
    (ok : Bool) (h : DeployDalekAbstract.outcome ok a = true) : Complete t s := by
  obtain ⟨x,payload⟩ := Bool.and_eq_true_iff.mp h
  obtain ⟨pr,tag⟩ := Bool.and_eq_true_iff.mp x
  have kept := frame.preserved m e pr
  cases ok with
  | false =>
    have opt := m.tag 0 (by decide) (beq_iff_eq.mp tag)
    exact ⟨m.capacity,m.ok,kept,opt.1,Or.inl opt.2⟩
  | true =>
    have opt := m.tag 1 (by decide) (beq_iff_eq.mp tag)
    exact ⟨m.capacity,m.ok,kept,opt.1,Or.inr ⟨opt.2,m.readReady _ _ payload⟩⟩

theorem complete (key : Bytes) (w : key.length = 32) :
    Complete (DeployDalekCalls.keyFrame key) (DeployDalekCalls.decompressed key) := by
  obtain ⟨a,ha,exits⟩ := found (Bool.and_eq_true_iff.mp DeployDalekAbstract.universal).1
  obtain ⟨σ,e,m⟩ := start key w ha
  let ok := taken (DeployDalekCalls.start (DeployDalekCalls.keyFrame key))
  have mem : ok ∈ [false,true] := by cases ok <;> simp
  obtain ⟨b,hb,out⟩ := found (List.all_eq_true.mp exits ok mem)
  obtain ⟨τ,e',m'⟩ := m.finish hb
  exact m'.complete (keyFrame key w) (e.trans e') ok out

#print axioms selection
#print axioms small
#print axioms complete
end Fastpq.Security.DeployDalekSimulation
