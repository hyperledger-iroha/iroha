import FastpqDeployPhysicalCopy

/-! Execute the physical point copy and the local Dalek schedule together.
The machines agree on every vector after each instruction. Equality of
the 160-byte point at entry suffices for all subsequent loads. -/
namespace Fastpq.Security.DeployPhysicalCopy
open DeployDalekCopy (Move Book secure rows record schedule allowed applyRow entered)
open DeployDalekMachine (State load bytes size)
open DeployDalekCalls (top payload)
open DeployFile (Ready)
open DeployMapped (Placement)
open DeployFlowStage (lane)
open WideStack (Stack get put)
set_option maxHeartbeats 260000
set_option maxRecDepth 16000

variable {disk m t : Stack} {sp slide base : Nat} {s u : State} {b : Book}

theorem slice (point : get m (base+176) 160 = payload s)
    (j : Nat) (fit : j+16 ≤ 160) :
    lane m (base+176+j) = (load s.mem (top+176+j) 16).1 := by
  rw [lane,DeployDalekMemory.loadValue]
  apply congrArg DecoderRefinement.little
  apply List.ext_getElem
  · rw [KeyStoreOps.width,DeployDalekCopy.width]
  intro i lo _
  rw [KeyStoreOps.width] at lo
  have a : j+i < (get m (base+176) 160).length := by rw [KeyStoreOps.width]; omega
  have e := List.getElem_of_eq point a
  simp only [WideStack.get,payload,bytes,List.getElem_map,List.getElem_range] at e ⊢
  rwa [Nat.add_assoc (base+176),Nat.add_assoc (top+176)]

theorem Trace.vectors (a : Trace m base t u.q b) (d : DeployDalekCopy.Trace s u b)
    (point : get m (base+176) 160 = payload s) (op : Move) (ok : allowed b op = true) :
    (perform base t u.q op).2 = (DeployDalekCopy.perform u op).q := by
  cases op with
  | fetch r j =>
    simp only [allowed,Bool.and_eq_true,decide_eq_true_eq] at ok
    have addr : (u.raw 8+(j+8))%size = top+176+j := by
      rw [d.x8]
      unfold top size; omega
    have physical : lane t (base+168+(j+8)) = lane m (base+176+j) := by
      rw [show base+168+(j+8) = base+176+j by omega]
      unfold lane
      apply congrArg DecoderRefinement.little
      apply List.map_congr_left
      intro i _
      exact a.image.other _ (by omega)
    simp only [perform,physical,slice point j ok.2,DeployDalekCopy.perform,addr,
      DeployDalekMachine.access,d.read,↓reduceIte,State.vec,State.check,
      Nat.mod_eq_of_lt (DeployDalekCopy.word s.mem (top+176+j)).2]
  | pair =>
    simp only [perform,DeployDalekCopy.perform,DeployDalekMachine.access,
      Bool.false_eq_true,↓reduceIte]

theorem Trace.corresponds (h : Ready disk slide m) (p : Placement sp slide)
    (src : DeployDalekCopy.Source s) (point : get m (sp+816+176) 160 = payload s)
    (a : Trace m (sp+816) t u.q b) (d : DeployDalekCopy.Trace s u b)
    (is : List Nat) (rs : List DeployDalekCopy.Row)
    (code : is.map instruction = rs.map (fun r => some r.move)) (ok : secure b rs = true) :
    ∃ buf, DeployPhysicalCopy.execute slide (sp+816) is t u.q =
      some (buf,(rs.foldl applyRow u).q) := by
  induction is generalizing t u b rs with
  | nil =>
    cases rs with
    | nil => exact ⟨t,rfl⟩
    | cons => cases code
  | cons i is ih =>
    cases rs with
    | nil => cases code
    | cons r rs =>
      simp only [List.map_cons,List.cons.injEq] at code
      simp only [secure,Bool.and_eq_true] at ok
      have same := a.vectors d point _ ok.1
      have next := a.step _ ok.1
      dsimp only at next
      rw [same] at next
      have model := d.execute src [r] (by simp only [secure,ok.1,Bool.and_self])
      rw [DeployPhysicalCopy.execute,a.read h p code.1,Option.bind_some]
      simp only [same]
      exact ih next model rs code.2 ok.2

theorem vectorResult {m₁ m₂ : Stack} {q : Array Nat} {a : Option (Stack × Array Nat)}
    (out : a = some (m₁,q)) (eq : a = some (m₂,u.q))
    (flow : DeployDalekCopy.run s = DeployDalekCopy.argument u) :
    q = (entered s).q := by
  rw [entered,flow]
  have e := Option.some.inj (out.symm.trans eq)
  exact congrArg Prod.snd e

theorem executedVectors (h : Ready disk slide m) (p : Placement sp slide)
    (src : DeployDalekCopy.Source s) (point : get m (sp+816+176) 160 = payload s) :
    run slide (sp+816) m s.q =
      some (put m (sp+816) (get m (sp+816+176) 160),(entered s).q) := by
  obtain ⟨q,out,_⟩ := executed h p s.q src.q
  obtain ⟨buf,eq⟩ := Trace.corresponds (u:=DeployDalekCopy.prepared s) h p src point
    (Trace.start m (sp+816) s.q src.q) src.begin indices rows decoded schedule.2.1
  have endp : sp+816+336 ≤ 2^64 := by have := p.high;omega
  have vectors : q = (entered s).q := by
    simp only [run,endp,src.q,and_self,↓reduceIte] at out
    exact vectorResult out eq (DeployDalekCopy.flow s)
  rw [out,vectors]

#print axioms slice
#print axioms Trace.vectors
#print axioms Trace.corresponds
#print axioms vectorResult
#print axioms executedVectors
end Fastpq.Security.DeployPhysicalCopy
