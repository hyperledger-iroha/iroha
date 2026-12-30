import FastpqDeployStrictExit

/-! Direct jumps to the two exit sites. Branch conditions are evaluated
on the incoming registers. B.EQ consumes the incoming Z flag, which is
not part of GuardSave.CPU. The producer of this flag is external here. -/
namespace Fastpq.Security.DeployStrictExit
open WideStack (Stack)
open GuardSave (Bank CPU set)
open DeployWords (strict strictEntry)
set_option maxRecDepth 16384
set_option maxHeartbeats 750000

/-- Classify direct non-link B, B.cond, compare-and-branch and
test-and-branch encodings, including negative displacements. -/
def direct (w : Nat) : Bool :=
  w / 2^26 == 5 || w / 2^24 == 0x54 || w / 2^25 % 64 == 26 || w / 2^25 % 64 == 27

theorem allSites : (strict.zipIdx.filter (fun p => direct p.1)).map Prod.snd =
    [10,103,119,162,186,491] := by decide +kernel

inductive Test where
  | eq
  | cbzW (i : Nat)
  | cbzX (i : Nat)
  | tbz (i b : Nat)
  | always
  deriving DecidableEq, Repr

/-- Positive immediate forms used by the six deployed instructions.
Only TBZ bit positions below 32 are needed. Offsets are measured in words. -/
def decode (w : Nat) : Option (Test × Nat) :=
  let d := w/32%2^19
  let i := w%32
  if w/2^25 = 0x14000000/2^25 then some (.always,w%2^25)
  else if w/2^23 = 0x54000000/2^23 ∧ i = 0 then some (.eq,d)
  else if w/2^23 = 0x34000000/2^23 ∧ i < 31 then some (.cbzW i,d)
  else if w/2^23 = 0xb4000000/2^23 ∧ i < 31 then some (.cbzX i,d)
  else if w/2^24 = 0x36 ∧ i < 31 ∧ w/32%2^14 < 2^13 then
    some (.tbz i (w/2^19%32),w/32%2^14)
  else none

def holds (z : Bool) (r : Bank) : Test → Bool
  | .eq => z
  | .cbzW i => (r i).toNat % 2^32 == 0
  | .cbzX i => r i == 0
  | .tbz i b => (r i).toNat / 2^b % 2 == 0
  | .always => true

inductive Site where
  | w10 | w103 | w119 | w162 | w186 | w491
  deriving DecidableEq, Repr

def index : Site → Nat
  | .w10 => 10 | .w103 => 103 | .w119 => 119
  | .w162 => 162 | .w186 => 186 | .w491 => 491

def test : Site → Test
  | .w10 => .cbzW 0
  | .w103 | .w119 => .eq
  | .w162 => .cbzX 8
  | .w186 => .tbz 8 0
  | .w491 => .always

def clear : Site → Bool
  | .w10 | .w491 => false
  | _ => true

def target (k : Site) := if clear k then 492 else 493

theorem edges (k : Site) : strict[index k]?.bind decode = some (test k,target k-index k) := by
  cases k <;> rfl

def branch (k : Site) (slide : Nat) (z : Bool) (t : CPU) : Option CPU :=
  if t.pc = slide+strictEntry+4*index k then
    (strict[index k]?.bind decode).map fun arg =>
      {t with pc := t.pc+4*(if holds z t.reg arg.1 then arg.2 else 1)}
  else none

theorem taken (k : Site) (slide : Nat) (z : Bool) (t : CPU)
    (atSite : t.pc = slide+strictEntry+4*index k) (h : holds z t.reg (test k) = true) :
    branch k slide z t = some {t with pc := slide+strictEntry+4*target k} := by
  rw [branch,selected atSite,edges]
  simp only [Option.map_some, h, ↓reduceIte, atSite]
  cases k <;> rfl

theorem fallthrough (k : Site) (slide : Nat) (z : Bool) (t : CPU)
    (atSite : t.pc = slide+strictEntry+4*index k) (h : holds z t.reg (test k) = false) :
    branch k slide z t = some {t with pc := t.pc+4} := by
  rw [branch,selected atSite,edges]
  simp only [Option.map_some,h,Bool.false_eq_true,↓reduceIte,Nat.mul_one]

/-- Execute the branch and, when the destination is word 492 or 493,
run the corresponding suffix. A fall-through state remains available
directly from branch. -/
def finish (k : Site) (slide : Nat) (z : Bool) (t : CPU) : Option CPU :=
  (branch k slide z t).bind fun u =>
    if u.pc = slide+strictEntry+4*492 then refuse slide u else run slide u

def result (k : Site) (last : Bank) : Bank :=
  if clear k then set last 0 0 else last

private theorem runAt (s : Stack) (r : Bank) (slide : Nat) (t : CPU)
    (saved : Intact s t.sp r t.mem) :
    run slide {t with pc := slide+strictEntry+4*493} =
      some ⟨t.sp+816,(r 30).toNat,reload t.reg r,t.mem⟩ :=
  exit s r slide {t with pc := slide+strictEntry+4*493} rfl saved

private theorem refuseAt (s : Stack) (r : Bank) (slide : Nat) (t : CPU)
    (saved : Intact s t.sp r t.mem) :
    refuse slide {t with pc := slide+strictEntry+4*492} =
      some ⟨t.sp+816,(r 30).toNat,reload (set t.reg 0 0) r,t.mem⟩ :=
  refused s r slide {t with pc := slide+strictEntry+4*492} rfl saved

theorem returned (s : Stack) (r : Bank) (k : Site) (slide : Nat) (z : Bool) (t : CPU)
    (atSite : t.pc = slide+strictEntry+4*index k) (h : holds z t.reg (test k) = true)
    (saved : Intact s t.sp r t.mem) :
    finish k slide z t = some ⟨t.sp+816,(r 30).toNat,reload (result k t.reg) r,t.mem⟩ := by
  rw [finish,taken k slide z t atSite h,Option.bind_some]
  have ne : slide+strictEntry+4*493 ≠ slide+strictEntry+4*492 := by omega
  cases ck : clear k <;>
    simp only [target,result,ck,Bool.false_eq_true,↓reduceIte,ne,
      runAt s r slide t saved,refuseAt s r slide t saved]

/-- CBZ W0 tests only bits 0–31 and leaves the high half untouched.
Each other early refusal goes through MOVZ W0, #0 at word 492. -/
theorem declined (k : Site) (z : Bool) (last r : Bank) (early : k ≠ .w491)
    (h : holds z last (test k) = true) :
    (reload (result k last) r 0).toNat % 2^32 = 0 := by
  rw [(restored _ _).1]
  cases k with
  | w10 =>
    change (last 0).toNat % 2^32 = 0
    simpa only [test,holds,beq_iff_eq] using h
  | w491 => contradiction
  | _ => rfl

#print axioms allSites
#print axioms edges
#print axioms taken
#print axioms fallthrough
#print axioms runAt
#print axioms refuseAt
#print axioms returned
#print axioms declined
end Fastpq.Security.DeployStrictExit
