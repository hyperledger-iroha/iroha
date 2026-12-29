import Fastpq.Security.ReturnedPayment

/-! The committed wrappers call observe_verification after the closure has
returned. Its new stack frame reuses the popped closure saves. Only the
live caller's bytes have to survive the observer. Imported library and
dynamic callback effects below describe normally returning calls. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/air/q77.rs::fn observe_verification(
-- Rust: crates/fastpq_prover/src/backend/air/q77.rs::fn notify_registered(
-- Rust: crates/fastpq_prover/src/backend/air/q77.rs::fn registered_observer(
-- Rust: crates/fastpq_prover/src/backend/air.rs::fn notify(
namespace Fastpq.Security.ReportObserver
open Native.Abi (Relation)
open ReportExit (Ready Clean Context Observer Drop Stable Quiet)
open BodyArguments (boundSP decodedSP closureSP wrapperSP entrySP resultSlot)
open DecoderRefinement (bytesOf)
open ReportMemory (overlay)
open ReturnBytes (Memory readResult load copy)
open ReportDrop (callee)
set_option maxRecDepth 24576
set_option maxHeartbeats 3000000

/-- Complete linked bodies in the pinned arm64 development bundle.
scripts/formal/fastpq_observer_image.py checks both copies and relocations. -/
def words : Nat → List Nat
  | 0xfb2e8 => [0xd107c3ff,0xa91d6ffc,0xa91e7bfd,0x910783fd,0xf90017e1,0x910103e8,0x94089751,0xf94017e1,0xf94023e8,0xf9001be8,0xf94027e8,0xf9001fe8,0xf9400028,0x37000048,0x1400000c,0xf9401fe8,0xf9401be9,0xd101e3a0,0x5280006a,0x381a03aa,0xf81903a9,0xf81983a8,0x52800108,0xf81883a8,0x9407dd94,0x14000020,0xf94017e8,0x91002101,0x9101a3e0,0xf90007e0,0x52800908,0xaa0803e2,0xf9000be2,0x940b0c05,0xf94007e1,0xf9400be2,0xd10323a8,0xf9000fe8,0x91002100,0x940b0bff,0xf9401be9,0xf9401fe8,0xf9400fe1,0x5280004a,0xf81383aa,0x9102c3e0,0xf90013e0,0x5280006a,0x390443ea,0xf90083e9,0xf90087e8,0x52800a08,0xaa0803e2,0x940b0bf1,0xf94013e0,0x9407dd75,0x14000001,0xa95e7bfd,0xa95d6ffc,0x9107c3ff,0xd65f03c0]
  | 0xfb3dc => [0xd107c3ff,0xa91d6ffc,0xa91e7bfd,0x910783fd,0xf90017e1,0x910103e8,0x94094b3a,0xf94017e1,0xf94023e8,0xf9001be8,0xf94027e8,0xf9001fe8,0xf9400028,0x37000048,0x1400000c,0xf9401fe8,0xf9401be9,0xd101e3a0,0x5280006a,0x381a03aa,0xf81903a9,0xf81983a8,0x52800108,0xf81883a8,0x9407dd57,0x14000020,0xf94017e8,0x91002101,0x9101a3e0,0xf90007e0,0x52800908,0xaa0803e2,0xf9000be2,0x940b0bc8,0xf94007e1,0xf9400be2,0xd10323a8,0xf9000fe8,0x91002100,0x940b0bc2,0xf9401be9,0xf9401fe8,0xf9400fe1,0x5280004a,0xf81383aa,0x9102c3e0,0xf90013e0,0x5280006a,0x390443ea,0xf90083e9,0xf90087e8,0x52800a08,0xaa0803e2,0x940b0bb4,0xf94013e0,0x9407dd38,0x14000001,0xa95e7bfd,0xa95d6ffc,0x9107c3ff,0xd65f03c0]
  | 0x321044 => [0xd10143ff,0xa9047bfd,0x910103fd,0xf90007e8,0xf940ac08,0xf90003e8,0xf940b008,0xf9000be8,0x910063e8,0x940120b0,0xf94003ea,0xf94007e9,0xf9400be8,0xf94017eb,0xf900092b,0xf9401beb,0xf9000d2b,0xf9401feb,0xf900112b,0xf900012a,0xf9000528,0xa9447bfd,0x910143ff,0xd65f03c0]
  | 0x34e0dc => [0xd10103ff,0xa9037bfd,0x9100c3fd,0xf90003e8,0x910023e8,0x94006c8e,0xf94003e9,0xf9400fe8,0xf9000928,0xf94013e8,0xf9000d28,0xf94017e8,0xf9001128,0x900004e8,0x9126c508,0xf9000128,0x528009e8,0xf9000528,0xa9437bfd,0x910103ff,0xd65f03c0]
  | 0x369328 => [0xaa0803e9,0x52a00028,0xf9000928,0x52802ac8,0xf9000d28,0x52807368,0xf9001128,0xb0000468,0x9125a908,0xf9000128,0x528009c8,0xf9000528,0xd65f03c0]
  | 0x2f2998 => [0xd10183ff,0xa9057bfd,0x910143fd,0xf9000fe0,0x9400002b,0xf90013e0,0xf90017e1,0xf94013e8,0xf1000108,0x9a9f07e8,0x37000048,0x1400000a,0xf94013e9,0xf94017e8,0xd10083a0,0xf81e03a9,0xf81e83a8,0x9400d692,0xf90007e0,0xf9000be1,0x1400000b,0xa9457bfd,0x910183ff,0xd65f03c0,0xd10083a0,0x97f60697,0x1400000e,0xf81f03a0,0xaa0103e8,0xb81f83a8,0x17fffffa,0xf9400fe2,0xf9400be1,0xf94007e0,0x97fd9f01,0x14000001,0xd10083a0,0x97f6068b,0x17ffffef,0x94032487,0xf85f03a0,0x94032e3c]
  | 0x2f2a54 => [0xd101c3ff,0xa9067bfd,0x910183fd,0xd100a3a8,0xf9000fe8,0xd0001140,0x911f4000,0x97fc2848,0xf9400fe0,0xf00010c1,0x91098021,0x97f48d92,0xaa0003e8,0x9100a3e0,0xf90017e8,0xf9001be1,0x94024e4c,0xf90013e0,0x14000008,0x9100a3e0,0x97f61571,0x14000012,0xf81f03a0,0xaa0103e8,0xb81f83a8,0x17fffffa,0xf94013e0,0x940165cf,0xf90007e0,0xf9000be1,0x14000001,0x9100a3e0,0x97f61565,0xf94007e0,0xf9400be1,0xa9467bfd,0x9101c3ff,0xd65f03c0,0x94032459,0xf85f03a0,0x94032e0e]
  | 0x328424 => [0xf9400008,0xf9400401,0xf9400829,0xf100052a,0x928001e9,0x8a0a0129,0x91004129,0x8b090100,0xd65f03c0]
  | _ => []

def target (r : Relation) : Nat :=
  let s := Link.slot r .committed
  callee (Link.address s) 38 ((Link.words s)[38]?.getD 0)

theorem linked : target .transfer = 0xfb2e8 ∧ target .effect = 0xfb3dc := by
  exact ⟨rfl,rfl⟩

def schema : Relation → Nat
  | .transfer => 0x321044
  | .effect => 0x34e0dc

/-- Resolve the forward ADRP X8, ADD X8 constants used by the two
static schemas. A common load slide is added when materializing X8. -/
def page (pc adrp add : Nat) : Option Nat := do
  guard (adrp/2^31 = 1 ∧ adrp/2^24%32 = 16 ∧ adrp%32 = 8)
  guard (add/2^22 = 0x244 ∧ add%1024 = 264)
  let pages := adrp/32%524288*4 + adrp/2^29%4
  guard (pages < 2^20)
  return (pc/4096+pages)*4096 + add/1024%4096

/-- The transfer routine saves its two loads across the common schema
call. The effect routine substitutes a static slice. Both copy the
same three dimensions back through the hidden aggregate result X8. -/
def schemaFields : Option (Nat × Nat × Nat × Nat × Nat × Nat × Nat × Nat × Nat) := do
  let [0xd10143ff,0xa9047bfd,0x910103fd,0xf90007e8,ptr,0xf90003e8,len,0xf9000be8,
       0x910063e8,a,0xf94003ea,0xf94007e9,0xf9400be8,0xf94017eb,0xf900092b,0xf9401beb,
       0xf9000d2b,0xf9401feb,0xf900112b,0xf900012a,0xf9000528,0xa9447bfd,0x910143ff,
       0xd65f03c0] := words (schema .transfer) | none
  guard (callee (schema .transfer) 9 a = 0x369328)
  guard (ptr/2^22 = 0x3e5 ∧ ptr%1024 = 8 ∧ len/2^22 = 0x3e5 ∧ len%1024 = 8)
  let [0xd10103ff,0xa9037bfd,0x9100c3fd,0xf90003e8,0x910023e8,b,0xf94003e9,0xf9400fe8,
       0xf9000928,0xf94013e8,0xf9000d28,0xf94017e8,0xf9001128,hi,lo,0xf9000128,
       size,0xf9000528,0xa9437bfd,0x910103ff,0xd65f03c0] := words (schema .effect) | none
  guard (callee (schema .effect) 5 b = 0x369328)
  let [0xaa0803e9,rows,0xf9000928,cols,0xf9000d28,slots,0xf9001128,upper,lower,
       0xf9000128,n,0xf9000528,0xd65f03c0] := words 0x369328 | none
  guard (rows/2^21 = 0x295 ∧ rows%32 = 8)
  guard ([size,n,cols,slots].all fun w => w/2^21 == 0x294 && w%32 == 8)
  let mov (w : Nat) := w/32%65536
  return (ptr/1024%4096*8,len/1024%4096*8,
    ← page (schema .effect+13*4) hi lo,mov size,← page (0x369328+7*4) upper lower,
    mov n,mov rows*65536,mov cols,mov slots)

theorem schema_layout :
    schemaFields = some (344,352,0x3ea9b1,79,0x3f696a,78,65536,342,923) := by rfl

/-- BL destinations along the normal B/TBNZ path. TBNZ W8,#0 tests
the erased discriminant in observe_verification and CSET NE in
notify_registered. Negative displacements include the jump to RET. -/
def route (base : Nat) (set : Bool) : Nat → Nat → Option (List Nat)
  | 0,_ => none
  | n+1,i => do
    let w ← (words base)[i]?
    if w = 0xd65f03c0 then return []
    if w / 2^26 = 37 then return callee base i w :: (← route base set n (i+1))
    if w / 2^26 = 5 then
      return ← route base set n (Link.branch (base+4*i) w / 4 - base/4)
    if w = 0x37000048 then return ← route base set n (if set then i+2 else i+1)
    route base set n (i+1)

theorem normal_edges :
    route 0x2f2a54 false 41 0 = some [0x1fcb90,0x160c8,0x3863c4,0x34c1fc,0x78068] ∧
    route 0x2f2998 false 42 0 = some [0x2f2a54] ∧
    route 0x2f2998 true 42 0 = some [0x2f2a54,0x328424,0x25a624,0x74458] ∧
    route 0x328424 false 9 0 = some [] ∧
    route (schema .transfer) false 24 0 = some [0x369328] ∧
    route (schema .effect) false 21 0 = some [0x369328] ∧
    route 0x369328 false 13 0 = some [] := by
  exact ⟨rfl,rfl,rfl,rfl,rfl,rfl,rfl⟩

/-- Symbolic values distinguish addresses from counts. Frame addresses
are offsets from SP after the 496-byte allocation. -/
inductive Value where
  | frame (offset : Nat)
  | erased (offset : Nat)
  | saved (reg : Nat)
  | imm (n : Nat)
  | ident | len | tag | unknown
  deriving DecidableEq, Repr

inductive Action where
  | put (offset : Nat) (value : Value) (width : Nat)
  | schema (offset : Nat)
  | move (src : Value) (dst bytes : Nat)
  | notify (offset : Nat)
  deriving DecidableEq, Repr

structure Machine where
  reg : Nat → Value := fun i => if i = 1 then .erased 0 else .unknown
  slot : Nat → Value := fun _ => .unknown
  log : List Action := []

def Machine.set (s : Machine) (i : Nat) (v : Value) :=
  {s with reg := fun j => if j = i then v else s.reg j}

def Machine.write (s : Machine) (p : Nat) (v : Value) (n : Nat) :=
  {s with slot := fun q => if p = q then v else s.slot q, log := .put p v n :: s.log}

def Machine.call (s : Machine) (action : Action) :=
  {s with reg := fun j => if j ≤ 18 then .unknown else s.reg j, log := action :: s.log}

def step (r : Relation) (i w : Nat) (s : Machine) : Option Machine := do
  let dst := w%32
  let src := w/32%32
  let k := w/1024%4096
  if w / 2^26 = 37 then
    let to := callee (target r) i w
    if to = schema r then
      let .frame p := s.reg 8 | none
      return {(s.call (.schema p)) with
        slot := fun q => if q = p then .ident else if q = p+8 then .len else s.slot q}
    let .frame p := s.reg 0 | none
    if to = 0x2f2998 then return s.call (.notify p)
    guard (to = 0x3be380)
    let .imm n := s.reg 2 | none
    return s.call (.move (s.reg 1) p n)
  if w = 0xf9400028 then
    guard (s.reg 1 = .erased 0)
    return s.set 8 .tag
  if w = 0xaa0803e2 then return s.set 2 (s.reg 8)
  if w/2^21 = 0x294 then return s.set dst (.imm (w/32%65536))
  if w/2^22 = 0x244 then
    match s.reg src with
    | .frame p => return s.set dst (.frame (p+k))
    | .erased p => return s.set dst (.erased (p+k))
    | _ => none
  let .frame p := s.reg src | none
  if w/2^22 = 0x344 then return s.set dst (.frame (p-k))
  if w/2^22 = 0x3e5 then return s.set dst (s.slot (p+8*k))
  if w/2^22 = 0x3e4 then return s.write (p+8*k) (s.reg dst) 8
  if w/2^22 = 0xe4 then return s.write (p+k) (s.reg dst) 1
  guard (w/1024%4 = 0 ∧ w/2^20%2 = 1)
  let off := p + w/4096%512 - 512
  if w/2^21 = 0x7c0 then return s.write off (s.reg dst) 8
  if w/2^21 = 0x1c0 then return s.write off (s.reg dst) 1
  none

/-- Match the prologue, split on the actual tag load and finish only
at the four matching restores, stack adjustment and RET. -/
def run (r : Relation) (err : Bool) : Nat → Nat → Machine → Option (List Action)
  | 0,_,_ => none
  | n+1,i,s => do
    let ws := words (target r)
    let w ← ws[i]?
    if w = 0xa95e7bfd then
      guard (ws.drop i = [0xa95e7bfd,0xa95d6ffc,0x9107c3ff,0xd65f03c0])
      guard (s.slot 464 = .saved 28 ∧ s.slot 472 = .saved 27 ∧
             s.slot 480 = .saved 29 ∧ s.slot 488 = .saved 30)
      return s.log.reverse
    if w = 0x37000048 then
      guard (s.reg 8 = .tag)
      return ← run r err n (if err then i+2 else i+1) s
    if w / 2^26 = 5 then return ← run r err n (i+w%67108864) s
    run r err n (i+1) (← step r i w s)

def plan (r : Relation) (err : Bool) : Option (List Action) := do
  let some (344,352,0x3ea9b1,79,0x3f696a,78,65536,342,923) := schemaFields | none
  guard ((words (target r)).take 3 = [0xd107c3ff,0xa91d6ffc,0xa91e7bfd])
  let init : Machine := {}
  let s := ((init.set 31 (.frame 0)).write 464 (.saved 28) 8).write 472 (.saved 27) 8
  run r err 60 3 ((s.write 480 (.saved 29) 8).write 488 (.saved 30) 8)

def actions (err : Bool) : List Action :=
  [.put 464 (.saved 28) 8, .put 472 (.saved 27) 8, .put 480 (.saved 29) 8,
   .put 488 (.saved 30) 8, .put 40 (.erased 0) 8, .schema 64,
   .put 48 .ident 8,.put 56 .len 8] ++
  if err then
    [.put 384 (.imm 3) 1,.put 368 .ident 8,.put 376 .len 8,.put 360 (.imm 8) 8,.notify 360]
  else
    [.put 8 (.frame 104) 8,.put 16 (.imm 72) 8,.move (.erased 8) 104 72,
     .put 24 (.frame 280) 8,.move (.frame 104) 288 72,.put 280 (.imm 2) 8,
     .put 32 (.frame 176) 8,.put 272 (.imm 3) 1,.put 256 .ident 8,.put 264 .len 8,
     .move (.frame 280) 176 80,.notify 176]

theorem layout (r : Relation) (err : Bool) : plan r err = some (actions err) := by
  cases r <;> cases err <;> decide +kernel


def base := wrapperSP - 496

/-- A returning external routine owns nested stack storage and
non-stack memory. No conclusion here establishes that arbitrary unsafe
Rust code or a foreign callback obeys this ownership discipline. -/
inductive Site where
  | nested (i : Fin base)
  | external (offset : Nat)

def address : Site → Nat
  | .nested i => i.val
  | .external n => entrySP+n

abbrev Effects := List (Site × Option UInt8)

def applyEffects : Effects → Memory → Memory
  | [],m => m
  | (site,v)::rest,m =>
    applyEffects rest (fun p => if p = address site then v else m p)

structure Handle where
  data : UInt64
  vtable : UInt64

/-- Normal-return contracts for imported code. The registry effect includes
read, recovery from poisoning, clone and guard drop. The closure reports
a caught panic so the warning and the last Arc drop may have effects too.
The event pointer is passed to the closure with its physical bytes. -/
structure Environment where
  saved : Nat → UInt64
  slide : UInt64
  registry : Memory → Option Handle × Effects
  observe : Handle → Nat → Memory → Bool × Effects
  warning : Memory → Effects
  release : Handle → Memory → Effects

def dispatch (env : Environment) (event : Nat) (m : Memory) :=
  let (observer,lookup) := env.registry m
  let m := applyEffects lookup m
  match observer with
  | none => m
  | some arc =>
    let (panic,writes) := env.observe arc event m
    let m := applyEffects writes m
    let m := if panic then applyEffects (env.warning m) m else m
    applyEffects (env.release arc m) m

/-- The transfer identity comes from the input slice, while the effect
schema uses the 79-byte static slice. Missing source bytes stay absent. -/
def identity (r : Relation) (env : Environment) (rel : Nat) (m : Memory) : Option Nat × Option Nat :=
  match r with
  | .transfer => (ReportDrop.word m (rel+344),ReportDrop.word m (rel+352))
  | .effect => (some (env.slide.toNat+0x3ea9b1),some 79)

structure Inputs where
  env : Environment
  arg : Nat
  id : Option Nat × Option Nat

def value (x : Inputs) : Value → Option Nat
  | .frame p => some (base+p)
  | .erased p => some (x.arg+p)
  | .imm n => some n
  | .saved reg => some (x.env.saved reg).toNat
  | .ident => x.id.1
  | .len => x.id.2
  | _ => none

def store (m : Memory) (p n : Nat) (v : Option Nat) : Memory :=
  fun j => if p ≤ j ∧ j < p+n then v.bind fun w => (DecoderRefinement.writeLE n w)[j-p]?
    else m j

def applyAction (x : Inputs) (m : Memory) : Action → Memory
  | .put p v n => store m (base+p) n (value x v)
  | .schema p =>
    let m := store m (base+p) 8 x.id.1
    let m := store m (base+p+8) 8 x.id.2
    overlay m (base+p+16) (bytesOf [65536,342,923])
  | .move src dst n => copy m ((value x src).getD 0) (base+dst) n
  | .notify p => dispatch x.env (base+p) m

/-- The success arm projects only the nine metadata words. No padding
or payload from a failed Rust result is decoded as work. -/
def erased : Option (Nat × VerifierReport.Work) → List Nat
  | some (_,w) => 0 :: Codegen.counters w
  | none => [1]

theorem arguments {E : Type} (raw : E → Fin 13 → Nat) (outcome : Codegen.Outcome E) :
    ((Codegen.notified outcome.toOption.isNone).drop 1).mapM
      (Codegen.resolve (Codegen.pack raw outcome)) = some (erased outcome.toOption) ∧
    Codegen.event (Codegen.pack raw outcome) (Codegen.notified outcome.toOption.isNone) =
      some (Codegen.report outcome) := by
  cases outcome with
  | ok p => cases p; exact ⟨rfl,rfl⟩
  | error e => exact ⟨rfl,rfl⟩

/-- Materialize the wrapper's erased result before entering the observer.
The return theorem works for all memory, including a missing result. Only
a valid Rust result carries the event meaning in arguments. -/
def physical (r : Relation) (env : Environment) : Observer := fun rel arg m =>
  let result := readResult m resultSlot
  let staged := overlay m arg (bytesOf (erased result))
  let x : Inputs := ⟨env,arg,identity r env rel staged⟩
  match plan r result.isNone with
  | some ops => ops.foldl (applyAction x) staged
  | none => fun _ => none

theorem effects_frame (changes : Effects) (m : Memory) {p : Nat}
    (inside : base ≤ p ∧ p < entrySP) : applyEffects changes m p = m p := by
  induction changes generalizing m with
  | nil => rfl
  | cons change rest ih =>
    obtain ⟨site,v⟩ := change
    rw [applyEffects,ih]
    have apart : p ≠ address site := by
      cases site with
      | nested i => exact Nat.ne_of_gt (Nat.lt_of_lt_of_le i.isLt inside.1)
      | external n => exact Nat.ne_of_lt (Nat.lt_of_lt_of_le inside.2 (Nat.le_add_right _ _))
    simp [apart]

theorem dispatch_frame (env : Environment) (event : Nat) (m : Memory) {p : Nat}
    (inside : base ≤ p ∧ p < entrySP) : dispatch env event m p = m p := by
  unfold dispatch
  cases env.registry m with
  | mk o es =>
    cases o with
    | none => exact effects_frame es m inside
    | some arc =>
      simp only [effects_frame _ _ inside]
      split <;> simp only [effects_frame _ _ inside]

def extent : Action → Nat
  | .put p _ n => p+n
  | .move _ dst n => dst+n
  | .schema p => p+40
  | .notify _ => 0

theorem confined (err : Bool) : ∀ a ∈ actions err, extent a ≤ 496 := by
  cases err <;> decide

theorem action_frame (x : Inputs) (m : Memory) (a : Action) (fits : extent a ≤ 496)
    {p : Nat} (inside : wrapperSP ≤ p ∧ p < entrySP) :
    applyAction x m a p = m p := by
  have top : base + 496 = wrapperSP := rfl
  cases a with
  | notify event => exact dispatch_frame _ _ _ ⟨Nat.le_trans (by decide) inside.1,inside.2⟩
  | put j v n =>
    change j+n ≤ 496 at fits
    simp only [applyAction,store]
    split
    · omega
    · rfl
  | move src dst n =>
    change dst+n ≤ 496 at fits
    simp only [applyAction,copy]
    split
    · omega
    · rfl
  | schema j =>
    change j+40 ≤ 496 at fits
    simp only [applyAction,overlay,ReturnBytes.width,List.length_cons,List.length_nil,store]
    split
    · omega
    split
    · omega
    split
    · omega
    · rfl

theorem actions_frame (x : Inputs) (m : Memory) (ops : List Action)
    (safe : ∀ a ∈ ops, extent a ≤ 496)
    {p : Nat} (inside : wrapperSP ≤ p ∧ p < entrySP) :
    ops.foldl (applyAction x) m p = m p := by
  induction ops generalizing m with
  | nil => rfl
  | cons a ops ih =>
    exact (ih (applyAction x m a) (fun b hb => safe b (.tail _ hb))).trans
      (action_frame x m a (safe a (.head _)) inside)

def live (p : Nat) := wrapperSP ≤ p ∧ ReportExit.protectedByte p

theorem physical_frame (r : Relation) (env : Environment) (rel : Nat) (m : Memory)
    (p : Nat) (hp : live p) :
    physical r env rel (wrapperSP+0xc0) m p = m p := by
  have inside := (ReportExit.protected_range hp.2).2
  have room : (erased (readResult m resultSlot)).length ≤ 10 := by
    cases readResult m resultSlot with
    | none => decide
    | some pair => cases pair; exact Nat.le_refl _
  simp only [physical,layout, actions_frame _ _ _ (confined _) ⟨hp.1,inside⟩]
  unfold overlay
  rw [ReturnBytes.width]
  split
  · have liveStack := hp.1
    have start : resultSlot = wrapperSP+48 := rfl
    have top : entrySP = wrapperSP+400 := rfl
    have a : decodedSP ≤ wrapperSP := by decide
    have b : closureSP ≤ wrapperSP := by decide
    rcases hp.2 with h|h|h|h|h|h <;> omega
  · rfl


private theorem copied_byte (m : Memory) (src dst n i : Nat) (hi : i < n) :
    copy m src dst n (dst+i) = m (src+i) := by
  have ok : dst ≤ dst+i ∧ dst+i < dst+n := by omega
  simp [copy,ok]

private theorem store_past (m : Memory) (p n : Nat) (v : Option Nat)
    (q : Nat) (later : p+n ≤ q) : store m p n v q = m q := by
  unfold store
  split
  · omega
  · rfl

/-- The 80-byte move starts at the Work discriminant. Each of the
72 payload bytes at Event+8 matches its source at the erased Result+8. -/
theorem work_copy (x : Inputs) (m : Memory) (arg : x.arg = wrapperSP+0xc0)
    (i : Nat) (hi : i < 72) :
    (actions false).foldl (applyAction x) m (base+176+(8+i)) = m (x.arg+8+i) := by
  have top : base + 496 = wrapperSP := rfl
  have inside : base ≤ base+176+(8+i) ∧ base+176+(8+i) < entrySP := by
    have room : entrySP = wrapperSP+400 := rfl
    omega
  simp only [actions,Bool.false_eq_true,↓reduceIte,List.cons_append,List.nil_append,
    List.foldl_cons,List.foldl_nil,applyAction,dispatch_frame _ _ _ inside,value,
    Option.getD_some]
  rw [copied_byte _ _ _ _ _ (by omega)]
  rw [show base+280+(8+i) = base+288+i by omega]
  repeat' rw [store_past _ _ _ _ _ (by omega)]
  rw [copied_byte _ _ _ _ _ hi]
  rw [store_past _ _ _ _ _ (by omega)]
  rw [copied_byte _ _ _ _ _ hi]
  repeat' rw [store_past _ _ _ _ _ (by omega)]
  simp only [overlay,ReturnBytes.width,List.length_cons,List.length_nil]
  split
  · omega
  repeat' rw [store_past _ _ _ _ _ (by omega)]

/-- Physical execution overwrites stale saves in the popped closure.
Both notification arms really write the first byte of saved X28. -/
theorem reused (x : Inputs) (m : Memory) (err : Bool) :
    (actions err).foldl (applyAction x) m (wrapperSP-32) =
      some (x.env.saved 28).toNat.toUInt8 := by
  have inside : base ≤ wrapperSP-32 ∧ wrapperSP-32 < entrySP := by decide
  cases err <;>
    simp only [actions,Bool.false_eq_true,↓reduceIte,List.cons_append,List.nil_append,
      List.foldl_cons,List.foldl_nil,applyAction,dispatch_frame _ _ _ inside] <;> rfl

theorem physical_not_quiet (r : Relation) (env : Environment) :
    ¬ Quiet (physical r env) := by
  intro q
  have stale : ReportExit.protectedByte (wrapperSP-32) :=
    .inr (.inr (.inr (.inr (.inl ⟨Nat.le_refl _,by decide⟩))))
  have h := q 0 (fun _ => none) _ stale
  simp only [physical,layout,reused] at h
  cases h

/-- For older cleanup clients that still inspect dead frames, preserve
their old representation below SP. The actual return theorem below uses
the physical writes and never asks to restore these dead bytes. -/
def projected (r : Relation) (env : Environment) : Observer :=
  fun rel arg m p => if wrapperSP ≤ p then physical r env rel arg m p else m p

theorem quiet (r : Relation) (env : Environment) : Quiet (projected r env) := by
  intro rel m p hp
  unfold projected
  split
  · exact physical_frame _ _ _ _ _ ⟨by assumption,hp⟩
  · rfl


private theorem load_at {m n : Memory} {p q len : Nat}
    (h : ∀ i, i < len → m (p+i) = n (q+i)) :
    load m p len = load n q len := by
  induction len generalizing p q with
  | zero => rfl
  | succ k ih =>
    rw [load,load,show m p = n q from h 0 (Nat.zero_lt_succ _),ih (p := p+1) (q := q+1)]
    intro i hi
    rw [Nat.add_assoc,Nat.add_assoc]
    exact h _ (by omega)

/-- After the closure returns, only the wrapper inputs, its saved
registers and the result slot are live. -/
theorem returned (k : Context) (env : Environment) {m : Memory} {drop : Drop}
    (ready : Ready k m) (clean : Clean drop) (out : ReportExit.outside k.out.toNat) :
    ∃ n, ReportExit.finish k drop (physical k.r env) m = some ⟨n,entrySP,k.g⟩ ∧
      load n k.out.toNat 112 = load m resultSlot 112 := by
  obtain ⟨t,run,st⟩ := ReportExit.exit_ok clean ready
  let u := physical k.r env k.relation.toNat (wrapperSP+0xc0) t
  let sent := copy u resultSlot k.out.toNat 112
  have kept : ∀ p, live p → u p = m p :=
    fun p hp => (physical_frame _ _ _ _ _ hp).trans (st p hp.2)
  have tReady : Ready k t := ReportExit.ready_keep ready (fun p hp _ => st p hp)
  have args : ReportExit.loadArgs u = some (ReportExit.arguments k) := by
    rw [← ReportExit.loaded_args ready]
    unfold ReportExit.loadArgs
    rw [load_at (m := u) (n := m) (p := wrapperSP+8) (q := wrapperSP+8) (len := 24)]
    intro i hi
    exact kept _ ⟨by omega,.inr (.inl ⟨by omega,by omega⟩)⟩
  have restored : ReportExit.restore sent (wrapperSP+0x170) = some k.g := by
    have saved := ReportExit.restored ready.wrapper
    have eq : load sent (wrapperSP+0x170) 32 = load m (entrySP-32) 32 := by
      apply load_at
      intro i hi
      have top : wrapperSP+0x170 = entrySP-32 := rfl
      have room : wrapperSP+400 = entrySP := rfl
      have bottom : boundSP ≤ wrapperSP := by decide
      have sep := out.2.2
      unfold ReturnBytes.Apart at sep
      rw [top]
      unfold sent copy
      split
      · omega
      · exact kept _ ⟨by omega,.inr (.inr (.inr (.inr (.inr ⟨by omega,by omega⟩))))⟩
    unfold ReportExit.restore at saved ⊢
    rwa [eq]
  refine ⟨sent,?_,?_⟩
  · simp only [ReportExit.finish,run,bind,Option.bind_some,ReportExit.wrapper_events,
      ReportExit.loaded_args tReady,ReportExit.arguments]
    simp only [guard,beq_self_eq_true,↓reduceIte,pure,Option.bind_some,
      show resultSlot = wrapperSP+0x30 from rfl]
    change (ReportExit.loadArgs u).bind _ = _
    rw [args]
    simp only [ReportExit.arguments,Option.bind_some,out,↓reduceIte]
    change (ReportExit.restore sent (wrapperSP+0x170)).bind _ = _
    rw [restored]; rfl
  · apply load_at
    intro i hi
    unfold sent copy
    have inside : k.out.toNat ≤ k.out.toNat+i ∧ k.out.toNat+i < k.out.toNat+112 := by omega
    simp only [inside,Nat.add_sub_cancel_left]
    exact kept _ ⟨Nat.le_trans (by decide : wrapperSP ≤ resultSlot) (Nat.le_add_right _ _),
      .inl ⟨Nat.le_add_right _ _,Nat.add_lt_add_left hi _⟩⟩

theorem after_return (k : ReportExit.Context) (env : Environment)
    {m : ReturnBytes.Memory} {drop : ReportExit.Drop}
    (ready : ReportExit.Ready k m) (clean : ReportExit.Clean drop)
    (out : ReportExit.outside k.out.toNat) :
    ((ReportExit.finish k drop (physical k.r env) m).bind fun s =>
      ReturnBytes.readResult s.mem k.out.toNat) = ReturnBytes.readResult m BodyArguments.resultSlot := by
  obtain ⟨sent,done,bytes⟩ := returned k env ready clean out
  rw [done,Option.bind_some]
  change readResult sent k.out.toNat = readResult m resultSlot
  unfold readResult
  rw [bytes]

end Fastpq.Security.ReportObserver
