import FastpqBundleLoad
import FastpqDecodeObject

/-! Arm64 callers of the two local verify_frame_committed functions in
the retained q77 bundle. Model one successful iterator step, the relation
and limits moves, and the direct BL. The iterator and Vec::deref supply
opaque outputs. The intervening successful batch call and Try continuation
must leave the relation in their result slot and preserve live spills. -/

-- Rust: crates/fastpq_prover/src/backend/compact_bundle.rs::fn verify_axt_transfer_bundle_with
-- Rust: crates/fastpq_prover/src/backend/compact_bundle/execution_effect.rs::fn verify(
namespace Fastpq.Security.BundleCall
open Native.Abi (Relation)
open BodyArguments (entrySP)
open DecodeObject (Window)
open Link.TextLink
set_option maxRecDepth 32768
set_option maxHeartbeats 6000000

-- Captured by scripts/formal/fastpq_bundle_load.py.
inductive Block where
  | axt0 | axt246 | axt367 | axt394 | effect0 | effect392 | effect590 | effect618
  deriving DecidableEq, Repr

def target : Nat → Option Nat
  | 651 => some 0x24fd4
  | 653 => some 0x2504c
  | 2932 => some 0x167abc
  | 2934 => some 0x18d944
  | 4043 => some 0x1a1820
  | 5022 => some 0x1e2ae4
  | 29687 => some 0x3bd0c0
  | 29790 => some 0x3bd558
  | 30121 => some 0x3be380
  | _ => none

def window : Block → Window
  | .axt0 => ⟨1502044,1473212,[0xa9be6ffc,0xa9017bfd,0x910043fd,0xd14007ff,0xf94003ff,0xd127c3ff,0xf94003ff,0xf900efe8,0xf900f7e0],[],[0xa9be6ffc,0xa9017bfd,0x910043fd,0xd14007ff,0xf94003ff,0xd127c3ff,0xf94003ff,0xf900efe8,0xf900f7e0]⟩
  | .axt246 => ⟨1503028,1474196,[0x912383e0,0x94000000,0xf90083e0,0xf90087e1,0x14000001,0xf94087e8,0xf94083e9,0xf90483e9,0xf90487e8,0xf94487e8,0xf1000108,0x9a9f07e8,0x37000048,0x14000008,0xf94483e1,0xf94487e8,0xf9007fe8,0x912f83e8,0x9110c3e0,0x94000000,0x14000047],[(6413440,1503032,0x2d00745e),(6413432,1503104,0x2d000fcb)],[0x912383e0,0x940955b0,0xf90083e0,0xf90087e1,0x14000001,0xf94087e8,0xf94083e9,0xf90483e9,0xf90487e8,0xf94487e8,0xf1000108,0x9a9f07e8,0x37000048,0x14000008,0xf94483e1,0xf94487e8,0xf9007fe8,0x912f83e8,0x9110c3e0,0x9400e650,0x14000047]⟩
  | .axt367 => ⟨1503512,1474680,[0x9129e3e1,0x9136c3e0,0xf90047e0,0x52802d08,0xaa0803e2,0xf9004be2,0x94000000,0xf94047e1,0xf9404be2,0x912443e0,0x94000000,0xf9407fe0,0xf940f7e8,0xf9401108,0xf9400108,0xf9004fe8,0x94000000,0xf90053e0,0xf90057e1,0x14000008],[(6413312,1503536,0x2d0075a9),(6413304,1503552,0x2d0075a9),(6413296,1503576,0x2d0073f7)],[0x9129e3e1,0x9136c3e0,0xf90047e0,0x52802d08,0xaa0803e2,0xf9004be2,0x940958bc,0xf94047e1,0xf9404be2,0x912443e0,0x940958b8,0xf9407fe0,0xf940f7e8,0xf9401108,0xf9400108,0xf9004fe8,0x94095402,0xf90053e0,0xf90057e1,0x14000008]⟩
  | .axt394 => ⟨1503620,1474788,[0xf940f7e8,0xf9400d08,0x9100c101,0x914007e0,0x91018000,0xf90043e0,0x52800908,0xaa0803e2,0x94000000,0xf9404fe0,0xf94053e2,0xf94057e3,0xf94043e4,0x913fc3e8,0x912443e1,0x94000000],[(6413280,1503652,0x2d0075a9),(6413272,1503680,0x2d00028b)],[0xf940f7e8,0xf9400d08,0x9100c101,0x914007e0,0x91018000,0xf90043e0,0x52800908,0xaa0803e2,0x9409589f,0xf9404fe0,0xf94053e2,0xf94057e3,0xf94043e4,0x913fc3e8,0x912443e1,0x97faf3ad]⟩
  | .effect0 => ⟨1657316,1628484,[0xa9be6ffc,0xa9017bfd,0x910043fd,0xd14007ff,0xf94003ff,0xd14007ff,0xf94003ff,0xd10183ff,0x913483e9,0xf90147e9,0xf9014be8,0xf9015be0],[],[0xa9be6ffc,0xa9017bfd,0x910043fd,0xd14007ff,0xf94003ff,0xd14007ff,0xf94003ff,0xd10183ff,0x913483e9,0xf90147e9,0xf9014be8,0xf9015be0]⟩
  | .effect392 => ⟨1658884,1630052,[0x913543e0,0x94000000,0xf90087e0,0xf9008be1,0x14000001,0xf9408be8,0xf94087e9,0xf906b7e9,0xf906bbe8,0xf946bbe8,0xf1000108,0x9a9f07e8,0x37000048,0x14000009,0xf946b7e1,0xf946bbe8,0xf90083e8,0x914007e8,0x9100a108,0x911fc3e0,0x94000000,0x14000091],[(6365600,1658888,0x2d00745e),(6365592,1658964,0x2d00139e)],[0x913543e0,0x9408bd7c,0xf90087e0,0xf9008be1,0x14000001,0xf9408be8,0xf94087e9,0xf906b7e9,0xf906bbe8,0xf946bbe8,0xf1000108,0x9a9f07e8,0x37000048,0x14000009,0xf946b7e1,0xf946bbe8,0xf90083e8,0x914007e8,0x9100a108,0x911fc3e0,0x940152cc,0x14000091]⟩
  | .effect590 => ⟨1659676,1630844,[0x913b43e1,0x914007e0,0x9107a000,0xf90047e0,0x52802b08,0xaa0803e2,0xf9004be2,0x94000000,0xf94047e1,0xf9404be2,0x9135e3e0,0x94000000,0xf94083e0,0xf9415be8,0xf9401108,0xf9400108,0xf9004fe8,0x94000000,0xf90053e0,0xf90057e1,0x14000008],[(6365464,1659704,0x2d0075a9),(6365456,1659720,0x2d0075a9),(6365448,1659744,0x2d0073f7)],[0x913b43e1,0x914007e0,0x9107a000,0xf90047e0,0x52802b08,0xaa0803e2,0xf9004be2,0x9408c03a,0xf94047e1,0xf9404be2,0x9135e3e0,0x9408c036,0xf94083e0,0xf9415be8,0xf9401108,0xf9400108,0xf9004fe8,0x9408bb80,0xf90053e0,0xf90057e1,0x14000008]⟩
  | .effect618 => ⟨1659788,1630956,[0xf9415be8,0xf9400d08,0x9100c101,0x914007e0,0x91122000,0xf90043e0,0x52800908,0xaa0803e2,0x94000000,0xf9404fe0,0xf94053e2,0xf94057e3,0xf94043e4,0x914007e8,0x91106108,0x9135e3e1,0x94000000],[(6365432,1659820,0x2d0075a9),(6365424,1659852,0x2d00028d)],[0xf9415be8,0xf9400d08,0x9100c101,0x914007e0,0x91122000,0xf90043e0,0x52800908,0xaa0803e2,0x9408c01d,0xf9404fe0,0xf94053e2,0xf94057e3,0xf94043e4,0x914007e8,0x91106108,0x9135e3e1,0x97fa5b48]⟩

def resolve (b : Block) : Option Sites :=
  let d := window b
  let obj := Link.RelocationBytes.obj
  d.relocs.mapM fun (pos,pc,flags) => do
    let j := (pos-obj.rel)/8
    guard (pos = obj.rel+8*j ∧ j < obj.nrel ∧ d.start ≤ pc ∧ pc+4 ≤ obj.textSize ∧
      pc+4 ≤ d.start+4*d.raw.length ∧ flags/2^24 = 0x2d ∧ flags%2^24 < obj.nsym)
    return (pc-d.start, ← target (flags%2^24))

def sites (b : Block) := (resolve b).getD []
def source (b : Block) := (window b).raw.flatMap Link.LoadedImage.little
def load (b : Block) := (resolve b).bind (link (window b).base (source b))

theorem records (b : Block) : resolve b = some (sites b) := by cases b <;> rfl

theorem valid_input (b : Block) : valid (window b).base (source b) (sites b) = true := by
  cases b <;> rfl

theorem emitted (b : Block) :
    emitWords (window b).base (sites b) 0 (window b).raw = (window b).live := by
  cases b <;> rfl

theorem relocated (b : Block) :
    load b = some ((window b).live.flatMap Link.LoadedImage.little) := by
  rw [load,records,Option.bind_some,(link_ok (valid_input b)).1,source,output_words,emitted]

theorem branch (b : Block) (shift : Int) (off dest : Nat) (mem : (off,dest) ∈ sites b) :
    let word := Link.encode ((window b).base + off) dest
    readWord (source b) off = some 0x94000000 ∧
      (load b).bind (fun bs => readWord bs off) = some word ∧
      Link.landing ((((window b).base + off : Nat) : Int) + shift) word = dest + shift := by
  have h := patch_correct (valid_input b) mem shift
  rw [load,records,Option.bind_some,(link_ok (valid_input b)).1,Option.bind_some]
  exact ⟨h.1,h.2.1,h.2.2.2.2.2.2.2⟩


def closing : Relation → Block
  | .transfer => .axt394
  | .effect => .effect618

def site (r : Relation) :=
  let b := window (closing r)
  b.base + 4*(b.live.length-1)

def entry (r : Relation) := Link.slot r .frame

def callerFile (r : Relation) (p : Nat) : Option UInt8 := do
  let b := closing r
  guard ((window b).base ≤ p)
  let bs ← load b
  bs[p - (window b).base]?

def callPC (r : Relation) (slide : UInt64) := UInt64.ofNat (site r) + slide

def jump (r : Relation) (slide : UInt64) := do
  let w ← BundleLoad.fetchAt (callerFile r) slide (callPC r slide)
  Link.LoadedImage.bl (callPC r slide) w

theorem destination (r : Relation) (slide : UInt64) (hs : Link.NativeLoading.placement slide) :
    jump r slide = some (Link.LoadedImage.pc slide (entry r) 0,
      UInt64.ofNat (site r+4) + slide) := by
  have bounds : 1736 ≤ site r ∧ site r+4 ≤ 3902940 ∧ site r % 4 = 0 := by
    cases r <;> decide +kernel
  have base : (BundleLoad.word (callerFile r) (site r)).bind
      (Link.LoadedImage.bl (UInt64.ofNat (site r))) =
      some (UInt64.ofNat (Link.address (entry r)), UInt64.ofNat (site r+4)) := by
    cases r <;> rfl
  simp only [jump,BundleLoad.fetchAt,callPC,BundleLoad.translate slide hs _ bounds.1
    bounds.2.1 bounds.2.2,Option.bind_some,bind,Link.LoadedImage.translated]
  cases hw : BundleLoad.word (callerFile r) (site r) with
  | none => rw [hw] at base; contradiction
  | some w =>
    rw [hw,Option.bind_some] at base
    rw [Option.bind_some,base]
    simp only [Option.map_some,Link.LoadedImage.pc,Link.Live.pcAt,Nat.mul_zero,Nat.add_zero]

theorem enter (r : Relation) (slide : UInt64) (hs : Link.NativeLoading.placement slide)
    {w : Nat} (hw : (Link.words (entry r))[0]? = some w) :
    ((jump r slide).bind fun p => BundleLoad.fetchAt BundleLoad.fileByte slide p.1) =
      some w.toUInt32 := by
  rw [destination r slide hs,Option.bind_some]
  exact BundleLoad.retained slide hs (entry r) hw

open BodyArguments (Cell State put write clobber)
open DecodeMoves (Transfer)

structure Input (α : Type) where
  ordinal : α
  frame : α
  bytes : α
  length : α
  verifier : α

inductive Atom where
  | ordinal | frame | bytes | length | verifier
  deriving DecidableEq

def symbolic : Input Atom := ⟨.ordinal,.frame,.bytes,.length,.verifier⟩

deriving instance DecidableEq for Cell

structure Event (α : Type) where
  dest : Nat
  sp : Nat
  x0 : Cell α
  x1 : Cell α
  x2 : Cell α
  x3 : Cell α
  x4 : Cell α
  x8 : Cell α
  deriving DecidableEq

abbrev Scan (α : Type) := State α × List (Event α)

variable {α : Type}

def line (x : Input α) (acc : Scan α) (pc w : Nat) : Option (Scan α) := do
  let (s,cs) := acc
  if w/2^26 = 37 then
    let .sp a := s.reg 31 | none
    let c : Event α := ⟨Link.branch pc w,a,s.reg 0,s.reg 1,s.reg 2,s.reg 3,s.reg 4,s.reg 8⟩
    return (clobber s,c::cs)
  if w = 0x14000001 then return acc
  let data : BodyArguments.Inputs α :=
    ⟨x.frame,x.bytes,x.length,x.verifier,fun _ => x.frame,fun _ => x.frame,x.frame⟩
  return (← BodyArguments.step data s w,cs)

def run (x : Input α) (s : Scan α) (b : Block) (lo n : Nat) :=
  let d := window b
  ((d.live.drop lo).take n).zipIdx.foldlM (fun a (w,i) => line x a (d.base+4*(lo+i)) w) s

structure Path where
  prologue : Block
  frameSize : Nat
  next : Block
  segment : Block
  relation : Nat
  size : Nat
  tmp : Nat
  arg : Nat
  limits : Nat
  out : Nat

def path : Relation → Path
  | .transfer => ⟨.axt0,0x1a10,.axt246,.axt367,0x8a78,360,0x8db0,0x8910,0x9060,0x8ff0⟩
  | .effect => ⟨.effect0,0x2080,.effect392,.effect590,0x8ed0,344,0x91e8,0x8d78,0x9488,0x9418⟩

/-- Symbolic stack and disjoint closure, limits, and verifier cells. -/
def init (x : Input α) (p : Path) : State α :=
  let s : State α :=
    ⟨fun i => match i with
      | 0 => .sp 0x10000
      | 31 => .sp (entrySP+p.frameSize)
      | _ => .dead,fun _ => .dead⟩
  let a := write (write s 0x10018 (.sp 0x11000)) 0x10020 (.sp 0x12000)
  write a 0x12000 (.val x.verifier)

def returned (s : State α) (x y : α) := put (put s 0 (.val x)) 1 (.val y)

def trace (x : Input α) (r : Relation) : Option (Cell α × List (Event α)) := do
  let p := path r
  let (t,[]) ← run x (init x p,[]) p.prologue 0 (window p.prologue).live.length | none
  let (u,cs) ← run x (clobber t,[]) p.next 0 2
  let (v,ds) ← run x (returned u x.ordinal x.frame,cs) p.next 2 8
  let b := window p.next
  guard (((b.live.drop 10).take 3) = [0xf1000108,0x9a9f07e8,0x37000048])
  let (w,es) ← run x (v,ds) p.next 14 (b.live.length-15)
  let c := window p.segment
  let (y,fs) ← run x (clobber w,es) p.segment 0 (c.live.length-3)
  let (z,gs) ← run x (returned y x.bytes x.length,fs) p.segment (c.live.length-3) 2
  let j ← c.live.getLast?
  let d := window (closing r)
  guard (j/2^26 = 5 ∧ c.base+4*(c.live.length-1+j%2^26) = d.base)
  let (_,hs) ← run x (z,gs) (closing r) 0 d.live.length
  return (v.reg 8,hs.reverse)

def copied (e : Event α) : Option Transfer := do
  guard (e.dest = 0x3be380 ∧ e.sp = entrySP)
  let .sp src := e.x1 | none
  let .sp dst := e.x0 | none
  let .num n := e.x2 | none
  return ⟨src,dst,n⟩

structure Arguments (α : Type) where
  iter : Nat
  test : Cell α
  batch : Nat
  ordinal : Cell α
  deref : Cell α
  moves : List Transfer
  call : Event α
  deriving DecidableEq

def args (x : Input α) (r : Relation) : Option (Arguments α) := do
  let (test,[i,b,m,n,d,l,f]) ← trace x r | none
  guard (i.dest = 0x3bd558 ∧ d.dest = 0x3bd0c0 ∧ i.sp = entrySP ∧ b.sp = entrySP ∧ d.sp = entrySP)
  let .sp iter := i.x0 | none
  return ⟨iter,test,b.dest,b.x1,d.x0,[← copied m,← copied n,← copied l],f⟩

def moves (r : Relation) : List Transfer :=
  let p := path r
  [⟨p.relation,p.tmp,p.size⟩,⟨p.tmp,p.arg,p.size⟩,⟨0x11030,p.limits,72⟩]

def expected (x : Input α) (r : Relation) : Arguments α :=
  let p := path r
  let (it,batch) := match r with
    | .transfer => (0x88e0,0x1a1820)
    | .effect => (0x8d50,0x1e2ae4)
  ⟨it,.val x.frame,batch,.val x.ordinal,.val x.frame,moves r,
    ⟨Link.address (entry r),entrySP,.val x.verifier,.sp p.arg,.val x.bytes,.val x.length,
      .sp p.limits,.sp p.out⟩⟩

/-- The enumerated ordinal is passed to batch.segment and the tested
frame to Vec::deref. Both returned slice registers reach the local BL. -/
theorem arguments (r : Relation) : args symbolic r = some (expected symbolic r) := by
  cases r <;> decide +kernel

theorem payload (r : Relation) (m : ReturnBytes.Memory) (i : Nat) (hi : i < (path r).size) :
    DecodeMoves.execute (moves r) m ((path r).arg+i) = m ((path r).relation+i) :=
  DecodeMoves.origin_ok m (moves r).reverse _ _ _ (by cases r <;> rfl) i hi

theorem limits (r : Relation) (m : ReturnBytes.Memory) (i : Nat) (hi : i < 72) :
    DecodeMoves.execute (moves r) m ((path r).limits+i) = m (0x11030+i) :=
  DecodeMoves.origin_ok m (moves r).reverse _ _ _ (by cases r <;> rfl) i hi

/-- Instantiate the opaque register leaves only after the instruction
projection. The caller makes no arithmetic use of these values. The
single null test controls entry to the successful iteration. -/
def bindCell (x : Input α) : Cell Atom → Cell α
  | .val .ordinal => .val x.ordinal
  | .val .frame => .val x.frame
  | .val .bytes => .val x.bytes
  | .val .length => .val x.length
  | .val .verifier => .val x.verifier
  | .sp p => .sp p
  | .num n => .num n
  | .limits => .limits
  | .dead => .dead

def instantiate (x : Input α) (a : Arguments Atom) : Arguments α :=
  let v := bindCell x
  let f := a.call
  ⟨a.iter,v a.test,a.batch,v a.ordinal,v a.deref,a.moves,
    ⟨f.dest,f.sp,v f.x0,v f.x1,v f.x2,v f.x3,v f.x4,v f.x8⟩⟩

theorem instantiated (r : Relation) (x : Input α) :
    (args symbolic r).map (instantiate x) = some (expected x r) := by
  rw [arguments]
  cases r <;> rfl

/-- Only the Some path proceeds to the direct call. Return the decoded
arguments, the actual loaded first instruction and the saved LR. -/
def invoke (r : Relation) (slide : UInt64) (x : Input UInt64) := do
  let a ← (args symbolic r).map (instantiate x)
  let .val frame := a.test | none
  if frame = 0 then none else do
    let (pc,lr) ← jump r slide
    let w ← BundleLoad.fetchAt BundleLoad.fileByte slide pc
    return (a,w,lr)

theorem exhausted (r : Relation) (slide : UInt64) (x : Input UInt64) (h : x.frame = 0) :
    invoke r slide x = none := by
  simp only [invoke,instantiated,bind,Option.bind_some]
  simp only [expected,h,↓reduceIte]

theorem invoke_entry (r : Relation) (slide : UInt64) (hs : Link.NativeLoading.placement slide)
    (x : Input UInt64) (h : x.frame ≠ 0) :
    invoke r slide x = some (expected x r,0xd10443ff,UInt64.ofNat (site r+4) + slide) := by
  have first : (Link.words (entry r))[0]? = some 0xd10443ff := by cases r <;> rfl
  have fetched := BundleLoad.retained slide hs (entry r) first
  simp only [invoke,instantiated,bind,Option.bind_some]
  simp only [expected,h,↓reduceIte,destination r slide hs,Option.bind_some,fetched]
  rfl

/-- Read the incoming relation and the nine-word VerifyLimits through
the pointers and copy descriptors recovered from the compiled caller. -/
theorem delivered (r : Relation) (slide : UInt64) (hs : Link.NativeLoading.placement slide)
    (x : Input UInt64) (h : x.frame ≠ 0) (m : ReturnBytes.Memory) :
    ∃ a pc lr rel lim,
      invoke r slide x = some (a,0xd10443ff,lr) ∧
      jump r slide = some (pc,lr) ∧ pc = Link.LoadedImage.pc slide (entry r) 0 ∧
      a.call.x1 = .sp rel ∧ a.call.x2 = .val x.bytes ∧ a.call.x3 = .val x.length ∧
      a.call.x4 = .sp lim ∧
      (∀ i, i < (path r).size →
        DecodeMoves.execute a.moves m (rel+i) = m ((path r).relation+i)) ∧
      (∀ i, i < 72 → DecodeMoves.execute a.moves m (lim+i) = m (0x11030+i)) := by
  refine ⟨expected x r,_,_,(path r).arg,(path r).limits,invoke_entry r slide hs x h,
    destination r slide hs,rfl,?_,?_,?_,?_,?_,?_⟩
  · cases r <;> rfl
  · cases r <;> rfl
  · cases r <;> rfl
  · cases r <;> rfl
  · cases r <;> exact payload _ m
  · cases r <;> exact limits _ m

end Fastpq.Security.BundleCall
