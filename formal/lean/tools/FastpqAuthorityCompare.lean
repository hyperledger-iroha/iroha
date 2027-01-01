import FastpqAuthorityGate
import FastpqAuthorityBinding
import FastpqDispatchMemcmpProcess

/-! Run the resolved platform implementation at the actual argument addresses.
Only W0 and the nonvolatile caller state are used after the transfer.
Unobserved volatile registers in the continuation are placeholders. -/
namespace Fastpq.Security.AuthorityNative.Compare
open GuardSave (CPU set)
open WideStack (Stack get)
open DecoderRefinement (writeLE)
open DispatchMemcmpLink (entry Mapped place)
open DispatchMemcmpProcess (Ready checked)
open IteratorMapping (Process)
open NoritoProof (Bytes)
set_option maxHeartbeats 890000
set_option maxRecDepth 16000

def Away (cache p : Nat) : Prop := p+32 ≤ entry cache-16 ∨ entry cache+140 ≤ p

def mappedBytes (cache : Nat) (m : Stack) : Process :=
  place (fun i => some ⟨m i,1,none⟩) cache

theorem readable {m : Stack} {cache p : Nat} (fit : p+32 ≤ 2^64) (out : Away cache p) :
    Ready (mappedBytes cache m) m p := by
  refine ⟨fit,?_⟩
  intro i hi
  unfold Away at out
  exact ⟨⟨m (p+i),1,none⟩,DispatchMemcmpLink.outside _ _ _ (by omega),rfl,rfl⟩

theorem bytes_iff (m : Stack) (p q : Nat) :
    (∀ i, i < 32 → m (p+i) = m (q+i)) ↔ get m p 32 = get m q 32 := by
  constructor
  · intro same
    exact List.map_congr_left fun i hi => same i (List.mem_range.mp hi)
  · intro eq i hi
    have x := DeployWire.byteAt (m:=m) (p:=p) (n:=32) hi
    rw [eq,DeployWire.byteAt hi] at x
    exact Option.some.inj x.symm

theorem head (m : Stack) (p : Nat) : get m p 33 = m p :: get m (p+1) 32 := by
  unfold WideStack.get
  rw [List.range_succ_eq_map,List.map_cons,List.map_map,Nat.add_zero]
  apply congrArg (List.cons _)
  apply List.map_congr_left
  intro i _
  change m (p+i.succ) = _
  rw [show p+i.succ = p+1+i by omega]

def finish (b : CPU) (r : DispatchMemcmp.Result) : CPU :=
  {b with pc := (b.reg 30).toNat, reg := set b.reg 0 r.x0.toUInt64}

def transfer (target : Option Nat) (expected : Nat) (n : UInt64)
    (response : Option DispatchMemcmp.Result) (b : CPU) : Option CPU := do
  let dest ← target
  guard (dest = expected ∧ n = 32)
  let r ← response
  return finish b r

def run (s cache : Nat) (m : Process) (b : CPU) : Option CPU :=
  transfer (Binding.target s b) (entry cache) (b.reg 2)
    (checked m cache (b.reg 0).toNat (b.reg 1).toNat) b

private theorem taken {t : Option Nat} {v : Nat} {n : UInt64}
    {u : Option DispatchMemcmp.Result} {r : DispatchMemcmp.Result} (a : CPU)
    (dest : t = some v) (size : n = 32) (res : u = some r) :
    transfer t v n u a = some (finish a r) := by
  subst t n u
  simp only [transfer,Option.bind_eq_bind,Option.bind_some,and_self,guard,↓reduceIte,Option.pure_def]

structure Returned (s cache : Nat) (m : Process) (a b c : CPU) : Prop where
  resolution : Binding.Evidence s cache b
  executed : ∃ r, checked m cache (b.reg 0).toNat (b.reg 1).toNat = some r ∧
    DispatchMemcmp.Correct a.mem (b.reg 0).toNat a.mem (b.reg 1).toNat r ∧ c = finish b r
  sp : c.sp = a.sp
  mem : c.mem = a.mem
  pc : c.pc = s+0x109e31148
  x19 : c.reg 19 = a.reg 19
  x21 : c.reg 21 = Gate.pointer a
  x24 : c.reg 24 = 33
  hit : (c.reg 0).toUInt32 = 0 ↔
    get a.mem ((Gate.pointer a).toNat+1) 32 = get a.mem (a.reg 23).toNat 32

private theorem low (n : Nat) : n.toUInt64.toUInt32 = UInt32.ofNat n := by
  apply UInt32.toNat_inj.mp
  simp only [UInt64.toNat_toUInt32,Nat.toUInt64,UInt64.toNat_ofNat',UInt32.toNat_ofNat']
  omega

theorem leftArg {a b : CPU} {s : Nat} (called : Gate.Called s a b)
    (fit : (Gate.pointer a).toNat+33 ≤ 2^64) :
    (b.reg 0).toNat = (Gate.pointer a).toNat+1 := by
  rw [called.x0,UInt64.toNat_add]
  change ((Gate.pointer a).toNat+1)%2^64 = _
  omega

private theorem observed (m : Stack) (p q i j : Nat) (pi : p = i) (qj : q = j)
    (n : Nat) (word : UInt32.ofNat n = DispatchMemcmp.compare m p m q 32) :
    n.toUInt64.toUInt32 = 0 ↔ get m i 32 = get m j 32 := by
  subst i j
  exact (iff_of_eq (congrArg (· = 0) ((low n).trans word))).trans
    ((DispatchMemcmp.contract m p m q).trans (bytes_iff m p q))

private theorem returned {m : Process} {s cache : Nat} {a b : CPU} {r : DispatchMemcmp.Result}
    (path : Binding.Evidence s cache b) (called : Gate.Called s a b)
    (res : checked m cache (b.reg 0).toNat (b.reg 1).toNat = some r)
    (correct : DispatchMemcmp.Correct a.mem (b.reg 0).toNat a.mem (b.reg 1).toNat r)
    (pc : (b.reg 30).toNat = s+0x109e31148)
    (hit : r.x0.toUInt64.toUInt32 = 0 ↔
      get a.mem ((Gate.pointer a).toNat+1) 32 = get a.mem (a.reg 23).toNat 32) :
    Returned s cache m a b (finish b r) :=
  ⟨path,⟨r,res,correct,rfl⟩,called.sp,called.mem,pc,
    called.regs 19 (by decide) (by decide) (by decide) (by decide),called.x21,called.x24,hit⟩

theorem executed {a b : CPU} {disk : Stack} {s cache h : Nat} {m : Process}
    (ok : Binding.check disk = true) (loc : DeployService.Locations s cache)
    (img : DeployConsumer.Image disk a.mem h s)
    (slot : get a.mem (s+0x117e8c4e8) 8 = writeLE 8 (entry cache))
    (called : Gate.Called s a b) (fit : (Gate.pointer a).toNat+33 ≤ 2^64)
    (body : Mapped m cache)
    (left : Ready m a.mem ((Gate.pointer a).toNat+1))
    (right : Ready m a.mem (a.reg 23).toNat) :
    ∃ c, run s cache m b = some c ∧ Returned s cache m a b c := by
  obtain ⟨dest,path⟩ := Binding.linked ok loc (by rw [called.mem];exact img : DeployConsumer.Image disk b.mem h s)
    called.pc (by rw [called.mem];exact slot)
  have x0 := leftArg called fit
  rw [← x0] at left
  rw [← called.x1] at right
  obtain ⟨r,step,word,correct⟩ := DispatchMemcmpProcess.receipt body left right
  have pc : (b.reg 30).toNat = s+0x109e31148 := by
    have := img.layout.fits
    rw [called.lr,GuardPowerBytes.repr (by omega)]
  exact ⟨finish b r,taken b dest called.x2 step, returned path called step correct pc
    (observed a.mem _ _ _ _ x0 (congrArg UInt64.toNat called.x1) _ word)⟩

private theorem combine (m : Stack) (p q : Nat) (k : Bytes) (tag : m p = 0)
    (w : get m q 32 = k) : get m (p+1) 32 = get m q 32 ↔ get m p 33 = 0 :: k := by
  rw [head,tag,w]
  simp

theorem tagged {a b c : CPU} {s cache : Nat} {m : Process} {k : Bytes}
    (valid : Gate.Valid a) (ret : Returned s cache m a b c)
    (witness : get a.mem (a.reg 23).toNat 32 = k) :
    (c.reg 0).toUInt32 = 0 ↔ get a.mem (Gate.pointer a).toNat 33 = 0 :: k := by
  exact ret.hit.trans (combine a.mem (Gate.pointer a).toNat (a.reg 23).toNat k valid.2.1 witness)

#print axioms readable
#print axioms bytes_iff
#print axioms head
#print axioms leftArg
#print axioms executed
#print axioms tagged
end Fastpq.Security.AuthorityNative.Compare
