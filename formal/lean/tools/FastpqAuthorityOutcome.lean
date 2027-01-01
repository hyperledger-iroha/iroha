import FastpqAuthoritySettle

/-! The constructor may fail or change the bytes. A well-formed response
issues a comparison. For every suitable mapping, the success return is
equivalent to the exact 33-byte match, including the Ed25519 tag. -/
namespace Fastpq.Security.AuthorityNative
open GuardSave (CPU)
open WideStack (Stack get)
open NoritoProof (Bytes)
open IteratorMapping (Process)
open DeployService (Locations)
set_option maxHeartbeats 1180000
set_option maxRecDepth 20000

def Match (b : CPU) (k : Bytes) := get b.mem (Gate.pointer b).toNat 33 = 0 :: k

structure Storage (f : Nat) (b : CPU) : Prop where
  fit : (Gate.pointer b).toNat+33 ≤ 2^64
  away : (Gate.pointer b).toNat+33 ≤ f+560-64-528-2576 ∨ f+1056 ≤ (Gate.pointer b).toNat

structure Mapping (cache : Nat) (b : CPU) (m : Process) : Prop where
  body : DispatchMemcmpLink.Mapped m cache
  left : DispatchMemcmpProcess.Ready m b.mem ((Gate.pointer b).toNat+1)
  right : DispatchMemcmpProcess.Ready m b.mem (b.reg 23).toNat

def Compared (disk : Stack) (s cache f : Nat) (sigp tx : UInt64) (k sig : Bytes)
    (b c : CPU) (m : Process) (post : CPU → UInt64 → Prop) : Prop :=
  ∃ d e, Compare.run s cache m c = some d ∧ Compare.Returned s cache m b c d ∧
    Decode.resume s d = some e ∧
    ((Match b k ∧ (d.reg 0).toUInt32 = 0 ∧ Decode.Returned d e ∧
      PayloadNative.Start disk s cache f e (Gate.pointer b) sigp tx k sig ∧ post e (Gate.pointer b)) ∨
     (¬Match b k ∧ (d.reg 0).toUInt32 ≠ 0 ∧ e.pc = s+0x109e3114c ∧ e.mem = d.mem))

def Outcome (disk : Stack) (s cache f : Nat) (sigp tx : UInt64) (k sig : Bytes)
    (b : CPU) (post : CPU → UInt64 → Prop) : Prop :=
  ∃ c, Gate.run s b = some c ∧
    ((¬Gate.Valid b ∧ (c.pc = s+0x109e311a8 ∨ c.pc = s+0x109e3114c)) ∨
      (Gate.Valid b ∧ Gate.Called s b c ∧
        (Storage f b → Compare.Away cache ((Gate.pointer b).toNat+1) →
          Compare.Away cache (b.reg 23).toNat → ∃ m, Mapping cache b m) ∧
        ∀ m, Storage f b → Mapping cache b m → Compared disk s cache f sigp tx k sig b c m post))

variable {disk : Stack} {s cache f : Nat} {a b c : CPU} {sigp tx : UInt64} {k sig : Bytes}
  {post : CPU → UInt64 → Prop} {m : Process}

theorem mapped (loc : Locations s cache) (p : Parsed s f sigp tx a b k)
    (v : Storage f b) (l : Compare.Away cache ((Gate.pointer b).toNat+1))
    (r : Compare.Away cache (b.reg 23).toNat) : ∃ m, Mapping cache b m :=
  ⟨Compare.mappedBytes cache b.mem,DispatchMemcmpLink.mapped _ ⟨loc.pages,loc.room⟩,
    Compare.readable v.fit l,Compare.readable p.fit r⟩

theorem compared (ok : Checked disk) (loc : Locations s cache)
    (x : Initial disk s cache f a sigp tx sig) (p : Parsed s f sigp tx a b k)
    (valid : Gate.Valid b) (call : Gate.Called s b c) (v : Storage f b) (map : Mapping cache b m)
    (next : ∀ e kp, PayloadNative.Start disk s cache f e kp sigp tx k sig → post e kp) :
    Compared disk s cache f sigp tx k sig b c m post := by
  have img := p.keep.image x.image
  have slot := (PayloadNative.read (t:=b.mem) (m:=a.mem) (p:=s+0x117e8c4e8) (n:=8)
    (fun i lo hi => p.keep.code i (by omega) (by omega))).trans x.slot
  obtain ⟨d,go,ret⟩ := Compare.executed ok.bind loc img slot call v.fit map.body map.left map.right
  have atReturn : DeployConsumer.Image disk d.mem (f+560-64-528-1216) s := by
    rw [ret.mem];exact img
  have same : (d.reg 0).toUInt32 = 0 ↔ Match b k := Compare.tagged valid ret p.witness
  by_cases hit : (d.reg 0).toUInt32 = 0
  · have sp := ret.sp.trans p.sp
    have fits := x.fits
    have away := x.away
    have dst : d.reg 19 = (d.sp+256).toUInt64 := by rw [ret.x19,p.x19,sp]
    obtain ⟨e,back,done⟩ := Decode.returned ok.decode atReturn ret.pc (by omega) (by omega) dst hit
    have start := settled ok x p valid v.fit v.away ret hit done
    exact ⟨d,e,go,ret,back,.inl ⟨same.mp hit,hit,done,start,next _ _ start⟩⟩
  · obtain ⟨e,back,pc,_,_,unchanged⟩ := Decode.refused ok.decode atReturn ret.pc hit
    exact ⟨d,e,go,ret,back,.inr ⟨fun h => hit (same.mpr h),hit,pc,unchanged⟩⟩

theorem outcome (ok : Checked disk) (loc : Locations s cache)
    (x : Initial disk s cache f a sigp tx sig) (p : Parsed s f sigp tx a b k)
    (next : ∀ e kp, PayloadNative.Start disk s cache f e kp sigp tx k sig → post e kp) :
    Outcome disk s cache f sigp tx k sig b post := by
  obtain ⟨c,go,choice⟩ := Gate.executed ok.gate (p.keep.image x.image) p.pc p.x20 p.x22
  rcases choice with ⟨valid,call⟩ | bad
  · exact ⟨c,go,.inr ⟨valid,call,mapped loc p,fun _ v map => compared ok loc x p valid call v map next⟩⟩
  · exact ⟨c,go,.inl bad⟩

#print axioms mapped
#print axioms compared
#print axioms outcome
end Fastpq.Security.AuthorityNative
