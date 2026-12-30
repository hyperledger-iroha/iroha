import FastpqDeployFileBlock
import FastpqDeployFileWitness

/-! Compose the retained file, segment mapping and dyld writes with
the deployed key check. The caller can use any key already present, or
copy a key into its own buffer outside the mapping and workspace. -/
namespace Fastpq.Security.DeployFile
open DeployMach (image fileSize)
open DeployMachFix (Resolver streams)
open DeployMapped (Placement Argument)
open DeployDalekCaller (Volatile)
open GuardSave (Bank)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open DeployDalekTotal (status)
open DeployValidatorStatus (Returned)
open AuthenticatedExecution (Evidence)
set_option maxRecDepth 24000
set_option maxHeartbeats 900000

def load (size : Nat) (disk : Stack) (slide : Nat) (m : Stack) (resolve : Resolver) :=
  if check size disk then launch disk slide m resolve else none

def Fetched (m : Stack) (slide : Nat) :=
  ∀ p ws, (p,ws) ∈ routines → ∀ i, (hi : i < ws.length) →
    fetch m slide (slide+p+4*i) = some ws[i]

structure Ready (disk : Stack) (slide : Nat) (m : Stack) : Prop where
  imageBytes : Text disk slide m
  executable : Fetched m slide
  literals : DeployMapped.Constants slide m
  read : DeployMapped.read slide m = DeployDalekMachine.read
  bytes : DeployMapped.bytes slide m = DeployDalekMachine.bytes
  data : DeployMapped.load slide m = DeployDalekMachine.load
  blocks : Identical m slide

variable {disk m t : Stack} {slide size sp : Nat} {k : Bytes} {r : Bank}

theorem Text.ready (t₀ : Text disk slide t) (h : matchesFile disk = true)
    (p : Placement sp slide) : Ready disk slide t := by
  have lit := t₀.diagnostic h
  exact ⟨t₀,fun _ _ member => (t₀.code h).word p.page p.fits member,
    t₀.strict h,lit.read_eq,lit.bytes_eq,lit.load_eq,t₀.blocks h p⟩

def Outcome (k : Bytes) (disk m : Stack) (sp slide : Nat) (r : Bank) (x : UInt64) :=
  ∀ v z : Volatile, ∃ u, DeployDalekCaller.run v z m sp slide r = some u ∧
    Returned m sp r u x ∧ Argument k u.mem sp r ∧ Ready disk slide u.mem ∧
    (∀ i, slide+0x100000000 ≤ i → i < slide+0x118d08000 → u.mem i = m i) ∧
    (GuardDecision.proceeds (u.reg 0) = true ↔ ∃ point, SignatureInput.decodePoint k = some point)

theorem Ready.returns (ready : Ready disk slide m) (h : matchesFile disk = true)
    (p : Placement sp slide) (a : Argument k m sp r) :
    Outcome k disk m sp slide r (status k) := by
  intro v z
  obtain ⟨u,run,ret,arg,keep⟩ := DeployMapped.validator v z p ready.literals a
  refine ⟨u,run,ret,arg,(ready.imageBytes.afterReturn keep).ready h p,keep,?_⟩
  rw [ret.value]
  exact DeployDalekTotal.decision _ a.width

structure Source (sp slide : Nat) (r : Bank) : Prop where
  fits : (r 0).toNat + 32 ≤ 2^64
  away : (r 0).toNat + 32 ≤ sp-1360 ∨ sp+1216 ≤ (r 0).toNat
  separate : (r 0).toNat + 32 ≤ slide+image.text.vm ∨
    slide+0x118d08000 ≤ (r 0).toNat

theorem stage (mem : Text disk slide m) (s : Source sp slide r) (w : k.length = 32) :
    Text disk slide (put m (r 0).toNat k) ∧ Argument k (put m (r 0).toNat k) sp r := by
  refine ⟨?_,s.fits,s.away,?_⟩
  · intro i lo hi
    have := s.separate
    have top : image.text.vm+image.text.size ≤ 0x118d08000 := by decide
    exact (WideStack.outside _ _ _ _ (by omega)).trans (mem i lo hi)
  · exact w ▸ WideStack.readBack m (r 0).toNat k


def AtKey (k : Bytes) (x : UInt64) (disk : Stack) :=
  ∀ sp slide, Placement sp slide → ∀ m resolve,
    ∃ t, load fileSize disk slide m resolve = some t ∧ Ready disk slide t ∧
      (∀ r, Argument k t sp r → Outcome k disk t sp slide r x) ∧
      ∀ r, Source sp slide r →
        let s := put t (r 0).toNat k
        Ready disk slide s ∧ Outcome k disk s sp slide r x

theorem validator (ok : check fileSize disk = true) (w : k.length = 32) :
    AtKey k (status k) disk := by
  intro sp slide p m resolve
  have h := (observed ok).2.1
  obtain ⟨t,run,txt⟩ := mapped h slide m resolve
  have ready := txt.ready h p
  refine ⟨t,by simp only [load,ok,↓reduceIte,run],ready,fun _ a => ready.returns h p a,?_⟩
  intro r src
  obtain ⟨txt',arg⟩ := stage txt src w
  have now := txt'.ready h p
  exact ⟨now,now.returns h p arg⟩

theorem rejected {resolve : Resolver} (bad : check size disk = false) :
    load size disk slide m resolve = none := by simp [load,bad]

theorem exampleLayout : Placement 0x200001000 0 ∧ Source 0x200001000 0
    (fun i => if i = 0 then 0x200000000 else 0) := by
  constructor <;> constructor <;> decide

structure Verified (raw : Bytes) (d : Evidence) : Prop where
  shape : routines.length = 20 ∧ (routines.map (·.2.length)).sum = 3524 ∧
    constants.length = 15 ∧ (constants.map (·.2.length)).sum = 504
  writes : ∀ {slide x : Nat}, x ∈ DeployMachFix.pinned.targets → slide+DeployMach.endVM ≤ 2^64 →
    slide+0x117980000 ≤ slide+x ∧ slide+x+8 ≤ 2^64
  input : ∀ other, check fileSize (overlay other slices) = true
  framing : ∀ disk, check fileSize disk = true →
    DeployMach.Framed ((prefixBytes disk).drop 32) image.count ∧
    ∀ r ∈ streams, get disk r.1 r.2.length = r.2
  every : ∀ disk (k : Bytes), check fileSize disk = true → k.length = 32 → AtKey k (status k) disk
  signed : ∃ a, SignedWire.decode raw = some a ∧ d.tx.payloadBytes = a.payload ∧
    d.tx.signature = a.signature ∧ d.tx.witness = .ed25519 a.key ∧
    PaymentDigest.identity a.key = d.tx.payload.authority.toList ∧
    ∀ disk, check fileSize disk = true → AtKey a.key 0xffffffffffffffff disk

theorem verified {raw : Bytes} {d : Evidence} (h : SignatureRoute.Bound raw d) : Verified raw d := by
  refine ⟨sizes,fun hx cap => DeployMachFix.placed DeployMachFix.scanned hx cap,completion,?_,
    fun _ _ ok w => validator ok w,?_⟩
  · intro file ok
    obtain ⟨_,code,rest⟩ := observed ok
    exact ⟨(opened code).2,rest⟩
  · obtain ⟨_,a,w,b,sig,key,authority,exec,tag,_⟩ := DeployDalekWorkspace.verified h
    refine ⟨a,w,b,sig,key,authority,fun _ ok => ?_⟩
    rw [← tag]
    exact validator ok ((DeployDalekExecution.iff_width _).mp exec)

#print axioms Text.ready
#print axioms Ready.returns
#print axioms stage
#print axioms validator
#print axioms rejected
#print axioms exampleLayout
#print axioms verified
end Fastpq.Security.DeployFile
