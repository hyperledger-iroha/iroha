import FastpqLocalRecords
import FastpqDecodeObject

/-! The tenth successful challenge replaces the aborted phase with
Complete. Track the saved receiver, the saved ordinal, the instruction
pair constructing the discriminant and the normal 40-byte move. Frame
encoding, tape derivation and decoding are separate calls. They must
succeed and preserve the saved arguments. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
namespace Fastpq.Security.PhaseImage
open BodyArguments (boundSP)
open DecodeObject (Window)
open Link.TextLink
open ReturnBytes (Memory copy)
set_option maxRecDepth 16384
set_option maxHeartbeats 4000000

-- Captured by scripts/formal/fastpq_phase_image.py.
inductive Block where
  | axt581 | effect581 | wrap0 | phase0 | phase44 | phase236 | phase259 | phase287 | phase306 | drop0
  deriving DecidableEq, Repr

def target : Nat → Option Nat
  | 881 => some 0x32778
  | 14648 => some 0x76ad4
  | 15186 => some 0x7a0bc
  | 15202 => some 0x7a7f0
  | 2330 => some 0xcb320
  | 2367 => some 0xcc844
  | 530 => some 0x1e5ec4
  | 30121 => some 0x3be380
  | _ => none

def window : Block → Window
  | .axt581 => ⟨863444,834612,[0x914007e8,0x911f8108,0x910d83e0,0x94000000],[(6575136,863456,0x2d000212)],[0x914007e8,0x911f8108,0x910d83e0,0x940468a1]⟩
  | .effect581 => ⟨868856,840024,[0x914007e8,0x911f8108,0x910d83e0,0x94000000],[(6573384,868868,0x2d000212)],[0x914007e8,0x911f8108,0x910d83e0,0x94046358]⟩
  | .wrap0 => ⟨2019172,1990340,[0xa9bf7bfd,0x910003fd,0x94000000,0xa8c17bfd,0xd65f03c0],[(6256552,2019180,0x2d000371)],[0xa9bf7bfd,0x910003fd,0x97f9322b,0xa8c17bfd,0xd65f03c0]⟩
  | .phase0 => ⟨205820,206712,[0xa9be6ffc,0xa9017bfd,0x910043fd,0xd12183ff,0xf94003ff,0x9105c3e9,0xf90043e9,0xf90047e8,0xf9004be0,0x391c7bff,0x391c77ff,0x391c7fff,0x52800028,0x391c7be8,0xf9400009,0xd2f00008,0x8b080128,0xd2f0000a,0xeb0a0129,0x9a9f2508,0xb4000048,0x14000008,0xf9404be0,0x39402008,0xb9007fe8,0xb2410be8,0xf90097e8,0x94000000,0x14000010],[(6766568,205928,0x2d003b62)],[0xa9be6ffc,0xa9017bfd,0x910043fd,0xd12183ff,0xf94003ff,0x9105c3e9,0xf90043e9,0xf90047e8,0xf9004be0,0x391c7bff,0x391c77ff,0x391c7fff,0x52800028,0x391c7be8,0xf9400009,0xd2f00008,0x8b080128,0xd2f0000a,0xeb0a0129,0x9a9f2508,0xb4000048,0x14000008,0xf9404be0,0x39402008,0xb9007fe8,0xb2410be8,0xf90097e8,0x94012003,0x14000010]⟩
  | .phase44 => ⟨205996,206888,[0xf9404be0,0x9104a3e1,0x52800508,0xaa0803e2,0x94000000],[(6766544,206012,0x2d0075a9)],[0xf9404be0,0x9104a3e1,0x52800508,0xaa0803e2,0x940e2ed2]⟩
  | .phase236 => ⟨206764,207656,[0xf942a7e8,0xb1000508,0x9a9f07e8,0x37000048,0x14000013],[],[0xf942a7e8,0xb1000508,0x9a9f07e8,0x37000048,0x14000013]⟩
  | .phase259 => ⟨206856,207748,[0xb9407fe8,0xf94043e9,0x911523ea,0x3cc08140,0x3d814520,0x3cc18140,0x3d814920,0x3dc14520,0x3d80ed20,0x3dc14920,0x3d80f120,0x12001d08,0x71002908,0x540001e0,0x14000001],[],[0xb9407fe8,0xf94043e9,0x911523ea,0x3cc08140,0x3d814520,0x3cc18140,0x3d814920,0x3dc14520,0x3d80ed20,0x3dc14920,0x3d80f120,0x12001d08,0x71002908,0x540001e0,0x14000001]⟩
  | .phase287 => ⟨206968,207860,[0xd2800048,0xf2f00008,0xf90353e8,0x14000001,0xf9404be0,0x94000000,0x1400000d],[(6766304,206988,0x2d003b62)],[0xd2800048,0xf2f00008,0xf90353e8,0x14000001,0xf9404be0,0x94011efa,0x1400000d]⟩
  | .phase306 => ⟨207044,207936,[0xf9404be0,0x911a83e1,0x52800508,0xaa0803e2,0x94000000,0xf94043e8,0xf94047e9,0x3dc0ed00,0x3d816100,0x3dc0f100,0x3d816500,0x3dc16100,0x3c808120,0x3dc16500,0x3c818120,0x92800008,0xf9000128,0x395c77e8,0x370000c8,0x14000001,0x391c77ff,0x910783e0,0x94000000,0x14000004,0x910c43e0,0x94000000,0x17fffffa,0x912183ff,0xa9417bfd,0xa8c26ffc,0xd65f03c0],[(6766280,207060,0x2d0075a9),(6766272,207132,0x2d003938),(6766264,207144,0x2d003b52)],[0xf9404be0,0x911a83e1,0x52800508,0xaa0803e2,0x940e2dcc,0xf94043e8,0xf94047e9,0x3dc0ed00,0x3d816100,0x3dc0f100,0x3d816500,0x3dc16100,0x3c808120,0x3dc16500,0x3c818120,0x92800008,0xf9000128,0x395c77e8,0x370000c8,0x14000001,0x391c77ff,0x910783e0,0x94010f8f,0x14000004,0x910c43e0,0x94011d06,0x17fffffa,0x912183ff,0xa9417bfd,0xa8c26ffc,0xd65f03c0]⟩
  | .drop0 => ⟨530576,501744,[0xd10083ff,0xa9017bfd,0x910043fd,0xf90007e0,0xf9400009,0xd2f00008,0x8b080128,0xd2f0000a,0xeb0a0129,0x9a9f2508,0xf1000508,0x54000040,0x14000004,0xf94007e0,0x94000000,0x14000001,0xa9417bfd,0x910083ff,0xd65f03c0],[(6680936,530632,0x2d003b52)],[0xd10083ff,0xa9017bfd,0x910043fd,0xf90007e0,0xf9400009,0xd2f00008,0x8b080128,0xd2f0000a,0xeb0a0129,0x9a9f2508,0xf1000508,0x54000040,0x14000004,0xf94007e0,0x97fffe25,0x14000001,0xa9417bfd,0x910083ff,0xd65f03c0]⟩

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

def caller : Native.Abi.Relation → Block
  | .transfer => .axt581
  | .effect => .effect581

theorem body (r : Native.Abi.Relation) :
    let b := window (caller r)
    b.base = BodyLink.base r .bound+4*581 ∧
    b.live = ((BodyImage.boundWords.map (BodyLink.linked r)).drop 581).take 4 := by
  cases r <;> exact ⟨rfl,rfl⟩

def receiver := boundSP + 0x360
def frame := boundSP - 0x10 - 0x880
def localPhase := frame + 0x6a0

open DecodeObject (Call Scan initial line)

def run (s : Scan) (b : Block) (lo n : Nat) :=
  let d := window b
  ((d.live.drop lo).take n).zipIdx.foldlM (fun a (w,i) => line a (d.base+4*(lo+i)) w) s

/-- Both caller arms pass the Transcript by mutable reference. The
wrapper saves FP/LR, does not change x0 or x8 and calls challenge_owned. -/
def entry (r : Native.Abi.Relation) : Option Scan := do
  let c : Call := ⟨0,boundSP,.dead,.dead,.dead,.dead,.dead⟩
  let (_, [arg]) ← run (initial c,[]) (caller r) 0 4 | none
  let w := window .wrap0
  let [0xa9bf7bfd,0x910003fd,bl,0xa8c17bfd,0xd65f03c0] := w.live | none
  guard (arg.pc = w.base ∧ bl/2^26 = 37 ∧ Link.branch (w.base+8) bl = (window .phase0).base)
  let c := {arg with sp := arg.sp-16}
  run (initial c,[]) .phase0 0 9

def saved (r : Native.Abi.Relation) : Option (Nat × Nat × Nat) := do
  let (s,_) ← entry r
  let .sp p := s.reg 31 | none
  let .sp a := s.mem (p+0x90) | none
  let .sp out := s.mem (p+0x88) | none
  return (p,a,out)

theorem receiver_slot (r : Native.Abi.Relation) :
    saved r = some (frame,receiver,boundSP+0x17e0) := by cases r <;> rfl

/-- Ready supplies its ordinal at byte eight. The selected decode_tape
continuation reloads that saved W register and compares its low byte. -/
def nextPC (ordinal : UInt8) : Option Nat := do
  let a := window .phase0
  let b := window .phase236
  let c := window .phase259
  guard ((a.live.drop 22).take 3 = [0xf9404be0,0x39402008,0xb9007fe8])
  let [0xf942a7e8,0xb1000508,0x9a9f07e8,0x37000048,j] := b.live | none
  guard (j/2^26 = 5 ∧ b.base+4*(4+j%2^26) = c.base)
  guard (c.live.take 11 = [0xb9407fe8,0xf94043e9,0x911523ea,0x3cc08140,0x3d814520,
    0x3cc18140,0x3d814920,0x3dc14520,0x3d80ed20,0x3dc14920,0x3d80f120])
  let [0x12001d08,sub,cond,0x14000001] := c.live.drop 11 | none
  guard (sub &&& 0xffc003ff = 0x71000108 ∧ cond &&& 0xff00001f = 0x54000000 ∧
    cond/32%2^19 < 2^18)
  return if ordinal.toNat = sub/1024%4096 then c.base+4*(13+cond/32%2^19)
    else c.base+4*14

theorem tenth (ordinal : UInt8) :
    nextPC ordinal = some (window .phase287).base ↔ ordinal.toNat = 10 := by
  change some (if ordinal.toNat = 10 then 0x32bf4 else 0x32bbc) = some 0x32bf4 ↔ _
  split <;> simp_all

/-- MOVZ initializes the low halfword. MOVK replaces the selected
16-bit lane and preserves the other three. Both target x8. -/
def immediate (z k : Nat) : Option Nat := do
  guard (z &&& 0xffe0001f = 0xd2800008 ∧ k &&& 0xff80001f = 0xf2800008)
  let val := z/32%65536
  let unit := 2^(16*(k/2^21%4))
  return val - (val/unit%65536)*unit + (k/32%65536)*unit

structure Move where
  value : Nat
  store : Nat
  src : Nat
  dst : Nat
  size : Nat
  deriving Repr, DecidableEq

def decode (r : Native.Abi.Relation) : Option Move := do
  let (s,_) ← entry r
  let .sp p := s.reg 31 | none
  let b := window .phase287
  let [z,k,store,0x14000001,_,_,j] := b.live | none
  let v ← immediate z k
  guard (store &&& 0xffc003ff = 0xf90003e8)
  let addr := p + 8*(store/1024%4096)
  let t := BodyArguments.put (BodyArguments.clobber s) 8 (.num v)
  let (u,[drop]) ← run (t,[]) .phase287 2 4 | none
  let .sp old := drop.x0 | none
  guard (drop.pc = (window .drop0).base ∧ old = receiver ∧
    j/2^26 = 5 ∧ b.base+4*(6+j%2^26) = (window .phase306).base)
  let .num n := u.mem addr | none
  let (_,[c]) ← run (u,[]) .phase306 0 5 | none
  guard (c.pc = 0x3be380)
  let .sp dst := c.x0 | none
  let .sp src := c.x1 | none
  let .num size := c.x2 | none
  return ⟨n,addr,src,dst,size⟩

theorem selected (r : Native.Abi.Relation) :
    decode r = some ⟨LocalRecords.phase,localPhase,localPhase,receiver,40⟩ := by
  cases r <;> decide +kernel

def assign (m : Memory) (x : Move) :=
  copy (ReportMemory.overlay m x.store (DecoderRefinement.writeLE 8 x.value)) x.src x.dst x.size

def replay (r : Native.Abi.Relation) (m : Memory) := (decode r).map (assign m)

theorem stored (r : Native.Abi.Relation) (m : Memory) :
    (replay r m).bind (fun t => ReportDrop.word t receiver) = some LocalRecords.phase := by
  rw [replay,selected,Option.map_some,Option.bind_some]
  refine (HeapWrite.word_iff ..).mpr ⟨by decide,?_⟩
  intro i b hi
  have small : i < 8 := (List.getElem?_eq_some_iff.mp hi).choose
  simp only [assign,copy]
  split
  · rw [Nat.add_sub_cancel_left]
    exact ReportMemory.placed _ _ _ _ _ hi
  · omega

theorem local_record (r : Native.Abi.Relation) (m : Memory) (x : LocalRecords.Blocks) :
    (replay r m).bind (fun t => ReportDrop.word t receiver) = LocalRecords.stack x 0x360 ∧
    ((replay r m).bind (fun t => ReportDrop.word t receiver)).map ReportDrop.dropTape =
      some false := by
  rw [stored]
  exact ⟨rfl,rfl⟩

theorem same_drop :
    (window .drop0).live = ReportDrop.words (window .drop0).base ∧
    ReportDrop.plan 6 (window .drop0).base 0 = [.phase] := by decide +kernel

/-- The entry CBZ selects Ready, with a saved one-byte ordinal.
Only the success continuation of decode_tape reaches nextPC. -/
def ready (m : Memory) : Option Nat := do
  let a := window .phase0
  guard ((a.live.drop 14).take 7 =
    [0xf9400009,0xd2f00008,0x8b080128,0xd2f0000a,0xeb0a0129,0x9a9f2508,0xb4000048])
  let w ← ReportDrop.word m receiver
  guard ((if w ≥ 2^63 then (w+2^63)%2^64 else 1) = 0)
  nextPC (← m (receiver+8))

theorem complete (r : Native.Abi.Relation) (m : Memory)
    (isReady : ReportDrop.word m receiver = some (2^63))
    (ordinal : m (receiver+8) = some 10) :
    ready m = some (window .phase287).base ∧
    (replay r m).bind (fun t => ReportDrop.word t receiver) = some LocalRecords.phase := by
  refine ⟨?_,stored _ _⟩
  simp only [ready,bind,Option.bind_some,isReady,ordinal]
  rfl

theorem unchanged (r : Native.Abi.Relation) (m : Memory)
    (p : Nat) (hi : receiver+40 ≤ p) :
    (replay r m).bind (fun t => ReportDrop.word t p) = ReportDrop.word m p := by
  rw [replay,selected,Option.map_some,Option.bind_some]
  unfold ReportDrop.word
  apply congrArg
  apply DecodeMoves.load_eq
  intro i _
  have low : localPhase+8 ≤ receiver := by decide
  simp only [assign,copy,ReportMemory.overlay]
  split
  · omega
  · split
    · have n : (DecoderRefinement.writeLE 8 LocalRecords.phase).length = 8 := by rfl
      omega
    · rfl

/-- At the phase move, the Arc pointer at offset 40 and its strong
count survive. Only those existing words are required for the native
classifier. Its phase word follows from the constructor. -/
theorem release (r : Native.Abi.Relation) (m : Memory) (x : LocalRecords.Blocks) (n : Nat)
    (fit : LocalRecords.Fits x n) (ptr : ReportDrop.word m (receiver+40) = some x.arc)
    (count : ReportDrop.word m x.arc = some 2) :
    (replay r m).bind (fun t => ReportDrop.classify t 0x7a67c receiver) =
      some (.release x.arc 2) := by
  have phase := stored r m
  have arc := (unchanged r m _ (Nat.le_refl _ : receiver+40 ≤ receiver+40)).trans ptr
  have low : receiver+80 ≤ BodyArguments.entrySP := by decide
  have high := fit.arc.1
  have strong := (unchanged r m x.arc (by omega)).trans count
  have align := fit.arc.2.1
  have bounded := fit.arc.2.2
  have area : ReturnBytes.Apart receiver 80 x.arc 8 := .inl (by omega)
  have pos : 0 < BodyArguments.entrySP := by decide
  have valid : 2 ≤ 2 ∧ 2 < 2^64 ∧ 0 < x.arc ∧ x.arc%8 = 0 ∧ x.arc+8 ≤ 2^64 ∧
      receiver+80 ≤ 2^64 ∧ ReturnBytes.Apart receiver 80 x.arc 8 :=
    ⟨by decide,by decide,by omega,align,by omega,by omega,area⟩
  cases img : replay r m with
  | none => rw [img] at phase; contradiction
  | some t =>
    rw [img,Option.bind_some] at phase arc strong
    have clean : ReportDrop.dropTape LocalRecords.phase = false := rfl
    simp only [Option.bind_some,ReportDrop.classify,ReportDrop.recipes.2.2.2.2,phase,arc,
      strong,clean,decide_eq_true valid,bind]
    rfl
end Fastpq.Security.PhaseImage
