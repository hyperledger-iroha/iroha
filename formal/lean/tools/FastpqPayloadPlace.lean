import FastpqPayloadStart

/-! A witness at the return from the ordinary key helper. Reuse the
earlier placement of transaction, signature, key and caller saves.
Discard the whole inner frame and the old staged key descriptor before
placing the helper response. This proves representability of the input,
without any reachability claim about the helper. -/
namespace Fastpq.Security.PayloadNative
open GuardSave (CPU Bank)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open DeployService (Locations)
open DeployMach (fileSize)
open DeployMachFix (Resolver)
open DeployFlow
open DeployFlow.Normal
open DeployFlow.Digest (load)
open DecoderRefinement (writeLE)
set_option maxHeartbeats 1200000
set_option maxRecDepth 28000

structure Fresh (s : Nat) (m : Stack) (f : Nat) (a : CPU) (tx : UInt64) : Prop where
  original : ∀ i, f-512 ≤ i → i < f+656 → a.mem i = m i
  slots : DeployFlow.Normal.Place.Slots s m a.mem (f+560) (a.reg 19) tx

variable {disk m t : Stack} {p s cache : Nat} {k sig : Bytes} {h : Hash}

def response (p : Nat) (m t : Stack) : Stack :=
  let raw := fun i => if p+4080 ≤ i ∧ i < p+5248 then m i else t i
  let tag := put raw (p+5312) (writeLE 8 0xffffffffffffffff)
  let ptr := put tag (p+5320) (writeLE 8 (p+496))
  put ptr (p+5328) (writeLE 8 33)

def arrangeKey (p s : Nat) (m t : Stack) : CPU :=
  let r : Bank := fun i =>
    if i = 19 then (p+5680).toUInt64 else if i = 21 then (p+16).toUInt64 else
    if i = 22 then (p+5280).toUInt64 else if i = 24 then (p+5512).toUInt64 else
    if i = 29 then (p+5632).toUInt64 else if i = 30 then (s+0x105bc3d20).toUInt64 else 0
  ⟨p+5152,s+0x105bc3d20,r,response p m t⟩

private theorem restore (i : Nat) (lo : p+4080 ≤ i) (hi : i < p+5248) :
    response p m t i = m i := by
  simp (disch := simp only [CompactFields.width];omega) only
    [response,WideStack.outside,lo,hi,and_self,↓reduceIte]

private theorem same (i : Nat) (away : i < p+4080 ∨ (p+5248 ≤ i ∧ i < p+5312) ∨ p+5336 ≤ i) :
    response p m t i = t i := by
  have miss : ¬ (p+4080 ≤ i ∧ i < p+5248) := by omega
  simp (disch := simp only [CompactFields.width];omega) only
    [response,WideStack.outside,miss,↓reduceIte]

private theorem read (i n : Nat)
    (away : i+n ≤ p+4080 ∨ (p+5248 ≤ i ∧ i+n ≤ p+5312) ∨ p+5336 ≤ i) :
    get (response p m t) i n = get t i n := by
  apply List.map_congr_left
  intro j hj
  have := List.mem_range.mp hj
  exact same _ (by omega)

theorem answer (p : Nat) (m t : Stack) :
    load (response p m t) (p+5312) = 0xffffffffffffffff ∧
    load (response p m t) (p+5320) = (p+496).toUInt64 ∧
    load (response p m t) (p+5328) = 33 := by
  have rd (u : Stack) (x y : Nat) : get (put u x (writeLE 8 y)) x 8 = writeLE 8 y :=
    AffineFrame.read _ _ _ _ (CompactFields.width ..)
  have repr (n : Nat) : (DecoderRefinement.little (writeLE 8 n)).toUInt64 = n.toUInt64 := by
    rw [DeployDalekMemory.littleWord]
    apply UInt64.toNat_inj.mp
    simp only [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_mod]
  simp (disch := omega) only [load,response,AffineFrame.apart,rd,repr]
  exact ⟨rfl,trivial,rfl⟩

private theorem untouched (r : Place.Available disk s cache p m t k sig h) :
    Fresh s m (p+4592) (arrangeKey p s m t) (p+16).toUInt64 := by
  have room := r.space.room
  have dst : (p+5680).toUInt64.toNat = p+5680 := GuardPowerBytes.repr (by omega)
  have old := r.slots
  obtain ⟨u,d,x,raw⟩ := old.pairs
  let n := response p m t
  refine ⟨fun i lo hi => restore i (by omega) (by omega),?_⟩
  change Place.Slots s m n (p+5152) (p+5680).toUInt64 (p+16).toUInt64
  exact ⟨(read _ _ (by omega)).trans old.first,(read _ _ (by omega)).trans old.second,
    (read _ _ (by omega)).trans old.third,old.fits,old.above,old.away,
    (read _ _ (by omega)).trans old.untouched,u,d,x,(read _ _ (by omega)).trans raw⟩

theorem fromRows (ok : HashReturn.check disk = true)
    (r : Place.Available disk s cache p m t k sig h) :
    let a := arrangeKey p s m t
    Start disk s cache (p+4592) a (p+496).toUInt64 (p+544).toUInt64 (p+16).toUInt64 k sig ∧
    Fresh s m (p+4592) a (p+16).toUInt64 := by
  have room := r.space.room
  have exe : s+0x118d08000 ≤ p ∨ p+5792 ≤ s := r.space.exe
  have kp : (p+496).toUInt64.toNat = p+496 := GuardPowerBytes.repr (by omega)
  have sg : (p+544).toUInt64.toNat = p+544 := GuardPowerBytes.repr (by omega)
  have tx : (p+16).toUInt64.toNat = p+16 := GuardPowerBytes.repr (by omega)
  have preserved (i : Nat) (lo : s+0x100000000 ≤ i) (hi : i < s+0x118d08000) :
      response p m t i = t i := same _ (by omega)
  have good := DeployAdmission.base (Normal.base (Normal.Copy.base (HashReturn.base ok).2))
  have ready := DeployBind.moved good r.image.layout.page r.image.layout.fits r.ready preserved
  obtain ⟨tag,ptr,len⟩ := answer p m t
  refine ⟨⟨⟨r.image.accepted,r.image.layout,r.image.text.afterReturn preserved⟩,ready,rfl,rfl,
    DeployAdmission.reframe r.frame rfl rfl,by omega,by omega,rfl,rfl,rfl,rfl,tag,ptr,len,
    by omega,by omega,by omega,by omega,by omega,?_,?_,?_⟩,untouched r⟩
  · rw [tx,sg]
    exact (read (p+472) 16 (by omega)).trans r.fields.sigDesc
  · rw [kp]
    exact (read (p+496) 33 (by omega)).trans r.fields.tagged
  · rw [sg]
    exact (read (p+544) 64 (by omega)).trans r.fields.signature

theorem placed (ok : HashReturn.check disk = true) (l : Locations s cache)
    (initial : Stack) (fallback : Resolver) (kw : k.length = 32) (sw : sig.length = 64) :
    ∃ (m : Stack) (f : Nat) (a : CPU) (kp sigp tx : UInt64),
      DeployVerify.load fileSize disk s initial (DeployService.resolver s cache fallback) = some m ∧
      Start disk s cache f a kp sigp tx k sig ∧ Fresh s m f a tx := by
  obtain ⟨p,m,t,go,r⟩ :=
    Place.available (HashReturn.base ok).2 l initial fallback kw sw (Vector.replicate 32 0)
  exact ⟨m,p+4592,arrangeKey p s m t,(p+496).toUInt64,(p+544).toUInt64,(p+16).toUInt64,
    go,fromRows ok r⟩

#print axioms answer
#print axioms fromRows
#print axioms placed
end Fastpq.Security.PayloadNative
