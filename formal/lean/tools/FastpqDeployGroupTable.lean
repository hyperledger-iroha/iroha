import FastpqDeployGroupFetch

/-! Read all 96 generator limbs from the resident image. Each 64-bit
read checks its eight byte permissions. The value comes from the
verified Mach-O constant section at the deployed table address. -/
namespace Fastpq.Security.DeployGroup
open IteratorMapping (Process readR)
open ScalarMachine (Caller)
open ContextLink (read64)
open DecoderRefinement (little writeLE)
open GroupText (constants)
open DeployService (Resident)
open PlatformProcess (allow bytes)
open WideStack (Stack get)
set_option maxRecDepth 26000
set_option maxHeartbeats 1100000

variable {disk b d : Stack} {height s cache : Nat} {a : Caller} {m : Process}

theorem readable (img : DeployConsumer.Image disk b height s)
    (h : Resident a s cache b m d) : allow m false (s+table) 768 = true := by
  have fit : s+0x118d08000 ≤ 2^64 := img.layout.fits
  unfold table
  apply PlatformProcess.allowed (by omega)
  intro i hi
  have inside : DeployService.Inside s (s+0x113695c30+i) := by
    change s+0x100000000 ≤ _ ∧ _ < s+0x118d08000
    omega
  have before : s+0x113695c30+i < s+DeployMach.image.dataConst.vm := by
    change _ < s+0x117980000
    omega
  refine ⟨_,h.image _ inside,?_⟩
  rw [DeployService.perm,DeployStrictExit.selected before]
  exact show IteratorMapping.readable 5 = true by decide

private theorem scan {f : Nat → Option Nat} {g : Nat → Nat} (ids : List Nat)
    (same : ∀ i ∈ ids, f i = some (g i)) : ids.mapM f = some (ids.map g) := by
  induction ids with
  | nil => rfl
  | cons i ids ih =>
    rw [List.mapM_cons,same i (.head _),ih (fun j hj => same j (.tail _ hj))]
    rfl

private theorem limb {p : Nat} (rd : allow m false p 768 = true) (i : Nat) (hi : i < 96) :
    read64 m (p+8*i) = some (little (get (bytes m) (p+8*i) 8)) := by
  have read : (List.range 8).mapM (fun j => readR m (p+8*i+j)) =
      some ((List.range 8).map fun j => (bytes m (p+8*i+j)).toNat) := by
    apply scan
    intro j hj
    have small := List.mem_range.mp hj
    obtain ⟨c,cell,permit⟩ := (PlatformProcess.allow_iff.mp rd).2 (8*i+j) (by omega)
    change IteratorMapping.readable c.perm = true at permit
    rw [Nat.add_assoc,readR,cell,PlatformProcess.bytes_at cell]
    simp only [Option.bind_eq_bind,Option.bind_some,permit,↓reduceIte]
  rw [read64,read]
  simp [WideStack.get,List.map_map,Function.comp_def]

private theorem extract (ws : List Nat) (i : Nat) (hi : i < ws.length) :
    ((ws.flatMap (writeLE 8)).drop (8*i)).take 8 = writeLE 8 ws[i] := by
  induction ws generalizing i with
  | nil => contradiction
  | cons x xs ih =>
    cases i with
    | zero => rfl
    | succ i =>
      rw [List.flatMap_cons,show 8*(i+1) = (writeLE 8 x).length+8*i by
        rw [CompactFields.width]; omega,List.drop_length_add_append]
      exact ih i (by simpa using hi)

private theorem literal (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (h : Resident a s cache b m d) :
    get (bytes m) (s+table) (constants.flatMap (writeLE 8)).length =
      constants.flatMap (writeLE 8) := by
  have cur : DeployConsumer.Image disk (bytes m) height s :=
    ⟨img.accepted,img.layout,img.text.afterReturn h.same⟩
  have valid := (DeployHash.recovered img (DeployBind.accepted ok).1).1
  have present := (DeployVerify.readData cur valid).1
  unfold DeployVerify.present at present
  exact eq_of_beq (List.all_eq_true.mp present (table,constants.flatMap (writeLE 8))
    (.tail _ (.tail _ (.tail _ (.head _)))))

theorem generator (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (h : Resident a s cache b m d) :
    GroupLink.limbs m (s+table) = some constants := by
  have count := GroupReloc.sizes.2.2.1
  have size : (constants.flatMap (writeLE 8)).length = 768 := by decide +kernel
  have tab := literal img ok h
  have vals : (List.range 96).map (fun i => constants[i]?.getD 0) = constants := by
    apply List.ext_getElem
    · simp [count]
    intro i _ hi
    simp [List.getElem?_eq_getElem hi]
  rw [GroupLink.limbs,← vals]
  apply scan
  intro i hi
  have lt := List.mem_range.mp hi
  have idx : i < constants.length := by omega
  have bound := GroupReloc.widths.2.2 _ (List.getElem_mem idx)
  rw [limb (readable img h) i lt,DeployFile.slice tab (8*i) 8 (by omega),
    extract _ i idx,CompactFields.little_write 8 _ bound,List.getElem?_eq_getElem idx]
  rfl

#print axioms readable
#print axioms generator
end Fastpq.Security.DeployGroup
