import FastpqGuardDecision

/-! Control and return values of public_key::validate in the retained
image. The projection takes the strict and canonical results, TST's
zero flag, the eight bytes loaded into X8 and the small-order W0 from
the data operations. It follows the transfers in the instruction words.
A missing instruction or an unknown call has no result. -/
namespace Fastpq.Security.GuardBranch
open GuardText (validateEntry validate strictEntry canonicalEntry)
open GuardControl (decompress smallOrder target)
open BorrowedLink (borrowed)
set_option maxRecDepth 16384
set_option maxHeartbeats 1200000

/-- CMP X1,#imm and B.NE at the adapter entry. Both conditional
transfers in the adapter are forward branches. -/
def start (len : UInt64) : Nat :=
  let z := len = (borrowed[0]! / 1024 % 4096).toUInt64
  if z then 2 else 1 + borrowed[1]! / 32 % 2^19

theorem start_eq (len : UInt64) : start len = if len = 32 then 2 else 46 := by rfl

theorem start_valid : start 32 = 2 := by rfl

/-- Word 14 sets Z by 64-bit addition. Word 15 either falls through
to CMP X23,#64 or jumps directly to the restore sequence. -/
def resume (x : UInt64) : Nat :=
  let z := x + (borrowed[14]! / 1024 % 4096).toUInt64 = 0
  if z then 16 else 15 + borrowed[15]! / 32 % 2^19

theorem resume_eq (x : UInt64) :
    resume x = if GuardDecision.proceeds x then 16 else 40 := by
  simp only [GuardDecision.proceeds,beq_iff_eq]
  rfl

def Adapter : Prop :=
  borrowed.take 2 = [0xf100803f,0x540005a1] ∧
  (borrowed.drop 2).take 11 =
    [0xd10443ff,0xa90d5ff8,0xa90e57f6,0xa90f4ff4,0xa9107bfd,0x910403fd,
     0xaa0303f7,0xaa0203f5,0xaa0403f4,0xaa0503f3,0xaa0003f6] ∧
  (borrowed.drop 13).take 4 = [0x97f8efde,0xb100041f,0x54000321,0xf10102ff] ∧
  (borrowed.drop 40).take 8 =
    [0xa9507bfd,0xa94f4ff4,0xa94e57f6,0xa94d5ff8,0x910443ff,0xd65f03c0,
     0xd2800000,0xd65f03c0]
  deriving Decidable

theorem adapter : Adapter := by decide +kernel

theorem linked (slide : Nat) :
    BorrowedLink.call (slide+BorrowedLink.entry+52) borrowed[13]! = slide+validateEntry ∧
    GuardControl.invokes (slide+validateEntry) validate =
      [(5,slide+strictEntry),(31,slide+decompress),(51,slide+canonicalEntry),
       (54,slide+smallOrder)] := by
  refine ⟨(BorrowedLink.targets slide).1,?_⟩
  exact GuardControl.destinations slide validateEntry validate
    [(5,strictEntry),(31,decompress),(51,canonicalEntry),(54,smallOrder)] (.head _)

inductive Op where
  | bl (site dst : Nat)
  | tst
  | ldr
  | cmp (imm : UInt32)
  | mov0 (imm : UInt64)
  | mov8 (imm : UInt64)
  | cinc
  deriving DecidableEq

inductive Test where
  | bit0
  | cbz8
  | eq
  deriving DecidableEq

inductive Flow where
  | step (op : Op) (next : Flow)
  | branch (test : Test) (taken fall : Flow)
  | ret
  | stuck
  deriving DecidableEq

/-- Straight-line frame and copy slices have no effect on the live
control projection. Match the encodings before advancing past them.
The vector reduction ends with TST and the point copy starts after CBZ. -/
def skip (ws : List Nat) (pc : Nat) : Option Nat :=
  let slice := fun (b : List Nat) =>
    if (ws.drop pc).take b.length = b then some (pc+b.length) else none
  match pc with
  | 0 => slice [0xd10643ff,0xa9174ff4,0xa9187bfd,0x910603fd,0xaa0003f3]
  | 9 => slice (GuardZero.body.take 16)
  | 27 => slice (GuardCopy.body.take 4)
  | 34 => slice (GuardCopy.body.drop 7)
  | 53 => slice [0x910003e0]
  | 64 => slice [0xa9587bfd,0xa9574ff4,0x910643ff]
  | _ => none

/-- Decode the control tree once. The immediate masks retain the branch
condition, source register and bit index. Each local displacement in
this function is positive, so a set sign bit is rejected. -/
def decode (ws : List Nat) : Nat → Nat → Flow
  | 0, _ => .stuck
  | fuel+1, pc =>
    let visit := decode ws fuel
    match skip ws pc with
    | some q => visit q
    | none =>
      match ws[pc]? with
      | none => .stuck
      | some w =>
        let next := fun (_ : Unit) => visit (pc+1)
        let branch := fun test bits =>
          let k := w/32%2^bits
          if k < 2^(bits-1) then .branch test (visit (pc+k)) (next ()) else .stuck
        let imm := w/32%65536
        if w/2^26 = 37 then .step (.bl pc (target (validateEntry+pc*4) w)) (next ())
        else if w/2^25 = 10 then visit (pc+w%2^25)
        else if w/2^19 = 0x36000000/2^19 ∧ w%32 = 0 then branch .bit0 14
        else if w/2^24 = 0xb4 ∧ w%32 = 8 then branch .cbz8 19
        else if w/2^24 = 0x54 ∧ w%32 = 0 then branch .eq 19
        else if w = 0x72003d1f then .step .tst (next ())
        else if w = 0xf94057e8 then .step .ldr (next ())
        else if w/2^22 = 0x71000000/2^22 ∧ w%1024 = 31 then
          .step (.cmp (w/1024%4096).toUInt32) (next ())
        else if w = 0x9a881500 then .step .cinc (next ())
        else if w-imm*32 = 0x92800000 then .step (.mov0 (~~~imm.toUInt64)) (next ())
        else if w-imm*32 = 0x52800000 then .step (.mov0 imm.toUInt64) (next ())
        else if w-imm*32 = 0x52800008 then .step (.mov8 imm.toUInt64) (next ())
        else if w = 0xd65f03c0 then .ret
        else .stuck

def tree : Flow :=
  let reject := fun k => Flow.step (.mov0 k) .ret
  let measure := Flow.step (.bl 54 smallOrder)
    (.step (.cmp 0) (.step (.mov8 4) (.step .cinc .ret)))
  let canonical := Flow.step (.bl 51 canonicalEntry) (.branch .bit0 (reject 3) measure)
  let dalek := Flow.step (.bl 31 decompress) (.step .ldr (.branch .cbz8 (reject 2) canonical))
  let zero := Flow.step .tst (.branch .eq (reject 1) dalek)
  .step (.bl 5 strictEntry) (.branch .bit0 zero (.step (.mov0 0xffffffffffffffff) .ret))

theorem decoded : decode validate 68 0 = tree := by decide +kernel

structure Inputs where
  pass : Bool
  zero : Bool
  tag : UInt64
  canonical : Bool
  small : UInt32

structure CPU where
  x0 : UInt64 := 0
  x8 : UInt64 := 0
  z : Bool := false
  calls : List Nat := []

structure Result where
  status : UInt64
  calls : List Nat
  proceeds : Bool
  deriving DecidableEq

def condition (r : CPU) : Test → Bool
  | .bit0 => r.x0 % 2 == 0
  | .cbz8 => r.x8 == 0
  | .eq => r.z

def update (v : Inputs) (r : CPU) : Op → Option CPU
  | .bl i a =>
    let t := {r with calls := r.calls ++ [i]}
    if a = strictEntry then some {t with x0 := v.pass.toUInt64}
    else if a = decompress then some t
    else if a = canonicalEntry then some {t with x0 := v.canonical.toUInt64}
    else if a = smallOrder then some {t with x0 := v.small.toUInt64}
    else none
  | .tst => some {r with z := v.zero}
  | .ldr => some {r with x8 := v.tag}
  | .cmp k => some {r with z := r.x0.toUInt32 == k}
  | .mov0 k => some {r with x0 := k}
  | .mov8 k => some {r with x8 := k}
  | .cinc => some {r with x0 := if r.z then r.x8+1 else r.x8}

def eval (v : Inputs) : Flow → CPU → Option Result
  | .step op f, r => (update v r op).bind (eval v f)
  | .branch t f g, r => if condition r t then eval v f r else eval v g r
  | .ret, r => some ⟨r.x0,r.calls,resume r.x0 == 16⟩
  | .stuck, _ => none

def path (pass zero : Bool) (tag : UInt64) (canonical : Bool) : List Nat :=
  if pass then [5] else if zero then [5] else if tag = 0 then [5,31]
  else if canonical then [5,31,51,54] else [5,31,51]

def execute (pass zero : Bool) (tag : UInt64) (canonical : Bool) (small : UInt32) :=
  eval ⟨pass,zero,tag,canonical,small⟩ (decode validate 68 0) {}

theorem executed (pass zero : Bool) (tag : UInt64) (canonical : Bool) (small : UInt32) :
    execute pass zero tag canonical small =
      some ⟨GuardDecision.status pass zero tag canonical small,path pass zero tag canonical,pass⟩ := by
  rw [execute,decoded]
  cases pass with
  | true =>
    change some (Result.mk 0xffffffffffffffff [5] (resume 0xffffffffffffffff == 16)) = _
    simp only [GuardDecision.status,path,↓reduceIte]
    decide +kernel
  | false =>
    cases zero with
    | true => rfl
    | false =>
      let finish := eval ⟨false,false,tag,canonical,small⟩
      let m : CPU := { x8 := tag, calls := [5,31] }
      let probe := Flow.step (.bl 54 smallOrder)
        (.step (.cmp 0) (.step (.mov8 4) (.step .cinc .ret)))
      let check := Flow.step (.bl 51 canonicalEntry)
        (.branch .bit0 (.step (.mov0 3) .ret) probe)
      change (if tag == 0 then finish (.step (.mov0 2) .ret) m else finish check m) = _
      by_cases t : tag = 0
      · simp only [beq_iff_eq,t,path,GuardDecision.status,↓reduceIte,Bool.false_eq_true]
        rfl
      simp only [beq_iff_eq,t,path,GuardDecision.status,↓reduceIte,Bool.false_eq_true]
      cases canonical with
      | false => rfl
      | true =>
        let x : UInt64 := if small.toUInt64.toUInt32 == 0 then 4+1 else 4
        change some (Result.mk x [5,31,51,54] (resume x == 16)) = _
        by_cases z : small = 0 <;> simp [x,z] <;> decide +kernel

/-- Executing the captured words always reaches RET. -/
def run (pass zero : Bool) (tag : UInt64) (canonical : Bool) (small : UInt32) : Result :=
  (execute pass zero tag canonical small).get (by rw [executed]; rfl)

theorem exact_run (pass zero : Bool) (tag : UInt64) (canonical : Bool) (small : UInt32) :
    run pass zero tag canonical small =
      ⟨GuardDecision.status pass zero tag canonical small,path pass zero tag canonical,pass⟩ := by
  apply Option.some.inj
  rw [run,Option.some_get,executed]

structure Checked : Prop where
  words : Adapter
  width : ∀ len, start len = if len = 32 then 2 else 46
  next : ∀ x, resume x = if GuardDecision.proceeds x then 16 else 40
  calls : ∀ slide,
    BorrowedLink.call (slide+BorrowedLink.entry+52) borrowed[13]! = slide+validateEntry ∧
    GuardControl.invokes (slide+validateEntry) validate =
      [(5,slide+strictEntry),(31,slide+decompress),(51,slide+canonicalEntry),
       (54,slide+smallOrder)]
  code : decode validate 68 0 = tree
  returned : ∀ pass zero tag canonical small,
    execute pass zero tag canonical small =
      some ⟨GuardDecision.status pass zero tag canonical small,path pass zero tag canonical,pass⟩
  exact : ∀ pass zero tag canonical small,
    run pass zero tag canonical small =
      ⟨GuardDecision.status pass zero tag canonical small,path pass zero tag canonical,pass⟩

theorem checked : Checked := ⟨adapter,start_eq,resume_eq,linked,decoded,executed,exact_run⟩

end Fastpq.Security.GuardBranch
