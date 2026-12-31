import FastpqDeployDalekRelation
import FastpqDeployDalekAbi

/-! Initial relations for two independent calls. Only SP and the
argument pointers receive constant labels. All other registers, both
flags and every byte outside the supplied slice may differ. Readiness
is used explicitly when turning byte values back into optional reads. -/
namespace Fastpq.Security.DeployDalekFlow
open DeployDalekMachine (State Mem size bytes)
open DeployDalekCalls (top keyFrame pointFrame)
open DeployDalekAbstract (unit mask)
open DeployDalekMemory (Ready)
open DeployDalekAbi (Key Point Entry)
open NoritoProof (Bytes)
set_option maxHeartbeats 650000
set_option maxRecDepth 24000

variable {s t : State}

private theorem blank (l : Entry s) (r : Entry t) (ql : s.q.size = 32)
    (qr : t.q.size = 32) (bits : Nat) (same : Equal bits s.mem t.mem) :
    Rel ({bits} : T) s t := by
  refine ⟨l.width,r.width,ql,qr,?_,?_,?_,same,Pointers.empty _ _⟩
  · intro i _
    simp only [T.raw,DeployDalekAbstract.slot,Nat.zero_div,Nat.zero_mod]
    exact Agree.free _ _
  · intro i _ h
    simp only [T.v,DeployDalekAbstract.slot,Nat.zero_div,Nat.zero_mod,bne_self_eq_false] at h
    cases h
  · intro h
    cases h

private theorem registersOnly {a : T} (m : Rel a s t) (g : Nat)
    (regs : ∀ i, i < 32 → Agree (DeployDalekAbstract.slot g i) (s.raw i) (t.raw i)) :
    Rel {a with g := g} s t :=
  ⟨m.sg,m.tg,m.sq,m.tq,regs,m.vecs,m.flags,m.mem,m.cells⟩

private theorem bindConstant {a : T} (m : Rel a s t) (d v : Nat)
    (lt : v < size) (l : s.raw d = v) (r : t.raw d = v) : Rel (a.set d (v+2)) s t := by
  apply registersOnly m (DeployDalekAbstract.patch a.g d 1 (v+2))
  intro i hi
  rw [DeployDalekAbstract.slot_set _ _ _ _ (Agree.constant v lt).bound]
  split
  · subst i
    rw [l,r]
    exact Agree.constant _ lt
  · exact m.regs i hi

private theorem frames (l : Entry s) (r : Entry t) (ql : s.q.size = 32)
    (qr : t.q.size = 32) (p n : Nat) (lp : s.x 0 = p) (rp : t.x 0 = p)
    (same : Equal (mask p n) s.mem t.mem) : Rel (frame p n) s t := by
  have lt : p < size := by
    have v : s.x 0 < size := l.regs 0 (by decide)
    rw [lp] at v
    exact v
  have m := blank l r ql qr _ same
  have stk := bindConstant m 31 top (by decide) l.sp r.sp
  exact bindConstant stk 0 _ lt lp rp

theorem keys (l : Key s) (r : Key t) (ql : s.q.size = 32) (qr : t.q.size = 32)
    (same : Equal (mask (top+336) 32) s.mem t.mem) : Rel key s t :=
  bindConstant (frames l.toEntry r.toEntry ql qr _ _ l.ptr r.ptr same)
    8 (top+168) (by decide) l.out r.out

theorem points (l : Point s) (r : Point t) (ql : s.q.size = 32) (qr : t.q.size = 32)
    (same : Equal (mask top 160) s.mem t.mem) : Rel point s t :=
  frames l.toEntry r.toEntry ql qr _ _ l.ptr r.ptr same

private theorem present {x y : Option UInt8} (l : x.isSome = true) (r : y.isSome = true)
    (eq : x.getD 0 = y.getD 0) : x = y := by
  cases x <;> cases y
  · cases l
  · cases l
  · cases r
  · exact congrArg some eq

private theorem atByte (m : Mem) (p n j : Nat) (lt : j < n) :
    (bytes m p n)[j]?.getD 0 = (DeployDalekMachine.read m (p+j)).getD 0 := by
  have sz : j < (bytes m p n).length := by
    simp only [bytes,List.length_map,List.length_range,lt]
  rw [List.getElem?_eq_getElem sz]
  simp only [bytes,List.getElem_map,List.getElem_range,Option.getD_some]

theorem equalSlice {m n : Mem} {p k : Nat} (ml : m.size = 2560) (nl : n.size = 2560)
    (l : Ready m p k) (r : Ready n p k) (same : bytes m p k = bytes n p k) :
    Equal (mask p k) m n := by
  refine ⟨ml,nl,?_⟩
  intro i hi
  rw [DeployDalekAbstract.marked,decide_eq_true_eq] at hi
  have lt : i-p < k := by omega
  have eq := congrArg (fun bs : Bytes => bs[i-p]?.getD 0) same
  simp only [atByte _ _ _ _ lt] at eq
  have obs := present (l (i-p) lt) (r (i-p) lt) eq
  rw [Nat.add_sub_of_le hi.1] at obs
  exact obs

theorem sameKey (l : Key s) (r : Key t)
    (same : bytes s.mem (top+336) 32 = bytes t.mem (top+336) 32) :
    Equal (mask (top+336) 32) s.mem t.mem :=
  equalSlice l.capacity r.capacity l.ready r.ready same

theorem samePoint (l : Point s) (r : Point t)
    (same : bytes s.mem top 160 = bytes t.mem top 160) :
    Equal (mask top 160) s.mem t.mem :=
  equalSlice l.capacity r.capacity l.ready r.ready same

private theorem canonical {a : DeployDalekAbstract.A}
    (m : DeployDalekSimulation.Models a (fun _ => 0) s) (sp : a.sp = top) : Entry s := by
  have h : a.sp < size := by rw [sp];decide
  exact ⟨m.width,fun i hi => (m.regs i hi).2.1,m.ok,m.capacity,(m.sp.known h).symm.trans sp⟩

theorem canonicalKey (k : Bytes) (w : k.length = 32) :
    Key (keyFrame k) ∧ (keyFrame k).q.size = 32 := by
  have m := DeployDalekSimulation.keyFrame k w
  have l := canonical m (by decide +kernel)
  have p := ((m.x 0 (by decide)).known (by decide +kernel)).symm
  have q := ((m.x 8 (by decide)).known (by decide +kernel)).symm
  have z := m.readReady (top+336) 32 (by decide +kernel)
  refine ⟨⟨l,p.trans (by decide +kernel),q.trans (by decide +kernel),
    (DeployDalekMemory.ready ..).mp z⟩,?_⟩
  simp only [keyFrame,DeployDalekCalls.initial,State.put,State.base,
    Nat.reduceEqDiff,↓reduceIte,Array.size_replicate]

theorem canonicalPoint (k : Bytes) (w : k.length = 160) :
    Point (pointFrame k) ∧ (pointFrame k).q.size = 32 := by
  have m := DeployDalekSimulation.pointFrame k w
  have l := canonical m (by decide +kernel)
  have p := ((m.x 0 (by decide)).known (by decide +kernel)).symm
  have z := m.readReady top 160 (by decide +kernel)
  refine ⟨⟨l,p.trans (by decide +kernel),(DeployDalekMemory.ready ..).mp z⟩,?_⟩
  simp only [pointFrame,DeployDalekCalls.initial,State.put,State.base,
    Nat.reduceEqDiff,↓reduceIte,Array.size_replicate]

private theorem staged (p n : Nat) (k : Bytes) (w : k.length = n) (ok : p+n ≤ 2560) :
    bytes (DeployDalekCalls.initial k p).mem p n = k := by
  have room : p+k.length ≤ ({} : State).mem.size := by
    rw [w,show ({} : State).mem.size = 2560 by decide];exact ok
  have h := DeployDalekMemory.bytesWrite ({} : State).mem p k 0 n room (by omega)
  rw [Nat.add_zero,List.drop_zero,List.take_of_length_le (by omega)] at h
  simp only [DeployDalekCalls.initial,State.put,State.base,Nat.reduceEqDiff,↓reduceIte]
  exact h

theorem keyBytes (k : Bytes) (w : k.length = 32) :
    bytes (keyFrame k).mem (top+336) 32 = k := by
  simp only [keyFrame,State.put,State.base,Nat.reduceEqDiff,↓reduceIte]
  exact staged _ _ k w (by decide)

theorem pointBytes (k : Bytes) (w : k.length = 160) :
    bytes (pointFrame k).mem top 160 = k := staged _ _ k w (by decide)

#print axioms keys
#print axioms points
#print axioms equalSlice
#print axioms sameKey
#print axioms samePoint
#print axioms canonicalKey
#print axioms canonicalPoint
#print axioms keyBytes
#print axioms pointBytes
end Fastpq.Security.DeployDalekFlow
