import FastpqGuardPowerBytes

/-! Execute each decoded group on a live register bank and byte memory.
The initial copy uses X0. Subsequent groups may clobber caller-saved
registers. The helper retains its arguments in X19 and X20. -/
namespace Fastpq.Security.GuardPowerSteps
open StrictField (Fp)
open GuardPower (Op input output Frame)
open GuardSave (Bank CPU)
open GuardPowerBytes
open GuardPowerLeaves (multiply repeatSquare)
set_option maxHeartbeats 90000
set_option maxRecDepth 16384

structure Targets where
  sqSlide : Nat
  mulSlide : Nat

def size : Op → Nat
  | .copy p => if p = 40 then 20 else 16
  | _ => 16

def ptr (s : CPU) (p : Nat) :=
  if p = input then (s.reg 19).toNat else if p = output then (s.reg 20).toNat
  else if p ≤ 240 then s.sp+p else (s.reg 29).toNat-(480-p)

def fromCopy (s : CPU) (p : Nat) :=
  if p = input then (s.reg 0).toNat else if p = 360 then (s.reg 21).toNat else ptr s p

def productArgs (s : CPU) (d i j : Nat) : Bank :=
  let r := GuardSave.set s.reg 8 (ptr s d).toUInt64
  let r := GuardSave.set r 0 (ptr s i).toUInt64
  let r := GuardSave.set r 1 (ptr s j).toUInt64
  GuardSave.set r 30 (s.pc+16).toUInt64

def squareArgs (s : CPU) (d i n : Nat) : Bank :=
  let r := GuardSave.set s.reg 0 (ptr s d).toUInt64
  let r := GuardSave.set r 1 (ptr s i).toUInt64
  let r := GuardSave.set r 2 n.toUInt64
  GuardSave.set r 30 (s.pc+16).toUInt64

def step (targets : Targets) (s : CPU) : Op → Option CPU
  | .copy p =>
    let src := fromCopy s p
    let d := (s.reg 29).toNat-80
    let hi := DecoderRefinement.little (WideStack.get s.mem (src+32) 8)
    some ⟨s.sp,s.pc+size (.copy p),GuardSave.set s.reg 8 hi.toUInt64,GuardPre.copy s.mem d src⟩
  | .sq d i n => repeatSquare s.mem s.sp targets.sqSlide (squareArgs s d i n)
  | .mul d i j => multiply s.mem s.sp targets.mulSlide (productArgs s d i j)

structure Live (a : Area) (s : CPU) : Prop where
  sp : s.sp = a.base
  x19 : (s.reg 19).toNat = a.src
  x20 : (s.reg 20).toNat = a.dst
  x21 : (s.reg 21).toNat = a.base+360
  x29 : (s.reg 29).toNat = a.base+480

def Kept (r t : Bank) := ∀ i, 19 ≤ i → i ≠ 30 → t i = r i

structure Result (a : Area) (s t : CPU) (g : Frame Fp) (len : Nat) : Prop where
  sp : t.sp = a.base
  pc : t.pc = s.pc+len
  reg : Kept s.reg t.reg
  mem : Matches a g t.mem
  fixed : Fixed a s.mem t.mem

variable {a : Area} {s t : CPU} {f g : Frame Fp}

theorem Result.live {n} (v : Result a s t g n) (h : Live a s) : Live a t := by
  refine ⟨v.sp,?_,?_,?_,?_⟩
  all_goals rw [v.reg _ (by decide) (by decide)]
  exact h.x19
  exact h.x20
  exact h.x21
  exact h.x29

theorem Live.ptrEq (h : Live a s) {i} (c : Cell i) : ptr s i = addr a i := by
  rcases c with l|rfl|rfl
  · rw [here a l]; unfold Local at l
    simp only [ptr,input,output,show i ≠ 512 by omega,show i ≠ 552 by omega,↓reduceIte,h.sp,h.x29]
    split <;> omega
  · exact h.x19
  · exact h.x20

theorem Live.copyEq (h : Live a s) {i} (c : Cell i)
    (x0 : i = input → (s.reg 0).toNat = a.src) : fromCopy s i = addr a i := by
  unfold fromCopy
  split
  · rename_i e; rw [x0 e,e,src]
  split
  · rename_i e; rw [e,h.x21,here a (show Local 360 by exact ⟨rfl,by decide⟩)]
  · exact h.ptrEq c

abbrev exec := GuardPower.execute GuardSquare.run GuardProduct.run

theorem copied (targets : Targets) (h : Live a s) (m : Matches a f s.mem) (p : Nat)
    (cp : Cell p) (ne : p ≠ 400) (x0 : p = input → (s.reg 0).toNat = a.src)
    (done : exec f (.copy p) = some g) :
    ∃ t, step targets s (.copy p) = some t ∧ Result a s t g (size (.copy p)) := by
  unfold exec at done
  rw [GuardPower.execute] at done
  cases v : f.slot p with
  | none => rw [v] at done; contradiction
  | some x =>
    rw [v] at done
    cases done
    have wd : Local 400 := ⟨rfl,by decide⟩
    have cd : Cell 400 := .inl wd
    have d : (s.reg 29).toNat-80 = addr a 400 := by rw [h.x29,here a wd];omega
    rw [step,h.copyEq cp x0,d,GuardPre.transferred _ _ _ (separate a cp cd ne),m _ cp _ v]
    refine ⟨_,rfl,h.sp,rfl,?_,m.put cd x,store a _ (.inl wd) _⟩
    intro i hi _
    simp only [GuardSave.set,show i ≠ 8 by omega,↓reduceIte]

theorem multiplied (targets : Targets) (h : Live a s) (m : Matches a f s.mem) (d i j : Nat)
    (wd : Writable d) (ci : Cell i) (cj : Cell j) (fits : s.pc+16 < 2^64)
    (done : exec f (.mul d i j) = some g) :
    ∃ t, step targets s (.mul d i j) = some t ∧ Result a s t g 16 := by
  unfold exec at done
  rw [GuardPower.execute] at done
  cases v : f.slot i with
  | none => rw [v] at done; contradiction
  | some x =>
    rw [v] at done
    simp only [bind,Option.bind_some] at done
    cases u : f.slot j with
    | none => rw [u] at done; contradiction
    | some y =>
      rw [u] at done
      cases done
      let r := productArgs s d i j
      have left : (r 0).toNat = addr a i := by
        change (ptr s i).toUInt64.toNat = _
        rw [h.ptrEq ci,bounded a ci]
      have right : (r 1).toNat = addr a j := by
        change (ptr s j).toUInt64.toNat = _
        rw [h.ptrEq cj,bounded a cj]
      have dest : (r 8).toNat = addr a d := by
        change (ptr s d).toUInt64.toNat = _
        rw [h.ptrEq wd.cell,bounded a wd.cell]
      obtain ⟨last,call,rest⟩ := GuardPowerLeaves.product s.mem a.base targets.mulSlide r x y a.room
        (left.symm ▸ (range a ci).1) (right.symm ▸ (range a cj).1) (dest.symm ▸ (range a wd.cell).1)
        (left.symm ▸ m.readAt ci v) (right.symm ▸ m.readAt cj u)
      rw [dest] at call
      rw [step,h.sp]
      refine ⟨_,call,rfl,show (r 30).toNat = s.pc+16 from repr fits,?_,(m.spill r).put wd.cell _,
        (spill a _ r).trans (store a _ wd _)⟩
      intro k hk ne
      change last k = _
      rw [rest k hk]
      simp only [r,productArgs,GuardSave.set,ne,show k ≠ 0 by omega,show k ≠ 1 by omega,
        show k ≠ 8 by omega,↓reduceIte]

theorem squared (targets : Targets) (h : Live a s) (m : Matches a f s.mem) (d i n : Nat)
    (wd : Writable d) (wi : Writable i) (pos : 0 < n) (count : n < 2^32)
    (fits : s.pc+16 < 2^64) (done : exec f (.sq d i n) = some g) :
    ∃ t, step targets s (.sq d i n) = some t ∧ Result a s t g 16 := by
  unfold exec at done
  rw [GuardPower.execute] at done
  cases v : f.slot i with
  | none => rw [v] at done; contradiction
  | some x =>
    rw [v] at done
    cases done
    let r := squareArgs s d i n
    have left : (r 1).toNat = addr a i := by
      change (ptr s i).toUInt64.toNat = _
      rw [h.ptrEq wi.cell,bounded a wi.cell]
    have dest : (r 0).toNat = addr a d := by
      change (ptr s d).toUInt64.toNat = _
      rw [h.ptrEq wd.cell,bounded a wd.cell]
    have cnt : (r 2).toNat = n := repr (by omega)
    obtain ⟨last,call,rest⟩ := GuardPowerLeaves.square s.mem a.base targets.sqSlide r x n a.room
      (dest.symm ▸ (range a wd.cell).1) (left.symm ▸ (range a wi.cell).1) cnt pos count
      (left.symm ▸ m.readAt wi.cell v)
    rw [dest,left] at call
    rw [step,h.sp]
    refine ⟨_,call,rfl,show (r 30).toNat = s.pc+16 from repr fits,?_,((m.spill r).put wi.cell _).put wd.cell _,
      ((spill a _ r).trans (store a _ wi _)).trans (store a _ wd _)⟩
    intro k hk ne
    change last k = _
    rw [rest k hk]
    simp only [r,squareArgs,GuardSave.set,ne,show k ≠ 0 by omega,show k ≠ 1 by omega,
      show k ≠ 2 by omega,↓reduceIte]

#print axioms copied
#print axioms multiplied
#print axioms squared
end Fastpq.Security.GuardPowerSteps
