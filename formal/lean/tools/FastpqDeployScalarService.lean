import FastpqDeployScalarMemory

/-! Connect the scalar subroutine to the mapped adapter call. The process
at the end of the first copy supplies the fetched instructions and data
for both the projected gate and the per-load interpreter. -/
namespace Fastpq.Security.DeployScalar
open WideStack (Stack get sp)
open PlatformProcess (allow bytes)
open DeployConsumer (Image Args AtVerifier adapterRegs toVerifier)
open DeployReloc (entry)
open ScalarMachine (Caller)
open IteratorMapping (Process)
open DeployService (Resident Locations Space)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open SignatureInput (Point order decodePoint)
open DecoderRefinement (little)
open GuardSave (CPU)
set_option maxRecDepth 30000
set_option maxHeartbeats 1600000

/-- Replace the scalar answer in the top-level MIR execution. -/
def services : DeployMir.Library := {DeployMir.values with scalar := scalar}

theorem evaluated {v : DeployMir.Slice} {m : Stack} (h : DeployMir.Halves m v)
    (k : Bytes) (msg : Hash) (q : Point) :
    DeployMir.Machine.evaluate services m ⟨v,k,msg,q⟩ =
      some (.ok (DeployMir.verdict (v.bytes m) k msg q)) := by
  rw [DeployMir.Machine.refines]
  change some (DeployMir.verify services m v k msg q) = _
  rw [← DeployMir.decision h,DeployMir.borrow h,DeployMir.borrow h]
  have len : ((v.right 32).bytes m).length = 32 := by
    simp only [DeployMir.Slice.bytes,WideStack.get,List.length_map,List.length_range,h.rightLen]
  simp only [DeployMir.process,services,scalar_eq _ len]

theorem objectWords :
    (DeployRelink.object.drop 18).take 33 = (ScalarLink.linked.drop 18).take 33 := by decide +kernel

theorem archived {size : Nat} {lib : Stack} (good : DeployObject.certify size lib = true) :
    (∃ ws rows, DeployObject.extract size lib = some (ws,rows) ∧
      assemble template = some ((ws.drop 18).take 33)) ∧
    ScalarWords.load 4 (get (DeployArchiveObject.member lib) 49208 32) = promoted := by
  have src := DeployObject.source good
  refine ⟨⟨_,_,src.body,?_⟩,?_⟩
  · rw [objectWords,assembled]
  rw [src.raw.modulus,order_words]
  exact ScalarLink.modulus

variable {s cache height : Nat} {a : Caller} {disk b tmp : Stack} {mid : Process}

theorem literal (img : Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (h : Resident a s cache b mid tmp) :
    allow mid false (s+0x113695c00) 32 = true ∧
    ScalarWords.load 4 (get (bytes mid) (s+0x113695c00) 32) = promoted := by
  have now : Image disk (bytes mid) height s :=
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
    have key : get (bytes mid) (s+0x113695c00) 32 = ScalarLink.constantBytes.map Nat.toUInt8 :=
      eq_of_beq (List.all_eq_true.mp data _ hit)
    rw [key,ScalarLink.modulus,order_words]

def branch (bs : Bytes) :=
  (scalar bs).map fun reply => ScalarMachine.exitAt reply.isSome

theorem branches {bs : Bytes} (len : bs.length = 32) :
    branch bs = some (ScalarMachine.exitAt (decide (little bs < order))) := by
  rw [branch,scalar_eq _ len]
  by_cases small : little bs < order <;> simp [DeployMir.values,small]

/-- The returned registers are the outgoing PC, X0, X2 and X4. -/
structure Checked (s base : Nat) (mid : Process) (sig : Bytes) : Prop where
  snapshot : get (bytes mid) (base+96) 32 = sig.drop 32
  assembly : (ContextLink.words mid (s+entry+4*13) 39).map
    (fun ws => (ws.drop 5).take 33) = assemble template
  constant : ScalarWords.load 4 (get (bytes mid) (s+0x113695c00) 32) = promoted
  reads : allow mid false (base+96) 32 = true ∧ allow mid false (s+0x113695c00) 32 = true
  gate : Memory.gate mid base (s+entry+4*13) = DeploySig.gate mid base (s+entry+4*13)
  control : Memory.gate mid base (s+entry+4*13) = branch (sig.drop 32)
  completed : Memory.gate mid base (s+entry+4*13) =
    some (ScalarMachine.exitAt (decide (little (sig.drop 32) < order)))

theorem checked {sig : Bytes} (img : Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (h : Resident a s cache b mid tmp) (access : DeployPadReturn.Access a mid)
    (saved : get (bytes mid) (sp a+96) 32 = sig.drop 32) :
    Checked s (sp a) mid sig := by
  obtain ⟨perm,val⟩ := literal img ok h
  have raw := access false (sp a+96) 32 (by omega) (by omega)
  have len : (sig.drop 32).length = 32 := by rw [← saved]; simp [WideStack.get]
  have fetch := DeployWide.span img ok h 13 39 (by rw [DeployReloc.sizes.1]; decide)
  have took := Memory.decision img.layout.page fetch raw perm saved val
  refine ⟨saved,?_,val,⟨raw,perm⟩,took.trans (DeploySig.gate_decision img ok h access saved).symm,
    took.trans (branches len).symm,took⟩
  rw [fetch,assembled]
  exact congrArg some Memory.layout.2.1

/-- The same caller and process as the adapter proof, including the
prior mapping for this execution. -/
def AtEntry (disk : Stack) (s cache : Nat) (t : CPU) (prior : Process) (sig : Bytes) : Prop :=
  ∃ al deep fit mid,
    let a := DeployVerify.caller t al deep fit
    let m := DeployRelink.mapped s cache t al deep fit prior
    DeployRelink.Linked disk s t m ∧
    DeploySig.stage s a m = some mid ∧ Checked s (sp a) mid sig ∧
    (∀ size lib, DeployObject.certify size lib = true →
      (∃ ws rows, DeployObject.extract size lib = some (ws,rows) ∧
        assemble template = some ((ws.drop 18).take 33)) ∧
      ScalarWords.load 4 (get (DeployArchiveObject.member lib) 49208 32) = promoted)

theorem atEntry {m : Stack} {p : Nat} {k sig : Bytes} {msg : Hash}
    {u : DeployVerify.Work} {q : Point} {t : CPU}
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (l : Locations s cache) (gap : Space p s cache)
    (img : Image disk m (p+4096) s)
    (args : Args k sig msg.toList m (p+4096) s (adapterRegs p))
    (point : decodePoint k = some q)
    (go : toVerifier m (p+4096) s (adapterRegs p) u.first u.second u.slots u.scratch u.regs = some t)
    (entry : AtVerifier k sig msg.toList (p+4096) s (adapterRegs p) q t) (prior : Process) :
    AtEntry disk s cache t prior sig := by
  obtain ⟨_,_,calls⟩ := DeployConsumer.delivered img args (DeployConsumer.passed img args go)
  obtain ⟨t',other,_,inputs,here⟩ := calls u.first u.second u.slots u.scratch u.regs
  have same := Option.some.inj (other.symm.trans go)
  subst t'
  have ptr := DeployVerify.pointers img args go
  obtain ⟨al,deep,fit,borrow,_,_⟩ := DeployVerify.borrowed here inputs entry point ptr
  obtain ⟨_,_,_,link⟩ := DeployRelink.fetched ok l gap img args point go entry inputs here prior
  let a := DeployVerify.caller t al deep fit
  have clear := DeployService.clear gap entry.stack entry.buffer ptr.1 ptr.2 al deep fit
  have resident := DeployService.placed l clear t.mem
    (DeployPadReturn.extra a t.mem (DeploySig.extra a t.mem prior))
  have room : DeployPadReturn.Space a s cache := DeployPadReturn.space gap entry.stack
  have space := DeploySig.space gap entry.stack entry.buffer ptr.1 ptr.2 al deep fit
  obtain ⟨rd,data,_,_⟩ := DeploySig.mapped space t.mem prior
  have access := DeployPadReturn.access room t.mem (DeploySig.extra a t.mem prior)
  obtain ⟨mid,_,_,_,stage,live,allowMid,value,_⟩ :=
    DeploySig.saved here ok room access resident rd data
  exact ⟨al,deep,fit,mid,link,stage,checked here ok live allowMid
    (value.trans (DeploySig.suffix borrow)),fun _ _ h => archived h⟩

#print axioms evaluated
#print axioms objectWords
#print axioms archived
#print axioms literal
#print axioms branches
#print axioms checked
#print axioms atEntry
end Fastpq.Security.DeployScalar
