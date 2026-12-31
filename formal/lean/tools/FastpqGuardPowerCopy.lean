import FastpqGuardPowerCaller

/-! The four arm64 words immediately preceding each argument setup.
LDP and STP move two Q registers. LDR (or LDUR) and STR move the last
little-endian X8 word. The scalar load observes the memory *after* STP.
The intermediate X8 is overwritten by both call setups. -/
namespace Fastpq.Security.GuardPowerCopy
open GuardPowerCaller (Site words entry start issue parameters frame input)
open WideStack (Stack get put)
open GuardSave (CPU Bank set)
open DecoderRefinement (writeLE)
open ChallengeStack (word)
set_option maxRecDepth 16384
set_option maxHeartbeats 950000

inductive Address where
  | plus (n off : Nat)
  | minus (n off : Nat)
  deriving DecidableEq, Repr

def base (sp : Nat) (r : Bank) (n : Nat) : Nat :=
  if n = 31 then sp else (r n).toNat

def atAddr (sp : Nat) (r : Bank) : Address → Nat
  | .plus n off => base sp r n + off
  | .minus n off => base sp r n - off

/-- Match LDP/STP Q0,Q1 signed offset mode, retaining imm7's sign. -/
def pair (load : Bool) (w : Nat) : Option Address := do
  guard (w/2^22 = (if load then 0x2b5 else 0x2b4) ∧ w%32 = 0 ∧ w/1024%32 = 1)
  let n := w/32%32
  let k := w/32768%128
  return if k < 64 then .plus n (16*k) else .minus n (16*(128-k))

/-- LDR X8, unsigned scaled offset, or LDUR X8, signed unscaled offset. -/
def scalar (w : Nat) : Option Address := do
  guard (w%32 = 8)
  let n := w/32%32
  if w/2^22 = 0x3e5 then return .plus n (8*(w/1024%4096))
  guard (w/2^21 = 0x7c2 ∧ w/1024%4 = 0)
  let k := w/4096%512
  return if k < 256 then .plus n k else .minus n (512-k)

/-- STR X8, unsigned scaled offset. -/
def sink (w : Nat) : Option Address := do
  guard (w%32 = 8 ∧ w/2^22 = 0x3e4)
  return .plus (w/32%32) (8*(w/1024%4096))

structure Plan where
  pairSrc : Address
  pairDst : Address
  scalarSrc : Address
  scalarDst : Address
  deriving DecidableEq, Repr

def decode : List Nat → Option Plan
  | [a,b,c,d] => do return ⟨← pair true a,← pair false b,← scalar c,← sink d⟩
  | _ => none

def code (k : Site) := ((words k).drop (start k-4)).take 4

def plan : Site → Plan
  | .root => ⟨.plus 1 0,.plus 31 80,.plus 1 32,.plus 31 112⟩
  | .strict => ⟨.plus 20 256,.plus 20 48,.minus 29 224,.plus 31 368⟩

theorem sites (k : Site) : decode (code k) = some (plan k) := by cases k <;> rfl

def source (k : Site) (sp : Nat) (r : Bank) :=
  match k with
  | .root => (r 1).toNat
  | .strict => sp+544

/-- Only the last eight source bytes must survive the first store.
The root copy can, for example, have equal source and destination. -/
def Ready (k : Site) (sp : Nat) (r : Bank) : Prop :=
  match k with
  | .root =>
    (r 1).toNat+40 ≤ 2^64 ∧ ((r 1).toNat+40 ≤ sp+80 ∨ sp+112 ≤ (r 1).toNat+32)
  | .strict => r 20 = (sp+288).toUInt64 ∧ r 29 = (sp+800).toUInt64

structure Layout (k : Site) (sp : Nat) (r : Bank) : Prop where
  a : atAddr sp r (plan k).pairSrc = source k sp r
  b : atAddr sp r (plan k).pairDst = sp+input k
  c : atAddr sp r (plan k).scalarSrc = source k sp r+32
  d : atAddr sp r (plan k).scalarDst = sp+input k+32
  lo : k = .strict → 224 ≤ (r 29).toNat
  src : source k sp r+40 ≤ 2^64
  dst : sp+input k+40 ≤ 2^64
  safe : source k sp r+40 ≤ sp+input k ∨ sp+input k+32 ≤ source k sp r+32

theorem layout (k : Site) (sp : Nat) (r : Bank) (room : sp+frame k < 2^64)
    (ready : Ready k sp r) : Layout k sp r := by
  cases k with
  | root =>
    change sp+224 < 2^64 at room
    exact ⟨rfl,rfl,rfl,rfl,(by intro h; cases h),ready.1,(by change sp+80+40 ≤ _; omega),ready.2⟩
  | strict =>
    change sp+816 < 2^64 at room
    have exactAddr (x : Nat) (h : x < 2^64) : x.toUInt64.toNat = x := by
      rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt h]
    have h20 := (congrArg UInt64.toNat ready.1).trans (exactAddr (sp+288) (by omega))
    have h29 := (congrArg UInt64.toNat ready.2).trans (exactAddr (sp+800) (by omega))
    constructor <;> simp only [atAddr,base,plan,source,input,
      show (29 : Nat) ≠ 31 by decide,show (20 : Nat) ≠ 31 by decide,↓reduceIte,h20,h29] <;> omega

def execute (t : CPU) (p : Plan) : CPU :=
  let addr := atAddr t.sp t.reg
  let q0 := get t.mem (addr p.pairSrc) 16
  let q1 := get t.mem (addr p.pairSrc+16) 16
  let m := put (put t.mem (addr p.pairDst) q0) (addr p.pairDst+16) q1
  let x8 := word m (addr p.scalarSrc)
  ⟨t.sp,t.pc+16,set t.reg 8 x8,put m (addr p.scalarDst) (writeLE 8 x8.toNat)⟩

def run (k : Site) (s : Stack) (sp slide : Nat) (r : Bank) :=
  (decode (code k)).map (execute ⟨sp,slide+entry k+4*(start k-4),r,s⟩)

def invoke (k : Site) (s : Stack) (sp slide : Nat) (r : Bank) : Option CPU := do
  let t ← run k s sp slide r
  guard (t.pc = slide+entry k+4*start k)
  issue k t.mem t.sp slide t.reg

theorem memory (s : Stack) (src dst : Nat)
    (h : src+40 ≤ dst ∨ dst+32 ≤ src+32) :
    let m := put (put s dst (get s src 16)) (dst+16) (get s (src+16) 16)
    let x := word m (src+32)
    x = word s (src+32) ∧ put m (dst+32) (writeLE 8 x.toNat) = put s dst (get s src 40) := by
  have same : get (put s dst (get s src 32)) (src+32) 8 = get s (src+32) 8 :=
    AffineFrame.apart _ _ _ _ _ (by rw [KeyStoreOps.width];omega)
  have hw := CompactFields.write_little (get s (src+32) 8)
  rw [KeyStoreOps.width] at hw
  have bytes : writeLE 8 (word s (src+32)).toNat = get s (src+32) 8 := by
    rw [ChallengeStack.word,Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt hw.2,hw.1]
  have joined : get s src 32 ++ get s (src+32) 8 = get s src 40 := by
    unfold WideStack.get
    rw [show 40 = 32+8 by decide,List.range_add,List.map_append,List.map_map]
    simp only [Function.comp_def,Nat.add_assoc]
  have store := (KeyStoreOps.adjacent s dst (get s src 32) (get s (src+32) 8)).1
  rw [KeyStoreOps.width,joined] at store
  have copiedWord : word (put s dst (get s src 32)) (src+32) = word s (src+32) := by
    rw [ChallengeStack.word,same]
    rfl
  simp only [(KeyStoreOps.halves s s src dst).1,copiedWord,bytes,store,and_self]

theorem transferred (k : Site) (s : Stack) (sp slide : Nat) (r : Bank)
    (room : sp+frame k < 2^64) (ready : Ready k sp r) :
    run k s sp slide r =
      some ⟨sp,slide+entry k+4*start k,set r 8 (word s (source k sp r+32)),
        put s (sp+input k) (get s (source k sp r) 40)⟩ := by
  have l := layout k sp r room ready
  have effect := memory s (source k sp r) (sp+input k) l.safe
  have pc : slide+entry k+4*(start k-4)+16 = slide+entry k+4*start k := by
    cases k <;> simp only [start] <;> omega
  simp only [run,sites,Option.map_some,execute,l.a,l.b,l.c,l.d,pc]
  rw [effect.2,effect.1]

private theorem clobber (k : Site) (r : Bank) (v : UInt64) (sp slide : Nat) :
    parameters k (set r 8 v) sp slide = parameters k r sp slide := by
  funext i
  simp only [parameters,GuardSave.set]
  split <;> first | rfl | split <;> first | rfl | split <;> rfl

theorem copied (k : Site) (s : Stack) (sp slide : Nat) (r : Bank)
    (room : sp+frame k < 2^64) (ready : Ready k sp r) :
    invoke k s sp slide r =
      some ⟨sp,slide+DeployWords.pow58Entry,parameters k r sp slide,
        put s (sp+input k) (get s (source k sp r) 40)⟩ := by
  have fp : k = .strict → set r 8 (word s (source k sp r+32)) 29 = (sp+800).toUInt64 := by
    rintro rfl
    exact ready.2
  rw [invoke,transferred k s sp slide r room ready]
  simp only [bind,Option.bind_some,guard,↓reduceIte,pure]
  rw [GuardPowerCaller.issued _ _ _ _ _ fp,clobber]

theorem read (k : Site) (s : Stack) (sp : Nat) (r : Bank) :
    GuardPre.read (put s (sp+input k) (get s (source k sp r) 40)) (sp+input k) =
      GuardPre.read s (source k sp r) := by
  rw [GuardPre.read,AffineFrame.read _ _ _ _ (KeyStoreOps.width ..)]
  rfl

/-- Word 11 belongs to the strict fall-through path after the first
conditional branch. A caller path reaching the copy must preserve these
two registers or establish the same values again. -/
def strictSetup (s : Stack) (sp slide : Nat) (r : Bank) : Option CPU :=
  GuardSave.run ⟨sp,slide+DeployWords.strictEntry+4*11,r,s⟩
    ((DeployWords.strict.drop 11).take 1)

set_option maxHeartbeats 95000

theorem strictReady (s : Stack) (sp slide : Nat) (r : Bank)
    (fp : r 29 = (sp+800).toUInt64) :
    strictSetup s sp slide r =
      some ⟨sp,slide+DeployWords.strictEntry+4*12,set r 20 (sp+288).toUInt64,s⟩ ∧
    Ready .strict sp (set r 20 (sp+288).toUInt64) := by
  have site : ((DeployWords.strict.drop 11).take 1).mapM GuardSave.decode =
      some [.addSP 20 288] := rfl
  refine ⟨?_,rfl,fp⟩
  rw [strictSetup,GuardSave.run,site]
  rfl

def rootRegs (r : Bank) (sp : Nat) :=
  set (set (GuardPowerCaller.started .root r sp) 20 (r 1)) 19 (r 0)

def moves (a : CPU) :=
  GuardSave.run a ((DeployWords.root.drop 4).take 2)

theorem moved (s : Stack) (sp slide : Nat) (r : Bank) :
    moves ⟨sp,slide+DeployWords.rootEntry+16,GuardPowerCaller.started .root r sp,s⟩ =
      some ⟨sp,slide+DeployWords.rootEntry+24,rootRegs r sp,s⟩ := by
  have site : ((DeployWords.root.drop 4).take 2).mapM GuardSave.decode =
      some [.mov 20 1,.mov 19 0] := rfl
  rw [moves,GuardSave.run,site]
  rfl

/-- Root words 0 through 12 inclusive. The source at the incoming X1
lies in the upper caller, beyond the two pairs saved by root. -/
def rootCall (s : Stack) (sp slide : Nat) (r : Bank) : Option CPU := do
  let a ← GuardPowerCaller.enter .root s sp slide r
  let b ← moves a
  invoke .root b.mem b.sp slide b.reg

private theorem chain {α β γ : Type} {u : Option α} {f : α → Option β}
    {g : β → Option γ} {a : α} {b : β} {c : γ}
    (x : u = some a) (y : f a = some b) (z : g b = some c) :
    (u >>= fun v => f v >>= g) = some c := by rw [x]; simp only [bind,Option.bind_some,y];exact z

theorem rootCalled (s : Stack) (sp slide : Nat) (r : Bank)
    (room : sp+224 < 2^64) (above : sp+224 ≤ (r 1).toNat)
    (fits : (r 1).toNat+40 ≤ 2^64) :
    rootCall s sp slide r =
      some ⟨sp,slide+DeployWords.pow58Entry,parameters .root (rootRegs r sp) sp slide,
        put (GuardPowerCaller.save .root s sp r) (sp+80) (get s (r 1).toNat 40)⟩ := by
  have src : source .root sp (rootRegs r sp) = (r 1).toNat := rfl
  have ready : Ready .root sp (rootRegs r sp) := by
    refine ⟨fits,.inr ?_⟩
    change sp+112 ≤ (r 1).toNat+32
    omega
  have unchanged : get (GuardPowerCaller.save .root s sp r) (r 1).toNat 40 =
      get s (r 1).toNat 40 := by
    apply List.map_congr_left
    intro j _
    exact GuardPowerCaller.outside .root s sp r ((r 1).toNat+j)
      (.inr (Nat.le_trans above (Nat.le_add_right _ _)))
  have a : GuardPowerCaller.enter .root s sp slide r =
      some ⟨sp,slide+DeployWords.rootEntry+16,GuardPowerCaller.started .root r sp,
        GuardPowerCaller.save .root s sp r⟩ := GuardPowerCaller.entered .root s sp slide r
  have c := copied .root (GuardPowerCaller.save .root s sp r) sp slide (rootRegs r sp) room ready
  rw [src,unchanged] at c
  have step := chain (f := moves) (g := fun b : CPU => invoke .root b.mem b.sp slide b.reg)
    (c := CPU.mk sp (slide+DeployWords.pow58Entry) (parameters .root (rootRegs r sp) sp slide)
      (put (GuardPowerCaller.save .root s sp r) (sp+input .root) (get s (r 1).toNat 40)))
    a (moved (GuardPowerCaller.save .root s sp r) sp slide r) c
  exact step

#print axioms sites
#print axioms layout
#print axioms memory
#print axioms transferred
#print axioms copied
#print axioms read
#print axioms strictReady
#print axioms moved
#print axioms rootCalled
end Fastpq.Security.GuardPowerCopy
