import FastpqDeployWideFetch
import FastpqDeployPadReturnAccess

/-! Check the scalar branch after the signature copy at V12. V13–15
address the order constant and SP+96. The mapped inputs feed the
existing four-word comparison and its two continuation PCs. -/
namespace Fastpq.Security.DeploySig
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack sp get)
open PlatformProcess (bytes allow)
open DeployReloc (entry body)
open NoritoProof (Bytes)
open DeployService (Resident)
open SignatureInput (order)
open DecoderRefinement (little)
set_option maxRecDepth 32000
set_option maxHeartbeats 1300000

/-- Decode the deployed ADRP X3, ADD X3 and ADD X1,SP. ScalarMachine
starts at relative PC 16. Its unused prefix supplies only the indexing
offset. All instructions from V16 onward come from this mapped fetch. -/
private def decodeGate (ws : List Nat) : Option (Nat × Nat × Nat × List Nat) := do
  let [hi,lo,stack] := ws.take 3 | none
  guard (hi = 0xd009a203 ∧ lo = 0x91300063 ∧ stack = 0x910183e1)
  return (hi,lo,stack/1024%4096,ScalarLink.linked.take 16 ++ ws.drop 3)

private theorem gateDecoded :
    decodeGate ((body.drop 13).take 39) = some (0xd009a203,0x91300063,96,ScalarLink.linked) :=
  by decide +kernel

private theorem orderAddress {s : Nat} (page : s%16384 = 0) :
    ScalarLink.address (s+entry+4*13) 0xd009a203 0x91300063 = s+0x113695c00 := by
  change (s+0x100253d9c)/4096*4096 + 78914*4096 + 3072 = s+0x113695c00
  omega

/-- PC is the deployed address of V13. The returned PC is a word
index from the verifier entry, as in ScalarMachine.execute. -/
def gate (m : Process) (base pc : Nat) : Option (Nat × Nat × Nat × Nat) := do
  let ws ← ContextLink.words m pc 39
  let (hi,lo,off,code) ← decodeGate ws
  let ptr := ScalarLink.address pc hi lo
  guard (allow m false (base+off) 32)
  guard (allow m false ptr 32)
  let xs := ScalarWords.load 4 (get (bytes m) (base+off) 32)
  let ys := ScalarWords.load 4 (get (bytes m) ptr 32)
  ScalarMachine.branch code xs ys

variable {a : Caller} {s cache height : Nat} {disk b d : Stack} {m proc : Process}
    {sig : Bytes}

private theorem orderBytes (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (h : Resident a s cache b m d) :
    allow m false (s+0x113695c00) 32 = true ∧
    get (bytes m) (s+0x113695c00) 32 = ScalarLink.constantBytes.map Nat.toUInt8 := by
  have now : DeployConsumer.Image disk (bytes m) height s :=
    ⟨img.accepted,img.layout,img.text.afterReturn h.same⟩
  have good := (DeployHash.recovered img (DeployBind.accepted ok).1).1
  have data := (DeployVerify.readData now good).1
  have fit : s+0x118d08000 ≤ 2^64 := img.layout.fits
  constructor
  · apply PlatformProcess.allowed (by omega)
    intro i hi
    have inside : DeployService.Inside s (s+0x113695c00+i) := by
      change s+0x100000000 ≤ _ ∧ _ < s+0x118d08000
      omega
    have before : s+0x113695c00+i < s+DeployMach.image.dataConst.vm := by
      change _ < s+0x117980000
      omega
    refine ⟨_,h.image _ inside,?_⟩
    rw [DeployService.perm,DeployStrictExit.selected before]
    exact show IteratorMapping.readable 5 = true by decide
  · have hit : (0x113695c00,ScalarLink.constantBytes.map Nat.toUInt8) ∈ DeployVerify.literals :=
      List.mem_cons_of_mem _ (List.mem_cons_of_mem _ (List.mem_cons_self ..))
    exact eq_of_beq (List.all_eq_true.mp data _ hit)

theorem gate_decision (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (h : Resident a s cache b m d)
    (acc : DeployPadReturn.Access a m)
    (tmp : get (bytes m) (sp a+96) 32 = sig.drop 32) :
    gate m (sp a) (s+entry+4*13) =
      some (ScalarMachine.exitAt (decide (little (sig.drop 32) < order))) := by
  have len : (sig.drop 32).length = 32 := by rw [← tmp];simp [WideStack.get]
  have code := DeployWide.span img ok h 13 39 (by rw [DeployReloc.sizes.1]; decide)
  obtain ⟨load,ord⟩ := orderBytes img ok h
  have rd := acc false (sp a+96) 32 (by omega) (by omega)
  simp only [gate,code,gateDecoded,orderAddress img.layout.page,rd,load,guard,↓reduceIte,
    Option.pure_def,Option.bind_eq_bind,Option.bind_some,tmp,ord,ScalarLink.modulus]
  rw [ScalarMachine.comparison _ _ (ScalarWords.count ..) rfl,
    ← ScalarWords.reduced,ScalarWords.canonical _ len]

theorem gate_eq (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (h : Resident a s cache b m d)
    (acc : DeployPadReturn.Access a m)
    (tmp : get (bytes m) (sp a+96) 32 = sig.drop 32)
    (ref : GroupLink.Mapped proc s) (valid : ScalarLink.Valid s) (len : sig.length = 64) :
    gate m (sp a) (s+entry+4*13) = ScalarMachine.execute proc s a sig := by
  rw [gate_decision img ok h acc tmp,ScalarMachine.decision ref.1.1.1.1.1.1 valid _ _ len]

#print axioms gate_decision
#print axioms gate_eq
end Fastpq.Security.DeploySig
