import FastpqGuardLeafFrame
import FastpqGuardRootCall

/-! Decode the two products and one square in strict_point::sqrt.
The second product runs only after the correction comparison. All
three calls borrow the same pair of live root pointers in X19:X20. -/
namespace Fastpq.Security.GuardLeafSite
open GuardText (rootEntry root correctionEntry)
open GuardSave (Bank CPU set)
open GuardLeafFrame (Helper)
open GuardRootCall (Context)
open WideStack (Stack)
set_option maxRecDepth 16384
set_option maxHeartbeats 180000

inductive Site where
  | candidate | square | correction
  deriving DecidableEq, Repr

def kind : Site → Helper
  | .square => .squareN
  | _ => .product

def index : Site → Nat
  | .candidate => 16
  | .square => 24
  | .correction => 101

def pc (slide : Nat) (site : Site) := slide+rootEntry+4*index site
def link (slide : Nat) (site : Site) := pc slide site+4

/-- Operands in execution order. The literal load is ADRP followed by
ADD, and the destination X8 comes from X19 in the correction path. -/
inductive Op where
  | stack (d n : Nat)
  | mov (d a : Nat)
  | add (d a n : Nat)
  | imm (d n : Nat)
  | literal (d i : Nat)
  deriving DecidableEq

def decode (ws : List Nat) (site : Site) : Option (List Op × Nat) := do
  let i := index site
  let w ← ws[i]?
  guard (w/2^26 == 37)
  let a ← ws[i-3]?
  let b ← ws[i-2]?
  let d ← ws[i-1]?
  match site with
  | .candidate =>
    let some (.addSP ra ka) := GuardSave.decode a | none
    let some (.addSP rb kb) := GuardSave.decode b | none
    let some (.mov rd src) := GuardSave.decode d | none
    return ([.stack ra ka,.stack rb kb,.mov rd src],w)
  | .square =>
    let some (.addSP ra ka) := GuardSave.decode a | none
    let some (.addSP rb kb) := GuardSave.decode b | none
    guard (d/2^21 == 0x52800000/2^21)
    return ([.stack ra ka,.stack rb kb,.imm (d%32) (d/32%65536)],w)
  | .correction =>
    let p ← ws[i-4]?
    guard (p/2^31 == 1 && p/2^24%32 == 16 && a/2^22 == 0x91000000/2^22)
    guard (p%32 == a/32%32 && a%32 == p%32)
    guard (GuardControl.address 0 rootEntry ws (i-4) 1 == correctionEntry)
    guard (b/2^22 == 0x91000000/2^22)
    let some (.addSP rd kd) := GuardSave.decode d | none
    return ([.literal (p%32) (i-4),.add (b%32) (b/32%32) (b/1024%4096),.stack rd kd],w)

def program : Site → List Op
  | .candidate => [.stack 8 0,.stack 0 40,.mov 1 20]
  | .square => [.stack 0 40,.stack 1 80,.imm 2 1]
  | .correction => [.literal 1 97,.add 8 19 8,.stack 0 0]

def branch : Site → Nat
  | .candidate => 0x97f4343d
  | .square => 0x97f19f63
  | .correction => 0x97f433e8

theorem decoded (site : Site) : decode root site = some (program site,branch site) := by
  cases site <;> rfl

theorem target (slide : Nat) (site : Site) :
    GuardControl.target (pc slide site) (branch site) = slide+GuardLeafFrame.entry (kind site) := by
  have dest : GuardControl.target (rootEntry+4*index site) (branch site) =
      GuardLeafFrame.entry (kind site) := by cases site <;> decide +kernel
  rw [pc,Nat.add_assoc,GuardControl.shifted _ _ _ (by unfold rootEntry;omega),dest]

def step (origin slide : Nat) (r : Bank) : Op → Bank
  | .stack d n => set r d (origin+80+n).toUInt64
  | .mov d a => set r d (r a)
  | .add d a n => set r d ((r a).toNat+n).toUInt64
  | .imm d n => set r d n.toUInt64
  | .literal d i => set r d (GuardControl.address slide rootEntry root i 1).toUInt64

def issue (c : Context) (site : Site) (s : Stack) (r : Bank) : Option CPU :=
  (decode root site).map fun (ops,w) =>
    ⟨c.origin+80,GuardControl.target (pc c.slide site) w,
      set (ops.foldl (step c.origin c.slide) r) 30 (link c.slide site).toUInt64,s⟩

def args (c : Context) (site : Site) (r : Bank) :=
  set ((program site).foldl (step c.origin c.slide) r) 30 (link c.slide site).toUInt64

theorem issued (c : Context) (site : Site) (s : Stack) (r : Bank) :
    issue c site s r = some ⟨c.origin+80,c.slide+GuardLeafFrame.entry (kind site),
      args c site r,s⟩ := by
  simp only [issue,decoded,Option.map_some,target,args]

def Live (c : Context) (arg : Nat) (r : Bank) : Prop :=
  r 19 = (c.origin+608).toUInt64 ∧ r 20 = (c.origin+arg).toUInt64

theorem active (c : Context) (arg : Nat) : Live c arg (GuardRootCall.active c arg) :=
  ⟨rfl,rfl⟩

theorem retained (c : Context) (arg : Nat) (site : Site) (r : Bank) (h : Live c arg r) :
    Live c arg (args c site r) := by
  cases site <;> exact ⟨h.1,h.2⟩

def Operands (c : Context) (arg : Nat) (r : Bank) : Site → Prop
  | .candidate => (r 8).toNat = c.origin+80 ∧ (r 0).toNat = c.origin+120 ∧
      (r 1).toNat = c.origin+arg
  | .square => (r 0).toNat = c.origin+120 ∧ (r 1).toNat = c.origin+160 ∧ r 2 = 1
  | .correction => (r 8).toNat = c.origin+616 ∧ (r 0).toNat = c.origin+80 ∧
      (r 1).toNat = c.slide+correctionEntry

private theorem address (n : Nat) (h : n < 2^64) : n.toUInt64.toNat = n := by
  rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt h]

theorem pointers (c : Context) (arg : Nat) (site : Site) (r : Bank) (h : Live c arg r)
    (whereAt : arg = 744 ∨ arg = 664) (room : c.origin+896 < 2^64) (v : ScalarLink.Valid c.slide) :
    Operands c arg (args c site r) site ∧
    (args c site r 30).toNat = link c.slide site := by
  have lit := GuardControl.relocated v rootEntry root 97 1 correctionEntry (by decide +kernel)
  have high := v.2
  unfold ScalarLink.base ScalarLink.span at high
  have good : c.slide+correctionEntry < 2^64 := by unfold correctionEntry;omega
  have fits : link c.slide site < 2^64 := by
    cases site <;> simp only [link,pc,rootEntry,index] <;> omega
  refine ⟨?_,address _ fits⟩
  cases site <;> simp (disch := omega) only [Operands,args,program,List.foldl_cons,List.foldl_nil,
    step,GuardSave.set,Nat.reduceEqDiff,↓reduceIte,h.1,h.2,lit,address,Nat.add_zero,Nat.add_assoc,
    Nat.reduceAdd,true_and] <;> rfl

structure Checked : Prop where
  code : ∀ site, decode root site = some (program site,branch site)
  bl : ∀ c site s r, issue c site s r =
    some ⟨c.origin+80,c.slide+GuardLeafFrame.entry (kind site),args c site r,s⟩
  live : ∀ c arg, Live c arg (GuardRootCall.active c arg)
  kept : ∀ c arg site r, Live c arg r → Live c arg (args c site r)
  calls : ∀ c arg site r, Live c arg r → (arg = 744 ∨ arg = 664) →
    c.origin+896 < 2^64 → ScalarLink.Valid c.slide →
    Operands c arg (args c site r) site ∧ (args c site r 30).toNat = link c.slide site

theorem checked : Checked := ⟨decoded,issued,active,retained,pointers⟩

end Fastpq.Security.GuardLeafSite
