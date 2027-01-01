import FastpqDeployPointService

/-! Connect the operand interpreter and MIR storage projection to the reached
registers and memory. The owner is a symbolic label. Slice validity
here is an address and extent property, not Rust allocator provenance. -/
namespace Fastpq.Security.DeployMir
open SignatureInput (Point decodePoint verifyEd)
open DeployConsumer (AtVerifier adapterRegs accepts toVerifier Args Image)
open SourceAdmission (Hash)
open NoritoProof (Bytes)
open WideStack (Stack)
open GuardSave (CPU)
open DeployService (Space)
set_option maxHeartbeats 1500000
set_option maxRecDepth 24000
noncomputable section

def view (t : CPU) (owner : Nat) : Slice :=
  ⟨owner,(t.reg 1).toNat,64,0,64⟩

variable {t out : CPU} {disk m : Stack} {p s cache : Nat} {k sig : Bytes} {msg : Hash}
  {q : Point}

/-- Read the reached call without taking a key, message, point or
signature from a separate witness. This adapter accepts a 32-byte
message digest. The key at X0 consists of affine x, affine y and the
original encoding. The signature remains borrowed at X1. -/
def fromCPU (t : CPU) (owner : Nat) : Option Machine.Input :=
  if (t.reg 3).toNat = 32 then
    let ptr := (t.reg 0).toNat
    let x := DecoderRefinement.little (WideStack.get t.mem ptr 32)
    let y := DecoderRefinement.little (WideStack.get t.mem (ptr+32) 32)
    let k := WideStack.get t.mem (ptr+64) 32
    let msg := TransferWire.fixed 32 (WideStack.get t.mem (t.reg 2).toNat 32)
    some ⟨view t owner,k,msg,SignatureInput.affine x y⟩
  else none

def executeCall (ops : Library) (t : CPU) (owner : Nat) : Machine.Output :=
  (fromCPU t owner).bind (Machine.evaluate ops t.mem)

theorem supplied (point : decodePoint k = some q)
    (entry : AtVerifier k sig msg.toList (p+4096) s (adapterRegs p) q t)
    (owner : Nat) :
    fromCPU t owner = some ⟨view t owner,k,msg,q⟩ := by
  obtain ⟨x,y,key⟩ := DeployVerify.unpack entry.key (SignatureInput.strict point).1
  obtain ⟨hx,hy,form⟩ := AffineArgs.decoded point
  have len : msg.toList.length = 32 := by simp
  have reply := entry.message
  rw [len] at reply
  simp only [fromCPU,entry.length.trans len,↓reduceIte,x,y,key,reply,
    TransferWire.fixed_eq,AffineArgs.read _ hx,AffineArgs.read _ hy]
  exact congrArg (fun a => some (Machine.Input.mk (view t owner) k msg a)) form.symm

theorem inRange (gap : Space p s cache) (ptr : t.reg 1 = adapterRegs p 1) (owner : Nat) :
    (view t owner).ptr = p + 32 ∧ (view t owner).Valid := by
  have := gap.room
  have eq : (t.reg 1).toNat = p + 32 := by
    rw [ptr]
    change (p+32).toUInt64.toNat = _
    rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt (by omega)]
  refine ⟨eq,?_,by change (64 : Nat) < 2^63; decide,?_,by change 0+64 ≤ (64 : Nat); decide⟩
  · change 0 < (t.reg 1).toNat
    omega
  · change (t.reg 1).toNat + 64 < 2^64
    omega

theorem agrees (point : decodePoint k = some q) (len : sig.length = 64)
    (nz : sig.take 32 ≠ DecoderRefinement.writeLE 32 1) :
    (verdict sig k msg q).2 = true ↔ verifyEd k msg sig = true := by
  rw [SignatureInput.terms]
  constructor
  · intro ok
    refine ⟨q,point,len,nz,?_⟩
    unfold verdict at ok
    split at ok
    · rename_i small
      exact ⟨small,(eq_of_beq ok).symm⟩
    · cases ok
  · rintro ⟨q',point',_,_,small,same⟩
    have h := Option.some.inj (point'.symm.trans point)
    subst q'
    simp only [verdict,small,↓reduceIte,comparison,same,beq_self_eq_true]

structure Observation (disk : Stack) (p s cache : Nat) (prior : IteratorMapping.Process)
    (k sig : Bytes) (msg : Hash) (q : Point)
    (t out : CPU) (owner : Nat) : Prop where
  signature : (view t owner).bytes t.mem = sig
  address : (view t owner).ptr = p+32
  valid : (view t owner).Valid
  bounds : ∀ i < (view t owner).len,
    (view t owner).base ≤ (view t owner).ptr+i ∧
      (view t owner).ptr+i < (view t owner).base + (view t owner).capacity
  parts : Halves t.mem (view t owner)
  computed : verify values t.mem (view t owner) k msg q = .ok (verdict sig k msg q)
  erased : blocks.map Code.erase = program
  inputs : fromCPU t owner = some ⟨view t owner,k,msg,q⟩
  execution : ∀ ops, executeCall ops t owner =
    some (verify ops t.mem (view t owner) k msg q)
  result : executeCall values t owner = some (.ok (verdict sig k msg q))
  scalar : DeployScalar.AtEntry disk s cache t prior sig
  inlined : executeCall DeployScalar.services t owner = some (.ok (verdict sig k msg q))
  negation : DeployNegate.AtEntry s cache t prior k sig msg q
  paired : executeCall DeployNegate.services t owner = some (.ok (verdict sig k msg q))
  challenge : DeployChallenge.AtEntry s cache t prior k sig msg q
  projected : executeCall DeployChallenge.services t owner = some (.ok (verdict sig k msg q))
  group : DeployPoint.AtEntry s cache t prior k sig msg q
  complete : executeCall DeployPoint.services t owner = some (.ok (verdict sig k msg q))
  lifetime : Safe (verdict sig k msg q).1
  accepts_iff : accepts out.mem (adapterRegs p) ↔ (verdict sig k msg q).2 = true

theorem observed {u : DeployVerify.Work} (prior : IteratorMapping.Process)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (l : DeployService.Locations s cache)
    (gap : Space p s cache) (img : Image disk m (p+4096) s)
    (args : Args k sig msg.toList m (p+4096) s (adapterRegs p))
    (ready : DeployBind.Ready disk m s (ImportLoader.binder cache)
      (ImportLoader.entry cache .zero) (ImportLoader.entry cache .copy))
    (go : toVerifier m (p+4096) s (adapterRegs p) u.first u.second u.slots u.scratch u.regs = some t)
    (point : decodePoint k = some q)
    (entry : AtVerifier k sig msg.toList (p+4096) s (adapterRegs p) q t)
    (nz : sig.take 32 ≠ DecoderRefinement.writeLE 32 1)
    (result : DeployVerify.Verdict disk (p+4096) s (adapterRegs p) k sig msg out)
    (owner : Nat) : Observation disk p s cache prior k sig msg q t out owner := by
  obtain ⟨addr,h⟩ := inRange gap (DeployVerify.pointers img args go).1 owner
  have halves' := halves t.mem h rfl
  have bytes : (view t owner).bytes t.mem = sig := entry.signature
  have compute := decision halves' k msg q
  rw [bytes] at compute
  have inputs := supplied point entry owner
  have run (ops : Library) :
      executeCall ops t owner = some (verify ops t.mem (view t owner) k msg q) := by
    rw [executeCall,inputs,Option.bind_some]
    exact Machine.refines ops _
  have applied : executeCall DeployScalar.services t owner = some (.ok (verdict sig k msg q)) := by
    rw [executeCall,inputs,Option.bind_some,DeployScalar.evaluated halves',bytes]
  have paired : executeCall DeployNegate.services t owner = some (.ok (verdict sig k msg q)) := by
    rw [executeCall,inputs,Option.bind_some,DeployNegate.evaluated halves' msg point,bytes]
  have negation := DeployNegate.atEntry ok l gap img args ready point go entry prior
  have projected : executeCall DeployChallenge.services t owner = some (.ok (verdict sig k msg q)) := by
    rw [executeCall,inputs,Option.bind_some,DeployChallenge.evaluated halves' msg point,bytes]
  have complete : executeCall DeployPoint.services t owner = some (.ok (verdict sig k msg q)) := by
    rw [executeCall,inputs,Option.bind_some,DeployPoint.implemented halves' msg point,bytes]
  exact ⟨bytes,addr,h,h.bounds.2.2.2,halves',compute,Machine.erased,
    inputs,run,(run values).trans (congrArg some compute),
    DeployScalar.atEntry ok l gap img args point go entry prior,applied,
    negation,paired,DeployChallenge.atEntry args.sigWidth args.keyWidth negation,projected,
    DeployPoint.atEntry ok l gap img args ready point go entry prior,complete,storage sig k msg q,
    result.accepts_iff.trans (agrees point result.args.sigWidth nz).symm⟩

/-- Quantify over the entry used by Linked. A refusal before dispatch
is not an execution of the library verifier. -/
def AtCall (disk m : Stack) (p s cache : Nat) (u : DeployVerify.Work)
    (prior : IteratorMapping.Process) (k sig : Bytes) (msg : Hash)
    (out : CPU) : Prop :=
  ∀ q t, decodePoint k = some q →
    toVerifier m (p+4096) s (adapterRegs p) u.first u.second u.slots u.scratch u.regs = some t →
    AtVerifier k sig msg.toList (p+4096) s (adapterRegs p) q t →
    ∀ owner, Observation disk p s cache prior k sig msg q t out owner

theorem atCall {u : DeployVerify.Work} (prior : IteratorMapping.Process)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (l : DeployService.Locations s cache)
    (gap : Space p s cache)
    (img : Image disk m (p+4096) s)
    (args : Args k sig msg.toList m (p+4096) s (adapterRegs p))
    (ready : DeployBind.Ready disk m s (ImportLoader.binder cache)
      (ImportLoader.entry cache .zero) (ImportLoader.entry cache .copy))
    (result : DeployVerify.Verdict disk (p+4096) s (adapterRegs p) k sig msg out) :
    AtCall disk m p s cache u prior k sig msg out := by
  intro q t point go entry owner
  exact observed prior ok l gap img args ready go point entry
    (DeployConsumer.passed img args go).2 result owner

#print axioms supplied
#print axioms inRange
#print axioms agrees
#print axioms observed
#print axioms atCall
end
end Fastpq.Security.DeployMir
