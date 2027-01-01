import FastpqDeployNormalWire

/-! Supply a computed raw digest to the post-finalizer CPU projection.
This is a functional memory update. The finalizer's machine stores and
their execution are outside this statement. -/
namespace Fastpq.Security.PayloadStream
open DeployFlow DeployFlow.Normal
open GuardSave (CPU)
open WideStack (Stack get put)
open SourceAdmission (Hash)
open NoritoProof (Bytes)
set_option maxRecDepth 22000
set_option maxHeartbeats 600000

def fill (a : CPU) (h : Hash) : CPU :=
  {a with mem := put a.mem (a.sp+208) h.toList}

def slot (a : CPU) : Hash :=
  Vector.ofFn fun i => a.mem (a.sp+208+i.val)

structure Pending (disk : Stack) (s cache : Nat) (a : CPU) (kp sigp tx : UInt64)
    (k sig : Bytes) : Prop where
  initial : ∃ old, HashReturn.Input disk s cache a kp sigp tx k sig old

variable {disk : Stack} {s cache : Nat} {a : CPU} {kp sigp tx : UInt64}
    {k sig : Bytes} {old : Hash}

theorem read_slot (a : CPU) : get a.mem (a.sp+208) 32 = (slot a).toList := by
  apply List.ext_getElem
  · simp [WideStack.get]
  · intro i _ _
    simp [WideStack.get,slot]

theorem pending (x : HashReturn.Input disk s cache a kp sigp tx k sig old) :
    Pending disk s cache a kp sigp tx k sig := ⟨old,x⟩

/-- The witness is determined by reading the CPU, whatever those bytes are. -/
theorem pending_iff :
    Pending disk s cache a kp sigp tx k sig ↔
      HashReturn.Input disk s cache a kp sigp tx k sig (slot a) := by
  refine ⟨fun p => ?_,pending⟩
  obtain ⟨v,x⟩ := p.initial
  have e : slot a = v := Vector.toList_inj.mp ((read_slot a).symm.trans x.raw)
  rw [e]
  exact x

theorem fill_read (a : CPU) (h : Hash) : get (fill a h).mem (a.sp+208) 32 = h.toList :=
  AffineFrame.read _ _ _ h.toList (by simp)

theorem fill_outside (a : CPU) (h : Hash) (i : Nat) (away : i < a.sp+208 ∨ a.sp+240 ≤ i) :
    (fill a h).mem i = a.mem i :=
  WideStack.outside _ _ h.toList i (by simp only [Vector.length_toList];omega)

theorem filled (ok : HashReturn.check disk = true)
    (p : Pending disk s cache a kp sigp tx k sig) (h : Hash) :
    HashReturn.Input disk s cache (fill a h) kp sigp tx k sig h := by
  have x := pending_iff.mp p
  have same : ∀ i, s+0x100000000 ≤ i → i < s+0x118d08000 → (fill a h).mem i = a.mem i := by
    intro i lo hi
    have := x.away
    exact fill_outside a h i (by omega)
  have keep (addr n : Nat) (safe : addr+n ≤ a.sp+208 ∨ a.sp+240 ≤ addr) :
      get (fill a h).mem addr n = get a.mem addr n :=
    AffineFrame.apart _ _ _ _ h.toList (by simp only [Vector.length_toList];omega)
  have saved (off : Nat) (lo : 240 ≤ off) :
      Digest.load (fill a h).mem (a.sp+off) = Digest.load a.mem (a.sp+off) := by
    unfold Digest.load
    rw [keep _ _ (by omega)]
  have good := DeployAdmission.base (Normal.base (Normal.Copy.base (HashReturn.base ok).2))
  have da := x.descApart
  have ka := x.keyApart
  have sa := x.sigApart
  refine ⟨⟨x.image.accepted,x.image.layout,x.image.text.afterReturn same⟩,
    DeployBind.moved good x.image.layout.page x.image.layout.fits x.ready same,
    x.pc,x.frame,x.fits,x.away,x.scratch,x.base,x.tag,x.x24,fill_read a h,
    (saved 512 (by decide)).trans x.x22,(saved 520 (by decide)).trans x.transaction,
    (saved 544 (by decide)).trans x.fp,(saved 552 (by decide)).trans x.lr,
    x.sigFits,x.keyFits,da,ka,sa,?_,?_,?_,?_⟩
  · exact (keep _ _ (by omega)).trans x.sigDesc
  · exact (keep (a.sp+640) 16 (by omega)).trans x.keyDesc
  · exact (keep _ _ (by omega)).trans x.tagged
  · exact (keep _ _ (by omega)).trans x.signature

#print axioms read_slot
#print axioms pending
#print axioms pending_iff
#print axioms fill_read
#print axioms fill_outside
#print axioms filled
end Fastpq.Security.PayloadStream
