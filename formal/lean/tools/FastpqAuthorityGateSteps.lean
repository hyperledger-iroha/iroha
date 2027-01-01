import FastpqAuthorityGateCode

/-! Calculate the five successors from the memory and registers live on
the parser return. No relation between the decoded key and the requested
bytes is used here. -/
namespace Fastpq.Security.AuthorityNative.Gate
open GuardSave (CPU set)
open DeployFlow.Digest (load)
open DeployFile (instructions)
set_option maxHeartbeats 940000
set_option maxRecDepth 24000

def codeWord (a : CPU) := load a.mem (a.sp+8)
def pointer (a : CPU) := load a.mem (a.sp+16)
def length (a : CPU) := load a.mem (a.sp+24)
def kind (a : CPU) := a.mem (pointer a).toNat

def first (a : CPU) (p : Nat) : CPU :=
  {a with pc := p,reg := set a.reg 8 (codeWord a)}
def second (a : CPU) (p : Nat) : CPU :=
  let v := first a 0
  {v with pc := p,reg := set (set v.reg 21 (pointer a)) 24 (length a)}
def third (a : CPU) (p : Nat) : CPU :=
  let v := second a 0
  {v with pc := p,reg := set v.reg 8 (kind a).toUInt64}
def fourth (a : CPU) (p : Nat) : CPU :=
  let v := third a 0
  {v with pc := p,reg := set v.reg 9 (length a-1)}
def final (a : CPU) (s : Nat) : CPU :=
  let v := fourth a 0
  let r := set (set (set v.reg 0 (pointer a+1)) 1 (a.reg 23)) 2 (a.reg 22)
  {v with pc := s+0x10f820a48,reg := set r 30 (s+0x109e31148).toUInt64}

variable {a : CPU} {s : Nat}

private theorem fold {n : Nat} {ws : List Nat} {ops : List Op}
    (h : instructions a.mem s a.pc n = some ws) (d : ws.mapM decode = some ops) :
    block s n a = some (ops.foldl step ⟨a,false⟩).cpu := by
  simp only [block,h,d,Option.bind_eq_bind,Option.bind_some,Option.pure_def]

theorem code_iff (x : UInt64) : x+2 = 0 ↔ x = 0xfffffffffffffffe := by
  constructor
  · intro eq
    have e := congrArg UInt64.toNat eq
    rw [UInt64.toNat_add] at e
    change (x.toNat+2)%2^64 = 0 at e
    have := x.toNat_lt
    apply UInt64.toNat_inj.mp
    change x.toNat = 0xfffffffffffffffe
    omega
  · rintro rfl
    rfl

private theorem at_reg (r : GuardSave.Bank) (i : Nat) (v : UInt64) : set r i v i = v := by
  simp [GuardSave.set]

private theorem plus (v : Local) :
    ([Op.cmn 8 2,.bne 152].foldl step v).cpu =
      {v.cpu with pc := v.cpu.pc+4+(if v.cpu.reg 8 = 0xfffffffffffffffe then 4 else 152)} := by
  change {v.cpu with pc := v.cpu.pc+4+(if decide (v.cpu.reg 8+2 = 0) then 4 else 152)} = _
  simp only [decide_eq_true_eq,code_iff]

theorem status_eq (h : Code a.mem s) (pc : a.pc = s+0x109e31108) :
    block s 3 a = some (first a (if codeWord a = 0xfffffffffffffffe
      then s+0x109e31114 else s+0x109e311a8)) := by
  have rd : instructions a.mem s a.pc 3 = some status := by rw [pc];exact h.one
  rw [fold rd decoded.1]
  rw [List.foldl_cons,plus]
  change some (first a (a.pc+4+4+(if codeWord a = 0xfffffffffffffffe then 4 else 152))) = _
  apply congrArg (fun n => some (first a n))
  split <;> omega

theorem pair_eq (a : CPU) (h : Code a.mem s) :
    block s 2 (first a (s+0x109e31114)) = some (second a
      (if length a = 0 then s+0x109e3114c else s+0x109e3111c)) := by
  have rd : instructions (first a (s+0x109e31114)).mem s (first a (s+0x109e31114)).pc 2 =
      some pair := h.two
  rw [fold rd decoded.2.1]
  change some (second a (s+0x109e31114+4+(if length a = 0 then 52 else 4))) = _
  apply congrArg (fun n => some (second a n))
  split <;> omega

theorem kind_eq (a : CPU) (h : Code a.mem s) :
    block s 3 (second a (s+0x109e3111c)) = some (third a
      (if 13 ≤ (kind a).toNat then s+0x109e3114c else s+0x109e31128)) := by
  have rd : instructions (second a (s+0x109e3111c)).mem s (second a (s+0x109e3111c)).pc 3 =
      some tag := h.three
  rw [fold rd decoded.2.2.1]
  simp only [List.foldl_cons,List.foldl_nil,step,at_reg,Nat.add_zero]
  change some (third a (s+0x109e3111c+4+4+
    (if decide (13 ≤ (kind a).toUInt64.toUInt32.toNat) then 40 else 4))) = _
  have narrow (x : UInt8) : x.toUInt64.toUInt32.toNat = x.toNat := by simp
  rw [narrow]
  simp only [decide_eq_true_eq]
  apply congrArg (fun n => some (third a n))
  split <;> omega

private theorem client (b : UInt8) (n : UInt64) (x y : UInt64) (alg : x = 0) (size : y = 32) :
    (decide (b.toUInt64.toUInt32 = x.toUInt8.toUInt32) && decide (n-1 = y)) = true ↔
       b = 0 ∧ n = 33 := by
  subst x y
  have first : b.toUInt64.toUInt32 = (0 : UInt64).toUInt8.toUInt32 ↔ b = 0 := by
    rw [← UInt32.toNat_inj]
    simp
    change b.toNat = (0 : UInt8).toNat ↔ _
    exact UInt8.toNat_inj
  have second : n-1 = 32 ↔ n = 33 := by
    constructor
    · intro v
      have w := congrArg (fun x : UInt64 => x+1) v
      simpa using w
    · rintro rfl
      rfl
  simp only [Bool.and_eq_true,decide_eq_true_eq,first,second]

theorem valid_eq (a : CPU) (h : Code a.mem s) (alg : a.reg 20 = 0) (size : a.reg 22 = 32) :
    block s 4 (third a (s+0x109e31128)) = some (fourth a
      (if kind a = 0 ∧ length a = 33 then s+0x109e31138 else s+0x109e3114c)) := by
  have rd : instructions (third a (s+0x109e31128)).mem s (third a (s+0x109e31128)).pc 4 =
      some valid := h.four
  rw [fold rd decoded.2.2.2.1]
  change some (fourth a (s+0x109e31128+4+4+4+
    (if (decide ((kind a).toUInt64.toUInt32 = (a.reg 20).toUInt8.toUInt32) &&
      decide (length a-1 = a.reg 22)) then 4 else 24))) = _
  simp only [client _ _ _ _ alg size]
  apply congrArg (fun n => some (fourth a n))
  split <;> omega

theorem call_eq (a : CPU) (h : Code a.mem s) :
    block s 4 (fourth a (s+0x109e31138)) = some (final a s) := by
  have rd : instructions (fourth a (s+0x109e31138)).mem s (fourth a (s+0x109e31138)).pc 4 =
      some call := h.five
  rw [fold rd decoded.2.2.2.2]
  simp only [List.foldl_cons,List.foldl_nil,step,GuardSave.step]
  change some { final a s with
      pc := s+0x109e31138+4+4+4+0x59ef904,
      reg := set (set (set (set (fourth a 0).reg 0 (pointer a+1)) 1 (a.reg 23)) 2
        (a.reg 22)) 30 (s+0x109e31138+4+4+4+4).toUInt64 } = _
  simp only [Nat.add_assoc,
    show 0x109e31138+(4+(4+(4+0x59ef904))) = 0x10f820a48 by decide,
    show 0x109e31138+(4+(4+(4+4))) = 0x109e31148 by decide]
  rfl

#print axioms code_iff
#print axioms status_eq
#print axioms pair_eq
#print axioms kind_eq
#print axioms valid_eq
#print axioms call_eq
end Fastpq.Security.AuthorityNative.Gate
