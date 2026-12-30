import FastpqDeployPadReturnWrite
import FastpqDeployPadReturnAccess

/-! Commit the padding cursor and single-block result in the mapped frame.
The tag precedes the payload, and neither write touches the chaining state. -/
namespace Fastpq.Security.DeployPadReturn
open IteratorMapping (Process)
open ScalarMachine (Caller)
open NoritoProof (Bytes)
open WideStack (Stack get sp)
open PlatformProcess (allow bytes)
open DeployService (Resident)
open DecoderRefinement (writeLE)
set_option maxRecDepth 24000
set_option maxHeartbeats 700000

def commit (m : Process) (base used : Nat) (object : Bytes) : Option Process := do
  guard (object.length = 129)
  guard (allow m true (base+496) 8)
  let t := patch m (base+496) (writeLE 8 used)
  guard (allow t true (base+512) 129)
  return patch t (base+512) object

private theorem splitObject {d : Stack} {p : Nat} {block : Bytes}
    (read : get d p 129 = 0::block) :
    d p = 0 ∧ get d (p+1) 128 = block := by
  have split (n : Nat) : get d p (1+n) = get d p 1 ++ get d (p+1) n := by
    simp only [WideStack.get,List.range_add,List.map_append,List.map_map,
      Function.comp_def,Nat.add_assoc]
  have eq : d p :: get d (p+1) 128 = 0::block := (split 128).symm.trans read
  exact List.cons.inj eq

theorem committed {a : Caller} {s cache : Nat} {b d : Stack} {m : Process} {block : Bytes}
    (room : Space a s cache) (acc : Access a m) (h : Resident a s cache b m d)
    (len : block.length = 128)
    (init : ScalarWords.load 8 (get (bytes m) (sp a+304) 64) = ChallengeProgram.ivWords) :
    ∃ out final, commit m (sp a) 0 (0::block) = some out ∧ Resident a s cache b out final ∧
      Access a out ∧ bytes out (sp a+512) = 0 ∧ get (bytes out) (sp a+513) 128 = block ∧
      ScalarWords.load 8 (get (bytes out) (sp a+304) 64) = ChallengeProgram.ivWords := by
  let t := patch m (sp a+496) (writeLE 8 0)
  let out := patch t (sp a+512) (0::block)
  have width : (0::block).length = 129 := by rw [List.length_cons,len]
  have first := acc true (sp a+496) 8 (by omega) (by omega)
  have mid := patch_live room h (sp a+496) (writeLE 8 0) (by omega)
    (by rw [CompactFields.width]; omega)
  have accessMid : Access a t := acc.same (patch_allow _ _ _)
  have second := accessMid true (sp a+512) 129 (by omega) (by omega)
  have live := patch_live room mid (sp a+512) (0::block) (by omega) (by omega)
  have accessOut : Access a out := accessMid.same (patch_allow _ _ _)
  have read : get (bytes out) (sp a+512) 129 = 0::block := by
    rw [← width]
    exact patch_read (by rw [width]; exact second)
  obtain ⟨tag,payload⟩ := splitObject read
  refine ⟨out,_,?_,live,accessOut,tag,payload,?_⟩
  · unfold t at second
    simp only [commit,out,t,width,first,second,guard,↓reduceIte,Option.pure_def,
      Option.bind_eq_bind,Option.bind_some]
  · unfold out t
    rw [patch_away _ _ _ _ _ (.inl (by omega)),patch_away _ _ _ _ _ (.inl (by omega)),init]

#print axioms committed
end Fastpq.Security.DeployPadReturn
