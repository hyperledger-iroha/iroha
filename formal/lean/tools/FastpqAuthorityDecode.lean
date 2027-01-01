import FastpqAuthorityDecodeResult

/-! Fetch the selected return blocks in execution order. Only the zero
comparison branch reaches the helper's successful descriptor result. -/
namespace Fastpq.Security.AuthorityNative.Decode
open GuardSave (CPU)
open WideStack (Stack)
open DeployConsumer (Image)
open DeployFile (instructions)
set_option maxRecDepth 21000
set_option maxHeartbeats 930000

private theorem skipped {c : Prop} [Decidable c] (hc : ¬c) {α : Type} {x y : α} :
    (if c then x else y) = y := by simp [hc]

variable {disk : Stack} {s h : Nat} {a : CPU}

private theorem tested (ok : check disk = true) (img : Image disk a.mem h s)
    (pc : a.pc = s+0x109e31148) :
    block s 1 a = some {a with pc := if (a.reg 0).toUInt32 = 0 then s+0x109e311f8
      else s+0x109e3114c} := by
  have rd : instructions a.mem s a.pc 1 = some gate := by rw [pc];exact (fetched ok img).test
  rw [folded rd decoded.2.1]
  change some {a with pc := a.pc + (if (a.reg 0).toUInt32 = 0 then 176 else 4)} = _
  rw [pc,Nat.add_assoc]
  split <;> rfl

private theorem stop {b : CPU} (go : block s 1 a = some b)
    (next : b.pc ≠ s+0x109e311f8) : resume s a = some b := by
  simp only [resume,go,Option.bind_eq_bind,Option.bind_some,next,↓reduceIte]

private theorem proceed {b c d : CPU} (go : block s 1 a = some b)
    (next : b.pc = s+0x109e311f8) (write : block s 4 b = some c)
    (finish : block s 6 c = some d) : resume s a = some d := by
  simp only [resume,go,Option.bind_eq_bind,Option.bind_some,next,↓reduceIte,write,finish]

theorem refused (ok : check disk = true) (img : Image disk a.mem h s)
    (pc : a.pc = s+0x109e31148) (miss : (a.reg 0).toUInt32 ≠ 0) :
    ∃ b, resume s a = some b ∧ b.pc = s+0x109e3114c ∧ b.sp = a.sp ∧ b.reg = a.reg ∧
      b.mem = a.mem := by
  refine ⟨{a with pc := s+0x109e3114c},?_,rfl,rfl,rfl,rfl⟩
  have skip : s+0x109e3114c ≠ s+0x109e311f8 := by omega
  have go := tested ok img pc
  rw [skipped miss] at go
  exact stop go skip

theorem returned (ok : check disk = true) (img : Image disk a.mem h s)
    (pc : a.pc = s+0x109e31148) (fits : a.sp+592 < 2^64)
    (away : a.sp+592 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ a.sp)
    (dst : a.reg 19 = (a.sp+256).toUInt64) (hit : (a.reg 0).toUInt32 = 0) :
    ∃ b, resume s a = some b ∧ Returned a b := by
  have dest : (a.reg 19).toNat = a.sp+256 := by rw [dst,GuardPowerBytes.repr (by omega)]
  have same (i : Nat) (lo : s+0x100000000 ≤ i) (hi : i < s+0x118d08000) :
      record a i = a.mem i := record_out a i (by omega)
  have img' : Image disk (record a) h s :=
    ⟨img.accepted,img.layout,img.text.afterReturn same⟩
  have store := folded (a:={a with pc := s+0x109e311f8}) (fetched ok img).store decoded.2.2.1
  have ret := folded (a:=passed s a) (fetched ok img').epilogue decoded.2.2.2
  have go := tested ok img pc
  rw [DeployStrictExit.selected hit] at go
  rw [publish s a dest] at store
  rw [closing] at ret
  exact ⟨_,proceed go rfl store ret,posted s a⟩

#print axioms refused
#print axioms returned
end Fastpq.Security.AuthorityNative.Decode
