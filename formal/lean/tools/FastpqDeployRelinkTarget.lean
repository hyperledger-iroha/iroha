import FastpqDeployRelink
import FastpqDeployDalekMachine

/-! Decode relocations after encoding. BRANCH26 is signed in words and
PAGE21 in pages. The page calculation uses the instruction interpreter's
64-bit sign extension. PAGEOFF12 is scaled only for vector loads. -/
namespace Fastpq.Security.DeployRelink

private theorem whenTrue {p : Prop} [Decidable p] (h : p) {α : Type} {a b : α} :
    (if p then a else b) = a := by simp [h]

private theorem whenFalse {p : Prop} [Decidable p] (h : ¬p) {α : Type} {a b : α} :
    (if p then a else b) = b := by simp [h]

private theorem granted {p : Prop} [Decidable p] {u : Unit}
    (ok : (guard p : Option Unit) = some u) : p := by
  by_cases h : p
  · exact h
  · simp [guard,h] at ok

private theorem digits {x n q r : Nat} (sum : x = r + n*q) (small : r < n) :
    x / n = q ∧ x % n = r := by
  rw [sum, Nat.add_mul_div_left _ _ (by omega), Nat.add_mul_mod_self_left,
    Nat.div_eq_of_lt small, Nat.mod_eq_of_lt small, Nat.zero_add]
  exact ⟨rfl,rfl⟩

/-- A signed displacement modulo twice the positive limit. -/
private theorem signed {p d k : Nat} (lo : p ≤ d+k) (hi : d < p+k) :
    let j := (d + 2*k - p) % (2*k)
    p+j = d + (if j < k then 0 else 2*k) := by
  dsimp only
  by_cases forward : p ≤ d
  · rw [show d + 2*k - p = d-p + 2*k by omega, Nat.add_mod_right,
      Nat.mod_eq_of_lt (by omega),whenTrue (by omega)]
    omega
  · rw [Nat.mod_eq_of_lt (by omega),whenFalse (by omega)]
    omega

private theorem branch {pc dst : Nat} (ap : pc % 4 = 0) (ad : dst % 4 = 0)
    (lo : pc ≤ dst + 2^27) (hi : dst < pc + 2^27) :
    let w := 0x94000000 + ((dst + 2^28 - pc) / 4) % 2^26
    w / 2^26 = 37 ∧ GuardControl.target pc w = dst := by
  have shift := signed (p := pc/4) (d := dst/4) (k := 2^25) (by omega) (by omega)
  let j := (dst/4 + 2*2^25 - pc/4) % (2*2^25)
  change pc/4 + j = dst/4 + (if j < 2^25 then 0 else 2*2^25) at shift
  dsimp only
  rw [show (dst + 2^28 - pc) / 4 = dst/4 + 2*2^25 - pc/4 by omega]
  have fit : j < 2^26 := Nat.mod_lt _ (by decide)
  have ⟨op,imm⟩ := digits (x := 0x94000000 + j) (n := 2^26) (q := 37)
    (by rw [Nat.add_comm]) fit
  change (0x94000000 + j) / 2^26 = 37 ∧ GuardControl.target pc (0x94000000 + j) = dst
  refine ⟨op,?_⟩
  unfold GuardControl.target
  rw [imm]
  dsimp only
  split <;> rename_i h
  · rw [whenTrue h] at shift
    omega
  · rw [whenFalse h] at shift
    omega

theorem branchTarget {pc dst sym w b : Nat} (ok : encode pc dst 0x2d sym w = some b) :
    b / 2^26 = 37 ∧ GuardControl.target pc b = dst := by
  simp only [encode,↓reduceIte,bind,Option.bind_eq_some_iff,pure,Option.some.injEq] at ok
  obtain ⟨_,a,_,_,_,h,rfl⟩ := ok
  obtain ⟨rfl,ad,lo,hi⟩ := granted h
  exact branch (granted a).1 ad lo hi

private def upper (r j : Nat) := 0x90000000 + r + j%4 * 2^29 + j/4 * 32

/-- Recover the destination register, opcode and split displacement. -/
private theorem fields {r j : Nat} (reg : r < 31) (fit : j < 2^21) :
    let w := upper r j
    w / 2^31 = 1 ∧ w / 2^24 % 32 = 16 ∧ w%32 = r ∧
      w / 32 % 2^19 * 4 + w / 2^29 % 4 = j := by
  let tag := 144 + 32*(j % 4)
  have ⟨q5,rd⟩ := digits (x := upper r j) (n := 32) (q := j/4 + 2^19*tag) (r := r)
    (by unfold upper tag; omega) (by omega)
  have ⟨q24,immhi⟩ := digits q5 (by omega)
  have ⟨q29,opc⟩ := digits (x := tag) (n := 32) (q := 4 + j % 4) (r := 16)
    (by unfold tag; omega) (by decide)
  have ⟨_,immlo⟩ := digits (x := 4 + j % 4) (n := 4) (q := 1) (r := j % 4)
    (by omega) (by omega)
  rw [Nat.div_div_eq_div_mul] at q24
  change upper r j / 2^24 = tag at q24
  refine ⟨by unfold upper; omega, by rw [q24,opc], rd, ?_⟩
  rw [immhi, show upper r j / 2^29 = upper r j / 2^24 / 32 from
    (Nat.div_div_eq_div_mul (upper r j) (2^24) 32).symm, q24, q29, immlo]
  omega

private theorem pageValue {pc dst j : Nat} (fit : dst < 2^64)
    (bound : pc/4096 + j = dst/4096 + (if j < 2^20 then 0 else 2^21)) :
    (pc/4096*4096 + DeployDalekMachine.sext j 21 * 4096) % DeployDalekMachine.size =
      dst/4096*4096 := by
  have small : dst/4096*4096 < 2^64 := by omega
  unfold DeployDalekMachine.sext DeployDalekMachine.size
  rw [← Nat.add_mul]
  split <;> rename_i h
  · rw [whenTrue h,Nat.add_zero] at bound
    rw [bound,Nat.mod_eq_of_lt small]
  · rw [whenFalse h] at bound
    have total : pc/4096 + (j + 2^64 - 2^21) = dst/4096 + 2^64 := by omega
    rw [total,Nat.add_mul,Nat.add_mul_mod_self_left,Nat.mod_eq_of_lt small]

def baseReg (sym : Nat) := if 16 ≤ sym ∧ sym ≤ 19 then 8 else if sym = 20 then 3 else 14

theorem pageTarget {pc dst sym w hi : Nat} (ok : encode pc dst 0x3d sym w = some hi) :
    hi / 2^31 = 1 ∧ hi / 2^24 % 32 = 16 ∧ hi % 32 = baseReg sym ∧
      DeployDalekMachine.page pc hi = dst/4096*4096 := by
  simp only [encode,show (0x3d:Nat) ≠ 0x2d by decide,↓reduceIte,bind,pure] at ok
  try simp only [Option.bind_some] at ok
  simp only [Option.bind_eq_some_iff,Option.some.injEq] at ok
  obtain ⟨_,a,_,_,_,origin,_,range,rfl⟩ := ok
  have e : w = 0x90000000 + baseReg sym := granted origin
  rw [e]
  let j := (dst/4096 + 2^21 - pc/4096) % 2^21
  have reg : baseReg sym < 31 := by
    unfold baseReg
    split
    · decide
    · split <;> decide
  have ⟨op,code,rd,imm⟩ := fields (j := j) reg (Nat.mod_lt _ (by decide))
  refine ⟨op,code,rd,?_⟩
  change DeployDalekMachine.page pc (upper (baseReg sym) j) = _
  unfold DeployDalekMachine.page
  rw [Nat.shiftRight_eq_div_pow,Nat.shiftRight_eq_div_pow,show 2^5 = (32:Nat) by decide,imm]
  obtain ⟨lo,h⟩ := granted range
  exact pageValue (granted a).2.2 (signed (k := 2^20) lo h)

private theorem lowerFields {rn rt op imm : Nat} (n : rn < 32) (t : rt < 32) (i : imm < 4096) :
    let lo := (op * 2^22 + 32*rn + rt) + imm * 1024
    lo / 2^22 = op ∧ lo / 32 % 32 = rn ∧ lo % 32 = rt ∧ lo / 1024 % 4096 = imm := by
  let w := (op * 2^22 + 32*rn + rt) + imm * 1024
  have ⟨q5,rd⟩ := digits (x := w) (n := 32) (q := rn + 32*(imm + 4096*op)) (r := rt)
    (by unfold w; omega) t
  have ⟨q10,base⟩ := digits q5 n
  have ⟨q22,off⟩ := digits q10 i
  rw [Nat.div_div_eq_div_mul] at q10 off q22
  rw [Nat.div_div_eq_div_mul] at q22
  exact ⟨q22,base,rd,off⟩

def offset (lo : Nat) := lo / 1024 % 4096 * (if lo / 2^22 = 0xf7 then 16 else 1)

def useFields (lo : Nat) : Prop :=
  (lo / 2^22 = 0xf7 ∧ lo % 32 < 2) ∨ (lo / 2^22 = 0x244 ∧ lo % 32 = lo / 32 % 32)

theorem offsetTarget {pc dst sym w lo : Nat} (ok : encode pc dst 0x4c sym w = some lo) :
    useFields lo ∧ lo / 32 % 32 = baseReg sym ∧ offset lo = dst % 4096 := by
  simp only [encode,show (0x4c:Nat) ≠ 0x2d by decide,show (0x4c:Nat) ≠ 0x3d by decide,
    ↓reduceIte,bind,pure] at ok
  try simp only [Option.bind_some] at ok
  simp only [Option.bind_eq_some_iff] at ok
  obtain ⟨_,_,_,_,_,_,e⟩ := ok
  by_cases vector : 16 ≤ sym ∧ sym ≤ 19
  · rw [whenTrue vector] at e
    simp only [Option.bind_eq_some_iff,Option.some.injEq] at e
    obtain ⟨_,check,rfl⟩ := e
    obtain ⟨rfl,aligned⟩ := granted check
    have small : sym % 2 < 2 := Nat.mod_lt _ (by decide)
    have fit : (dst % 4096) / 16 < 4096 := by omega
    have ⟨op,rn,rt,imm⟩ := lowerFields (rn := 8) (rt := sym % 2) (op := 0xf7)
      (by decide) (by omega) fit
    refine ⟨.inl ⟨op,Nat.lt_of_le_of_lt (Nat.le_of_eq rt) small⟩,?_,?_⟩
    · rw [baseReg,whenTrue vector]
      exact rn
    · unfold offset
      rw [op,imm,whenTrue rfl]
      omega
  · rw [whenFalse vector] at e
    simp only [Option.bind_eq_some_iff,Option.some.injEq] at e
    obtain ⟨_,check,rfl⟩ := e
    let reg := baseReg sym
    have old : w = 0x244 * 2^22 + 32*reg + reg := by
      rw [granted check]
      unfold reg baseReg
      rw [whenFalse vector]
      split <;> rfl
    have bound : reg < 32 := by
      unfold reg baseReg
      rw [whenFalse vector]
      split <;> decide
    have fit : dst % 4096 < 4096 := Nat.mod_lt _ (by decide)
    have ⟨op,rn,rt,imm⟩ := lowerFields (op := 0x244) bound bound fit
    rw [old]
    refine ⟨.inr ⟨op,rt.trans rn.symm⟩,rn,?_⟩
    rw [offset,op,imm,whenFalse (by decide),Nat.mul_one]

def effective (pc hi lo : Nat) := DeployDalekMachine.page pc hi + offset lo

theorem pairTarget {pc pc₂ dst sym w v hi lo : Nat}
    (p : encode pc dst 0x3d sym w = some hi) (q : encode pc₂ dst 0x4c sym v = some lo) :
    effective pc hi lo = dst := by
  rw [effective,(pageTarget p).2.2.2,(offsetTarget q).2.2,Nat.mul_comm]
  exact Nat.div_add_mod dst 4096

#print axioms branchTarget
#print axioms pageTarget
#print axioms offsetTarget
#print axioms pairTarget
end Fastpq.Security.DeployRelink
