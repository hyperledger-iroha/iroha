import FastpqDeployAdmissionCall
import FastpqDeployNativeSpace

/-! The same register state supplies the loaded object and the verifier
MIR input. Image checks include the BL in the general dispatcher.
The storage owner remains a symbolic label. -/
namespace Fastpq.Security.DeployAdmission
open GuardSave (CPU)
open WideStack (Stack get)
open DeployMach (fileSize)
open DeployNative (Frame)
open DeployConsumer (Image encoding)
open DeployRelink
open DeployService (Locations)
open SignatureInput (Point decodePoint verifyEd)
open SourceAdmission (Hash)
open NoritoProof (Bytes)
open DeployMir (view fromCPU executeCall verdict)
open IteratorMapping (Process)
set_option maxHeartbeats 1700000
set_option maxRecDepth 32000
noncomputable section

structure Inputs (t : CPU) (k sig : Bytes) (msg : Hash) (q : Point) : Prop where
  base : (t.reg 0).toNat = t.sp+16
  key : get t.mem (t.reg 0).toNat 96 = encoding q ++ k
  signature : get t.mem (t.reg 1).toNat 64 = sig
  message : get t.mem (t.reg 2).toNat 32 = msg.toList
  length : (t.reg 3).toNat = 32
  point : decodePoint k = some q

structure Loaded (disk : Stack) (s : Nat) (t : CPU) (proc : Process) : Prop where
  instruction : DeployFile.fetch t.mem s (pc s 867) = some 0x961143b7
  target : GuardControl.target (pc s 867) 0x961143b7 = t.pc
  link : (t.reg 30).toNat = pc s 868
  data : DeployVerify.present t.mem s = true
  shifted : atSlide s = linkAt DeployReloc.entry resolve object records
  fetched : ContextLink.words proc t.pc 5822 = atSlide s
  origin : DeployObject.Connected s t.pc (ContextLink.words proc t.pc 5822)
  targets : Targets (s + DeployReloc.entry) (shift s resolve) records DeployReloc.body
  executable : Protected disk s proc

variable {disk : Stack} {s cache : Nat} {t : CPU} {k sig : Bytes} {msg : Hash} {q : Point}

theorem loaded (ok : check fileSize disk = true) (l : Locations s cache)
    (img : Image disk t.mem (t.sp-1216) s) (frame : Frame t.sp s cache t.reg)
    (args : Inputs t k sig msg q) (pos : t.pc = s+DeployReloc.entry)
    (ret : (t.reg 30).toNat = pc s 868) (prior : Process) :
    ∃ al deep fit, Loaded disk s t (mapped s cache t al deep fit prior) := by
  obtain ⟨al,deep,fit,clear,_⟩ := DeployNative.space frame args.key args.signature
    args.message args.length args.point args.base
  let a := DeployVerify.caller t al deep fit
  have r := DeployService.placed l clear t.mem
    (DeployPadReturn.extra a t.mem (DeploySig.extra a t.mem prior))
  have rd := DeployWide.span img (base ok) r 0 5822 (by rw [DeployReloc.sizes.1]; decide)
  rw [Nat.mul_zero,Nat.add_zero,List.drop_zero,
    List.take_of_length_le (Nat.le_of_eq DeployReloc.sizes.1)] at rd
  have body : atSlide s = some DeployReloc.body := slid l.page l.fit
  have checked := (DeployHash.recovered img (DeployBind.accepted (base ok)).1).1
  refine ⟨al,deep,fit,branchWord img ok,(destination s).trans pos.symm,
    ret,(DeployVerify.readData img checked).1,body.trans linked.symm,?_,?_,
    decoded (entry := s + DeployReloc.entry) (targets := shift s resolve)
      (ws := DeployRelink.object) (rows := records) body,protectedText img.text r⟩
  · rw [body,pos]
    exact rd
  · apply DeployObject.connected l.page l.fit pos
    rw [pos]
    exact rd

structure Mir (t : CPU) (k sig : Bytes) (msg : Hash) (q : Point) (owner : Nat) : Prop where
  input : fromCPU t owner = some ⟨view t owner,k,msg,q⟩
  valid : (view t owner).Valid
  signature : (view t owner).bytes t.mem = sig
  parts : DeployMir.Halves t.mem (view t owner)
  execution : executeCall DeployPoint.services t owner = some (.ok (verdict sig k msg q))
  storage : DeployMir.Safe (verdict sig k msg q).1
  decision : (verdict sig k msg q).2 = true ↔ verifyEd k msg sig = true

theorem interpreted (frame : Frame t.sp s cache t.reg) (args : Inputs t k sig msg q)
    (nz : sig.take 32 ≠ DecoderRefinement.writeLE 32 1) (owner : Nat) :
    Mir t k sig msg q owner := by
  obtain ⟨x,y,key⟩ := DeployVerify.unpack args.key (SignatureInput.strict args.point).1
  obtain ⟨hx,hy,form⟩ := AffineArgs.decoded args.point
  have input : fromCPU t owner = some ⟨view t owner,k,msg,q⟩ := by
    simp only [fromCPU,args.length,↓reduceIte,x,y,key,args.message,
      TransferWire.fixed_eq,AffineArgs.read _ hx,AffineArgs.read _ hy]
    exact congrArg (fun a => some (DeployMir.Machine.Input.mk (view t owner) k msg a)) form.symm
  have valid : (view t owner).Valid :=
    ⟨frame.nonzero,by change (64 : Nat) < 2^63; decide,frame.sigFits,by change 0+64 ≤ (64 : Nat); decide⟩
  have halves := DeployMir.halves t.mem valid rfl
  have bytes : (view t owner).bytes t.mem = sig := args.signature
  have width : sig.length = 64 := by rw [← args.signature]; simp [WideStack.get]
  refine ⟨input,valid,bytes,halves,?_,DeployMir.storage sig k msg q,DeployMir.agrees args.point width nz⟩
  rw [executeCall,input,Option.bind_some,DeployPoint.implemented halves msg args.point,bytes]

#print axioms loaded
#print axioms interpreted
end
end Fastpq.Security.DeployAdmission
