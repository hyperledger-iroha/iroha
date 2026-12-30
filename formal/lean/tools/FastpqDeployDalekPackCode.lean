import FastpqDeployDalekPackMath

/-! Each row contains its exact word, its effect, and a kernel check
against the deployed instruction interpreter for any PC and CPU. The
functional register view is derived from the array after every step. -/
namespace Fastpq.Security.DeployDalekPack
open DeployDalekMachine (State Mem size half load store access bits)
open DeployDalekCalls (next block noneLeft)
open DeployDalekWords (pack packEntry)
open DeployDalekReturn (other sized changed)
open StrictField (Limbs)
set_option maxRecDepth 36000
set_option maxHeartbeats 1600000

abbrev Bank := Nat → Nat
structure View where
  r : Bank
  m : Mem
  ok : Bool

def project (s : State) : View := ⟨s.raw,s.mem,s.ok⟩

inductive Action where
  | put (d : Fin 31) (v : Bank → Nat)
  | get (d : Fin 31) (k : Nat)
  | pair (d e : Fin 31) (k : Nat)
  | byte (d : Nat) (k : Nat)
  | ret

def applyWord (s : State) : Action → State
  | .put d f => s.base d.val (f s.raw)
  | .get d k => access s true ((s.raw 0+k)%size) 8 d.val
  | .pair d e k =>
    let p := (s.raw 0+k)%size
    access (access s true p 8 d.val) true (p+8) 8 e.val
  | .byte d k => access s false ((s.raw 8+k)%size) 1 d
  | .ret => s

def View.set (t : View) (d v : Nat) :=
  {t with r := fun i => if i = d then v%size else t.r i}

def View.get (t : View) (d p : Nat) :=
  let v := load t.m p 8
  {t.set d v.1 with ok := t.ok && v.2}

def tick (s : View) : Action → View
  | .put d f => s.set d (f s.r)
  | .get d k => s.get d ((s.r 0+k)%size)
  | .pair d e k =>
    let p := (s.r 0+k)%size
    (s.get d p).get e (p+8)
  | .byte d k =>
    let p := (s.r 8+k)%size
    let v := if d = 31 then 0 else s.r d
    {s with m := store s.m p 1 v,ok := s.ok && p+1 ≤ s.m.size}
  | .ret => s

theorem set_eq (s : State) (d : Fin 31) (v : Nat) (h : s.g.size = 32) :
    project (s.base d v) = (project s).set d v := by
  have eq : (s.base d v).raw = ((project s).set d v).r := by
    funext i
    change _ = if i = d.val then v%size else s.raw i
    by_cases e : i = d.val
    · subst i; simp only [changed s d v (by omega),↓reduceIte]
    · simp only [e,↓reduceIte,other _ _ _ _ (Ne.symm e)]
  exact congrArg (fun r => View.mk r s.mem s.ok) eq

theorem get_eq (s : State) (d : Fin 31) (p : Nat) (h : s.g.size = 32) :
    project (access s true p 8 d) = (project s).get d p := by
  simp only [access,State.put,show d.val ≠ 31 by omega,↓reduceIte]
  exact set_eq (s.check (load s.mem p 8).2) d (load s.mem p 8).1 h

theorem step (s : State) (op : Action) (h : s.g.size = 32) :
    (applyWord s op).g.size = 32 ∧ project (applyWord s op) = tick (project s) op := by
  cases op with
  | put d f => exact ⟨(sized ..).trans h,set_eq _ _ _ h⟩
  | get d k =>
    refine ⟨?_,get_eq _ _ _ h⟩
    simp only [applyWord,access,show (8:Nat) ≠ 16 by decide,State.put,show d.val ≠ 31 by omega,↓reduceIte,sized,State.check,h]
  | pair d e k =>
    have first (p : Nat) : (access s true p 8 d).g.size = 32 := by
      simp only [access,show (8:Nat) ≠ 16 by decide,State.put,show d.val ≠ 31 by omega,↓reduceIte,sized,State.check,h]
    constructor
    · simp only [applyWord,access,show (8:Nat) ≠ 16 by decide,State.put,show d.val ≠ 31 by omega,show e.val ≠ 31 by omega,
        ↓reduceIte,sized,State.check,h]
    · simp only [applyWord,tick,get_eq _ e _ (first _),get_eq _ d _ h]; rfl
  | byte d k => exact ⟨h,rfl⟩
  | ret => exact ⟨h,rfl⟩

structure Row where
  word : Nat
  act : Action
  checked : ∀ (pc : Nat) (s : State), next noneLeft pc word s = applyWord s act

def row (word : Nat) (a : Action)
    (ok : ∀ (pc : Nat) (s : State), next noneLeft pc word s = applyWord s a := by intros; rfl) :
    Row := ⟨word,a,ok⟩

def action (t : View) (r : Row) := tick t r.act

theorem through (xs : List Row) (s : State) (h : s.g.size = 32) (pc i : Nat) :
    let t := ((xs.map Row.word).zipIdx i).foldl
      (fun u (w,j) => next noneLeft (pc+4*j) w u) s
    t.g.size = 32 ∧ project t = xs.foldl action (project s) := by
  induction xs generalizing s i with
  | nil => exact ⟨h,rfl⟩
  | cons x xs ih =>
    have a := step s x.act h
    simp only [List.map_cons,List.zipIdx_cons,List.foldl_cons,x.checked]
    exact (ih _ a.1 (i+1)).imp_right fun b => b.trans (congrArg (fun t => xs.foldl action t) a.2)

open DeployDalekDecode (decode reg)
open DeployDalekMachine (double sext)
def duplet (w : Nat) (d e : Fin 31) (k : Nat)
    (a : decode w = .pair 8 := by rfl)
    (b : reg w 0 = d.val := by rfl)
    (c : reg w 5 = 0 := by rfl)
    (f : reg w 10 = e.val := by rfl)
    (u : (w >>> 23)%4 = 2 := by rfl)
    (v : w.testBit 22 = true := by rfl)
    (y : sext ((w >>> 15)%128) 7 * 8 = k := by rfl) : Row :=
  row w (.pair d e k) (by
    intros pc s
    rw [next,a]
    change double s w 8 = _
    simp only [double,applyWord,b,c,f,u,v,y,show (2:Nat) ≠ 1 by decide,↓reduceIte])

def fetchRow (w : Nat) (d : Fin 31) (k : Nat)
    (a : decode w = .loadStore 8 false := by rfl)
    (b : reg w 0 = d.val := by rfl)
    (c : reg w 5 = 0 := by rfl)
    (v : w.testBit 22 = true := by rfl)
    (y : (w >>> 10)%4096 * 8 = k := by rfl) : Row :=
  row w (.get d k) (by
    intros pc s
    rw [next,a]
    change DeployDalekMachine.single s w 8 false = _
    simp only [DeployDalekMachine.single,applyWord,b,c,v,y,Bool.false_eq_true,↓reduceIte])

def reduceOps : List Row := [
  duplet 0xa9402809 9 10 0,
  row 0x9240c94b (.put 11 (fun r => r 10%2^51)),
  row 0x8b49cd6b (.put 11 (fun r => r 11 + (r 9 >>> 51))),
  duplet 0xa941b00f 15 12 24,
  row 0xd373fd8d (.put 13 (fun r => bits (r 12) 51 63)),
  fetchRow 0xf940080e 14 16,
  row 0x9240c929 (.put 9 (fun r => r 9%2^51)),
  row 0x9240c9d0 (.put 16 (fun r => r 14%2^51)),
  row 0x9240c9f1 (.put 17 (fun r => r 15%2^51)),
  row 0x9240c98c (.put 12 (fun r => r 12%2^51)),
  row 0x8b4ace0a (.put 10 (fun r => r 16 + (r 10 >>> 51))),
  row 0x52800270 (.put 16 (fun _ => 19)),
  row 0x8b4ece2e (.put 14 (fun r => r 17 + (r 14 >>> 51))),
  row 0x8b4fcd8c (.put 12 (fun r => r 12 + (r 15 >>> 51))),
  row 0x9bb025a9 (.put 9 (fun r => r 13%half*(r 16%half)+r 9)),
  row 0x91004d2d (.put 13 (fun r => r 9+19)),
  row 0x8b4dcd6d (.put 13 (fun r => r 11 + (r 13 >>> 51))),
  row 0x8b4dcd4d (.put 13 (fun r => r 10 + (r 13 >>> 51))),
  row 0x8b4dcdcd (.put 13 (fun r => r 14 + (r 13 >>> 51))),
  row 0x8b4dcd8d (.put 13 (fun r => r 12 + (r 13 >>> 51))),
  row 0xd373fdad (.put 13 (fun r => bits (r 13) 51 63)),
  row 0x9bb025ad (.put 13 (fun r => r 13%half*(r 16%half)+r 9)),
  row 0x8b4dcd6f (.put 15 (fun r => r 11 + (r 13 >>> 51))),
  row 0x8b4fcd4b (.put 11 (fun r => r 10 + (r 15 >>> 51))),
  row 0x8b4bcdca (.put 10 (fun r => r 14 + (r 11 >>> 51))),
  row 0x8b4acd89 (.put 9 (fun r => r 12 + (r 10 >>> 51)))]

def emitOps : List Row := [
  row 0x3900010d (.byte 13 0),
  row 0xd348fdac (.put 12 (fun r => bits (r 13) 8 63)),
  row 0x3900050c (.byte 12 1),
  row 0xd350fdac (.put 12 (fun r => bits (r 13) 16 63)),
  row 0x3900090c (.byte 12 2),
  row 0xd358fdac (.put 12 (fun r => bits (r 13) 24 63)),
  row 0x39000d0c (.byte 12 3),
  row 0xd360fdac (.put 12 (fun r => bits (r 13) 32 63)),
  row 0x3900110c (.byte 12 4),
  row 0xd368fdac (.put 12 (fun r => bits (r 13) 40 63)),
  row 0x3900150c (.byte 12 5),
  row 0xd370fdac (.put 12 (fun r => bits (r 13) 48 63)),
  row 0x331d71ec (.put 12 (fun r => (r 12%8 + 8*r 15)%half)),
  row 0x3900190c (.byte 12 6),
  row 0xd345fdec (.put 12 (fun r => bits (r 15) 5 63)),
  row 0x39001d0c (.byte 12 7),
  row 0xd34dfdec (.put 12 (fun r => bits (r 15) 13 63)),
  row 0x3900210c (.byte 12 8),
  row 0xd355fdec (.put 12 (fun r => bits (r 15) 21 63)),
  row 0x3900250c (.byte 12 9),
  row 0xd35dfdec (.put 12 (fun r => bits (r 15) 29 63)),
  row 0x3900290c (.byte 12 10),
  row 0xd365fdec (.put 12 (fun r => bits (r 15) 37 63)),
  row 0x39002d0c (.byte 12 11),
  row 0xd36dc9ec (.put 12 (fun r => bits (r 15) 45 50)),
  row 0x2a0b198c (.put 12 (fun r => (r 12 ||| (r 11 <<< 6))%half)),
  row 0x3900310c (.byte 12 12),
  row 0xd342fd6c (.put 12 (fun r => bits (r 11) 2 63)),
  row 0x3900350c (.byte 12 13),
  row 0xd34afd6c (.put 12 (fun r => bits (r 11) 10 63)),
  row 0x3900390c (.byte 12 14),
  row 0xd352fd6c (.put 12 (fun r => bits (r 11) 18 63)),
  row 0x39003d0c (.byte 12 15),
  row 0xd35afd6c (.put 12 (fun r => bits (r 11) 26 63)),
  row 0x3900410c (.byte 12 16),
  row 0xd362fd6c (.put 12 (fun r => bits (r 11) 34 63)),
  row 0x3900450c (.byte 12 17),
  row 0xd36afd6c (.put 12 (fun r => bits (r 11) 42 63)),
  row 0x3900490c (.byte 12 18),
  row 0xd372c96b (.put 11 (fun r => bits (r 11) 50 50)),
  row 0x2a0a056b (.put 11 (fun r => (r 11 ||| (r 10 <<< 1))%half)),
  row 0x39004d0b (.byte 11 19),
  row 0xd347fd4b (.put 11 (fun r => bits (r 10) 7 63)),
  row 0x3900510b (.byte 11 20),
  row 0xd34ffd4b (.put 11 (fun r => bits (r 10) 15 63)),
  row 0x3900550b (.byte 11 21),
  row 0xd357fd4b (.put 11 (fun r => bits (r 10) 23 63)),
  row 0x3900590b (.byte 11 22),
  row 0xd35ffd4b (.put 11 (fun r => bits (r 10) 31 63)),
  row 0x39005d0b (.byte 11 23),
  row 0xd367fd4b (.put 11 (fun r => bits (r 10) 39 63)),
  row 0x3900610b (.byte 11 24),
  row 0xd36fc94a (.put 10 (fun r => bits (r 10) 47 50)),
  row 0x2a09114a (.put 10 (fun r => (r 10 ||| (r 9 <<< 4))%half)),
  row 0x3900650a (.byte 10 25),
  row 0xd344fd2a (.put 10 (fun r => bits (r 9) 4 63)),
  row 0x3900690a (.byte 10 26),
  row 0xd34cfd2a (.put 10 (fun r => bits (r 9) 12 63)),
  row 0x39006d0a (.byte 10 27),
  row 0xd354fd2a (.put 10 (fun r => bits (r 9) 20 63)),
  row 0x3900710a (.byte 10 28),
  row 0xd35cfd2a (.put 10 (fun r => bits (r 9) 28 63)),
  row 0x3900750a (.byte 10 29),
  row 0xd364fd2a (.put 10 (fun r => bits (r 9) 36 63)),
  row 0x3900790a (.byte 10 30),
  row 0xd36cc929 (.put 9 (fun r => bits (r 9) 44 50)),
  row 0x39007d09 (.byte 9 31),
  row 0xd65f03c0 (.ret)]

theorem linked : pack = (reduceOps ++ emitOps).map Row.word ∧
    reduceOps.length = 26 ∧ emitOps.length = 68 := ⟨rfl,rfl,rfl⟩

def run (s : State) := block noneLeft packEntry pack s

theorem view (s : State) (h : s.g.size = 32) :
    (run s).g.size = 32 ∧
    project (run s) = emitOps.foldl action (reduceOps.foldl action (project s)) := by
  have eq := through (reduceOps ++ emitOps) s h packEntry 0
  rw [← linked.1,List.foldl_append] at eq
  exact eq

#print axioms linked
#print axioms view
end Fastpq.Security.DeployDalekPack
