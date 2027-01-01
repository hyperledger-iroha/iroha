import FastpqCarriedScanRun

/-! Characterize the return registers for every length and contents.
No byte is read on the length mismatch branch. -/
namespace Fastpq.Security.CarriedNative.Scan
open WideStack (Stack get)
open DeployConsumer (Image)
open GuardSave (CPU set)
set_option maxRecDepth 24000
set_option maxHeartbeats 1150000

def Valid (a : CPU) :=
  a.reg 2 = 32 ∧ ∃ b ∈ get a.mem (a.reg 19).toNat 32, b ≠ 0

theorem parts (a : CPU) :
    Valid a ↔ a.reg 2 = 32 ∧ (Hit (byte a) 0 31 ∨ byte a 31 ≠ 0) := by
  unfold Valid WideStack.get
  apply and_congr_right
  intro _
  constructor
  · rintro ⟨v,m,h⟩
    obtain ⟨i,lt,rfl⟩ := List.mem_map.mp m
    have := List.mem_range.mp lt
    by_cases e : i = 31
    · subst i;exact .inr h
    · exact .inl ⟨i,Nat.zero_le i,by omega,h⟩
  · rintro (⟨i,_,lt,h⟩|h)
    · exact ⟨_,List.mem_map.mpr ⟨i,List.mem_range.mpr (by omega),rfl⟩,h⟩
    · exact ⟨_,List.mem_map.mpr ⟨31,List.mem_range.mpr (by decide),rfl⟩,h⟩

structure Returned (s : Nat) (a b : CPU) : Prop where
  pc : b.pc = s+0x107d7ed40
  sp : b.sp = a.sp
  mem : b.mem = a.mem
  regs : ∀ i, 19 ≤ i → i ≤ 30 → b.reg i = a.reg i
  x1 : b.reg 1 = 38
  success : b.reg 0 = 0 ↔ Valid a
  failure : ¬Valid a → b.reg 0 = error s

structure Preserved (a b : CPU) : Prop where
  sp : b.sp = a.sp
  mem : b.mem = a.mem
  regs : ∀ i, 19 ≤ i → i ≤ 30 → b.reg i = a.reg i

private theorem finish {s : Nat} {a b : CPU} {x : UInt64} (fit : s+0x118d08000 ≤ 2^64)
    (keep : Preserved a b) (r : (Valid a → x = 0) ∧ (¬Valid a → x = error s)) :
    Returned s a (doneAt s b x) := by
  refine ⟨rfl,keep.sp,keep.mem,?_,rfl,?_,r.2⟩
  · intro i l u
    simpa only [doneAt,GuardSave.set,show i ≠ 0 by omega,show i ≠ 1 by omega,↓reduceIte]
      using keep.regs i l u
  · change x = 0 ↔ Valid a
    refine ⟨fun z => ?_,r.1⟩
    apply Classical.byContradiction
    intro n
    have eq := congrArg UInt64.toNat (z.symm.trans (r.2 n))
    unfold error at eq
    rw [GuardPowerBytes.repr (by omega)] at eq
    change 0 = _ at eq
    omega

open Classical in
theorem scanning {a : CPU} {s : Nat} (code : Code a.mem s) :
    ∃ c, scan s (beginAt s a 0x107d7ea80) = some c ∧ Preserved a c ∧
      c.reg 0 = error s ∧ byte c 31 = byte a 31 ∧
      c.pc = if Hit (byte a) 0 31 then s+0x107d7eb78 else s+0x107d7ed50 := by
  let b := beginAt s a 0x107d7ea80
  have fetch : DeployFile.instructions b.mem s b.pc 62 = some chain := code.bytes
  have walkpc : (walk (byte b) b.pc (b.reg 8).toUInt8 pattern).1 =
      if Hit (byte a) 0 31 then s+0x107d7eb78 else s+0x107d7ed50 := by
    have same : byte b = byte a := rfl
    rw [same]
    exact walked (byte a) s 0 30 (b.reg 8).toUInt8 rfl
  change ∃ c, scan s b = some c ∧ _
  unfold scan
  rw [fetch]
  simp only [Option.bind_eq_bind,Option.bind_some,decoded]
  generalize walk (byte b) b.pc (b.reg 8).toUInt8 pattern = r at *
  refine ⟨_,rfl,⟨rfl,rfl,?_⟩,rfl,rfl,walkpc⟩
  intro i l _
  simp only [b,beginAt,GuardSave.set,show i ≠ 8 by omega,show i ≠ 0 by omega,↓reduceIte]

private theorem lengthOK {a b c : CPU} {s : Nat}
    (head : block s 4 a = some b) (pc : b.pc = s+0x107d7ea80) (next : scan s b = some c) :
    run s a = if c.pc = s+0x107d7eb78 then block s 3 c else block s 5 c := by
  have ne : b.pc ≠ s+0x107d7eb84 := by omega
  simp only [run,head,Option.bind_eq_bind,Option.bind_some,ne,↓reduceIte,next]

private theorem lengthBad {a b c : CPU} {s : Nat}
    (head : block s 4 a = some b) (pc : b.pc = s+0x107d7eb84) (stop : block s 2 b = some c) :
    run s a = some c := by
  simp only [run,head,Option.bind_eq_bind,Option.bind_some,pc,↓reduceIte,stop]

open Classical in
private theorem onBytes {s : Nat} {a c : CPU} (fit : s+0x118d08000 ≤ 2^64) (len : a.reg 2 = 32)
    (cc : Code c.mem s) (keep : Preserved a c) (x0 : c.reg 0 = error s) (eq : byte c 31 = byte a 31)
    (target : c.pc = if Hit (byte a) 0 31 then s+0x107d7eb78 else s+0x107d7ed50)
    (path : run s a = if c.pc = s+0x107d7eb78 then block s 3 c else block s 5 c) :
    ∃ b, run s a = some b ∧ Returned s a b := by
    by_cases found : Hit (byte a) 0 31
    · have pc : c.pc = s+0x107d7eb78 := by simpa [found] using target
      have valid := (parts a).mpr ⟨len,.inl found⟩
      refine ⟨doneAt s c 0,?_,finish fit keep ⟨fun _ => rfl,fun n => (n valid).elim⟩⟩
      simpa only [path,pc,↓reduceIte] using early (a:=c) cc pc
    · have pc : c.pc = s+0x107d7ed50 := by simpa [found] using target
      have ne : c.pc ≠ s+0x107d7eb78 := by omega
      have preserved : Preserved a (loaded c) := by
        refine ⟨keep.sp,keep.mem,?_⟩
        intro i l u
        simpa only [loaded,GuardSave.set,show i ≠ 8 by omega,↓reduceIte] using keep.regs i l u
      refine ⟨_,?_,finish (x:=if byte c 31 = 0 then error s else 0) fit preserved ?_⟩
      · simpa only [path,ne,↓reduceIte] using finalByte (a:=c) cc pc x0
      · by_cases z : byte a 31 = 0 <;> simp [parts,len,found,eq,z]

open Classical in
theorem executed {disk : Stack} {s h : Nat} {a : CPU} (ok : check disk = true)
    (img : Image disk a.mem h s) (pos : a.pc = s+0x107d7ea70)
    (_fits : a.reg 2 = 32 → (a.reg 19).toNat+32 ≤ 2^64) :
    ∃ b, run s a = some b ∧ Returned s a b := by
  have code := fetched ok img
  have page : s%4096 = 0 := by have := img.layout.page;omega
  have fit : s+0x118d08000 ≤ 2^64 := img.layout.fits
  have start := initial code page pos
  by_cases len : a.reg 2 = 32
  · obtain ⟨c,read,keep,x0,eq,target⟩ := scanning code
    have cc : Code c.mem s := keep.mem.symm ▸ code
    have first : block s 4 a = some (beginAt s a 0x107d7ea80) := by simpa [len] using start
    exact onBytes fit len cc keep x0 eq target (lengthOK first rfl read)
  · let c := beginAt s a 0x107d7eb84
    have first : block s 4 a = some c := by simpa [len] using start
    have pc : c.pc = s+0x107d7eb84 := rfl
    have keep : Preserved a c := by
      refine ⟨rfl,rfl,?_⟩
      intro i l _
      simp only [c,beginAt,GuardSave.set,show i ≠ 0 by omega,↓reduceIte]
    refine ⟨doneAt s c (error s),?_,finish fit keep ⟨fun v => (len v.1).elim,fun _ => rfl⟩⟩
    exact lengthBad first pc (wrong (a:=c) code pc rfl)

#print axioms parts
#print axioms scanning
#print axioms executed
end Fastpq.Security.CarriedNative.Scan
