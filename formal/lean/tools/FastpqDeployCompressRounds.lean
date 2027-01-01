import FastpqDeployCompressRing

/-! Reconstruct the ring from process bytes at each iteration. The
instruction interpreter computes the next chaining state and schedule
word. Only the store address selected by C63 or C103 changes. -/
namespace Fastpq.Security.DeployCompress
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack sp)
open ShaSoft (Machine Ring)
open SignatureInput
open DeployPadReturn (Access Space)
open DeployService (Resident)
set_option maxRecDepth 24000
set_option maxHeartbeats 1000000

def rounds (ws : List Nat) (input : Ring) (p : Nat) (m : Process) (st : Sha.State) (t pc : Nat) :
    List UInt64 → Option (Process × Sha.State)
  | [] => if pc = 19 then some (m,st) else none
  | k :: ks => do
    guard (pc = 92 ∧ reads m p t = true)
    let (x,i,next) ← CompressLoop.tick ws input ⟨ring m p,st⟩ t k
    let out ← update m p t (x.block (ShaSoft.slot t))
    rounds ws input p out x.state i next ks

private theorem same (input : Ring) (x : Machine) (t : Nat) (k : UInt64) :
    ShaSoft.save x.block t ((ShaGraviola.tick input x t k).block (ShaSoft.slot t)) =
      (ShaGraviola.tick input x t k).block := by
  funext i
  simp only [ShaGraviola.tick,ShaSoft.save,↓reduceIte]

variable {a : Caller} {b d : Stack} {s cache : Nat} {m : Process}

theorem rounds_eq (room : Space a s cache) (acc : Access a m)
    (live : Resident a s cache b m d) (input : Ring) (x : Machine)
    (init : ring m (sp a-224) = x.block) (t : Nat) (ks : List UInt64) (n : t+ks.length = 80) :
    let y := ShaGraviola.run input x t ks
    ∃ out, rounds CompressCode.text input (sp a-224) m x.state t (if t = 80 then 19 else 92) ks =
      some (out,y.state) ∧ Effect a s cache b m out (sp a-224) (sp a-96) ∧
      ring out (sp a-224) = y.block := by
  induction ks generalizing m d x t with
  | nil =>
    have h : t = 80 := by simpa using n
    subst t
    exact ⟨m,rfl,⟨⟨_,live⟩,acc,fun _ _ => rfl⟩,init⟩
  | cons k ks ih =>
    rw [List.length_cons] at n
    have lt : t < 80 := by omega
    let y := ShaGraviola.tick input x t k
    obtain ⟨mid,step,frame,eq⟩ := update_eq room acc live t (y.block (ShaSoft.slot t))
    have next : ring mid (sp a-224) = y.block := by rw [eq,init]; exact same input x t k
    obtain ⟨_,bdy⟩ := frame.live
    obtain ⟨out,rest,post,last⟩ := ih frame.acc bdy y next (t+1) (by omega)
    refine ⟨out,?_,frame.thenDo post,last⟩
    have tick : CompressLoop.tick CompressCode.text input ⟨ring m (sp a-224),x.state⟩ t k =
        some (y,t+1,if t+1 = 80 then 19 else 92) := by
      rw [init]; exact CompressLoop.iteration _ _ _ _ lt
    simp only [rounds,show t ≠ 80 by omega,↓reduceIte,reads_eq acc,and_self,guard,
      Option.pure_def,Option.bind_eq_bind,Option.bind_some,tick,step]
    exact rest

#print axioms rounds_eq
end Fastpq.Security.DeployCompress
