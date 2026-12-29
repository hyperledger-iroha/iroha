import FastpqGuardControl

/-! Check the captured key-check image before interpreting it. Missing
or changed instructions, unreadable constants and denied code fetches
fail the image check. This is an integrity check in the proof harness. -/
namespace Fastpq.Security.GuardImage
open GuardText
open GuardLink (Mapped literal)
open ContextLink (words)
open IteratorMapping (Process)
open ScalarLink (Valid)
set_option maxRecDepth 16384
set_option maxHeartbeats 1500000

variable {m : Process} {slide : Nat}

def code (m : Process) (slide : Nat) :=
  (words m (slide+fromBytesEntry) 59 == some fromBytes) &&
  (words m (slide+pow58Entry) 130 == some pow58) &&
  (words m (slide+squareNEntry) 97 == some squareN) &&
  (words m (slide+toBytesEntry) 105 == some toBytes) &&
  (words m (slide+productEntry) 130 == some product) &&
  (words m (slide+validateEntry) 68 == some validate) &&
  (words m (slide+preimageEntry) 169 == some preimage) &&
  (words m (slide+strictEntry) 370 == some strict) &&
  (words m (slide+canonicalEntry) 77 == some canonical) &&
  (words m (slide+rootEntry) 108 == some root)

theorem code_iff : code m slide = true ↔ GuardLink.Code m slide := by
  simp only [code,Bool.and_eq_true,beq_iff_eq]
  constructor
  · rintro ⟨⟨⟨⟨⟨⟨⟨⟨⟨x0,x1⟩,x2⟩,x3⟩,x4⟩,x5⟩,x6⟩,x7⟩,x8⟩,x9⟩
    exact ⟨x0,x1,x2,x3,x4,x5,x6,x7,x8,x9⟩
  · intro ok
    exact ⟨⟨⟨⟨⟨⟨⟨⟨⟨ok.fromBytesRead,ok.pow58Read⟩,ok.squareNRead⟩,ok.toBytesRead⟩,ok.productRead⟩,ok.validateRead⟩,ok.preimageRead⟩,ok.strictRead⟩,ok.canonicalRead⟩,ok.rootRead⟩

def literals (m : Process) (slide : Nat) :=
  (literal m (slide+oneEntry) 16 == some (one.map UInt8.toNat)) &&
  (literal m (slide+weightsEntry) 16 == some (weights.map UInt8.toNat)) &&
  (literal m (slide+negativeEntry) 32 == some (negative.map UInt8.toNat)) &&
  (literal m (slide+slopeEntry) 40 == some (slope.map UInt8.toNat)) &&
  (literal m (slide+unitEntry) 40 == some (unit.map UInt8.toNat)) &&
  (literal m (slide+curveEntry) 40 == some (curve.map UInt8.toNat)) &&
  (literal m (slide+zeroEntry) 40 == some (zero.map UInt8.toNat)) &&
  (literal m (slide+differenceEntry) 40 == some (difference.map UInt8.toNat)) &&
  (literal m (slide+coefficientEntry) 40 == some (coefficient.map UInt8.toNat)) &&
  (literal m (slide+correctionEntry) 40 == some (correction.map UInt8.toNat))

theorem literals_iff : literals m slide = true ↔ GuardLink.Literals m slide := by
  simp only [literals,Bool.and_eq_true,beq_iff_eq]
  constructor
  · rintro ⟨⟨⟨⟨⟨⟨⟨⟨⟨x0,x1⟩,x2⟩,x3⟩,x4⟩,x5⟩,x6⟩,x7⟩,x8⟩,x9⟩
    exact ⟨x0,x1,x2,x3,x4,x5,x6,x7,x8,x9⟩
  · intro ok
    exact ⟨⟨⟨⟨⟨⟨⟨⟨⟨ok.oneRead,ok.weightsRead⟩,ok.negativeRead⟩,ok.slopeRead⟩,ok.unitRead⟩,ok.curveRead⟩,ok.zeroRead⟩,ok.differenceRead⟩,ok.coefficientRead⟩,ok.correctionRead⟩

def check (m : Process) (slide : Nat) := code m slide && literals m slide

theorem check_iff : check m slide = true ↔ GuardLink.Code m slide ∧ GuardLink.Literals m slide := by
  rw [check,Bool.and_eq_true,code_iff,literals_iff]

theorem ready (h : Mapped m slide) (v : Valid slide) : check m slide = true :=
  check_iff.mpr ⟨GuardLink.code h v,GuardLink.literals h⟩

structure Checked (m : Process) (slide : Nat) : Prop where
  intact : check m slide = true
  preserved : ∀ m' : Process, (∀ p c, m p = some c → IteratorMapping.writable c.perm = false →
      m' p = m p) → check m' slide = true
  imports : ∀ rest t, check (ImportLink.overlay rest m slide t) slide = true
  calls : ∀ pc ws sites, (pc,ws,sites) ∈ GuardControl.table →
    GuardControl.invokes (slide+pc) ws = sites.map (fun t => (t.1,slide+t.2))
  references : ∀ pc ws i k a, (pc,ws,i,k,a) ∈ GuardControl.literals →
    GuardControl.address slide pc ws i k = slide+a
  jumps : GuardControl.branches.all (fun row =>
    row.1.zipIdx.filterMap (fun (w,i) => GuardControl.localJump i w) == row.2) = true

theorem checked (h : Mapped m slide) (v : Valid slide) : Checked m slide :=
  ⟨ready h v,fun _ writes => ready (GuardLink.preserved h writes) v,
    fun rest t => ready (GuardLink.boundImports rest h t) v,
    GuardControl.destinations slide,GuardControl.relocated v,GuardControl.localBranches⟩

end Fastpq.Security.GuardImage
