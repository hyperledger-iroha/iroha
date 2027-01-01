import FastpqDeployReturnNested
import FastpqDeployGroupSlots

/-! V245–248 can precede staging of the three final group operands.
The save area starts at verifier SP−64. Its writes commute with the
lower field writes as an equality of mapped processes, including cell
permissions and file offsets. The saves preserve reads below the area. -/
namespace Fastpq.Security.DeployGroup
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack sp)
open NoritoProof (Bytes)
open ReturnSave (Inner)
open ReturnFrame (groupSP)
open DeployReturn (saveInner savedInner)
open DeployPadReturn (Access Space patch patch_allow frameLayout)
open PlatformProcess (allow bytes)
open DeployService (Resident)
open DecoderRefinement (writeLE)
set_option maxRecDepth 20000
set_option maxHeartbeats 800000

private theorem cell_eq {m n : Process} {j : Nat} (p : Nat) (v : Bytes) (h : m j = n j) :
    patch m p v j = patch n p v j := by
  simp only [patch,WideStack.put,bytes,h]

private theorem apart (m : Process) (p q : Nat) (v w : Bytes)
    (sep : p+v.length ≤ q) :
    patch (patch m p v) q w = patch (patch m q w) p v := by
  funext j
  by_cases lo : j < q
  · have skip (x : Process) : patch x q w j = x j := by
      simp only [patch,show ¬ (q ≤ j ∧ j < q+w.length) by omega,↓reduceIte]
    rw [skip]
    exact cell_eq p v (skip m).symm
  · have skip (x : Process) : patch x p v j = x j := by
      simp only [patch,show ¬ (p ≤ j ∧ j < p+v.length) by omega,↓reduceIte]
    rw [skip]
    exact cell_eq q w (skip m)

private def row (m : Process) (p : Nat) (r : ReturnSave.Row) : Process :=
  patch (patch m p (writeLE 8 r.1.toNat)) (p+8) (writeLE 8 r.2.toNat)

def saves (a : Caller) (m : Process) (i : Inner) : Process :=
  let u := row m (sp a-16) i.x19_20
  let v := row u (sp a-32) i.x21_22
  let w := row v (sp a-48) i.x23_24
  row w (sp a-64) i.x25_lr

variable {a : Caller} {s cache : Nat} {b d : Stack} {m : Process}

theorem save_eq (room : Space a s cache) (acc : Access a m) (i : Inner) :
    saveInner a m i = some (saves a m i) := by
  have deep := room.depth
  have x := acc true (sp a-16) 16 (by omega) (by omega)
  have y := acc true (sp a-32) 16 (by omega) (by omega)
  have z := acc true (sp a-48) 16 (by omega) (by omega)
  have w := acc true (sp a-64) 16 (by omega) (by omega)
  simp only [saveInner,DeployWide.pair,patch_allow,x,y,z,w,guard,show 64 ≤ sp a by omega,
    ↓reduceIte,Option.pure_def,Option.bind_eq_bind,Option.bind_some]
  rfl

theorem save_patch (a : Caller) (m : Process) (i : Inner) (p : Nat) (v : Bytes)
    (below : p+v.length ≤ sp a-64) :
    saves a (patch m p v) i = patch (saves a m i) p v := by
  dsimp only [saves,row]
  repeat rw [apart _ p _ v _ (by omega)]

private theorem save_put {p : Nat} {f : GroupScan.Field} {t : Process} (i : Inner)
    (below : p+32 ≤ sp a-64) (ok : putField m p f = some t) :
    putField (saves a m i) p f = some (saves a t i) := by
  have perm : allow (saves a m i) = allow m := by simp only [saves,row,patch_allow]
  unfold putField at ok ⊢
  rw [DeployReturn.storeRegs_eq] at ok ⊢
  rw [perm]
  split at ok
  · rename_i wr
    rw [wr,← Option.some.inj ok,save_patch _ _ _ _ _ (by rw [CompactFields.width]; exact below)]
    rfl
  · contradiction

theorem saveStage {out : GroupLookup.Stack} (fit : OperandsFit out)
    (room : Space a s cache) (acc : Access a m) (live : Resident a s cache b m d)
    (i : Inner) :
    (saveInner a m i).bind (fun u => stage a u out) =
      (stage a m out).bind (fun u => saveInner a u i) := by
  obtain ⟨t,done,_,perm,_,_⟩ := staged (ptr:=sp a+641) fit room acc live (.inr (Nat.le_refl _))
  rw [done,save_eq room acc i,Option.bind_some,Option.bind_some,save_eq room perm i]
  have := frameLayout room
  unfold stage at done ⊢
  obtain ⟨u,x,rest⟩ := Option.bind_eq_some_iff.mp done
  obtain ⟨v,y,r⟩ := Option.bind_eq_some_iff.mp rest
  have hx := save_put (a:=a) i (by omega) x
  have hy := save_put (a:=a) i (by omega) y
  have hr := save_put (a:=a) i (by omega) r
  simp only [Option.bind_eq_bind,hx,hy,hr,Option.bind_some]

theorem saveGet {saved : Process} {i : Inner} (acc : Access a m) (deep : 2560 ≤ a.sp)
    (done : saveInner a m i = some saved) {p : Nat} {f : GroupScan.Field}
    (below : p+32 ≤ sp a-64) (read : getField m p = some f) :
    getField saved p = some f := by
  obtain ⟨t,eq,_,perm,_,keep⟩ := savedInner acc deep i
  rw [done] at eq
  rw [Option.some.inj eq]
  simp (disch := omega) only [getField,perm,ChallengeStack.word,keep]
  exact read

#print axioms save_eq
#print axioms save_patch
#print axioms saveStage
#print axioms saveGet
end Fastpq.Security.DeployGroup
