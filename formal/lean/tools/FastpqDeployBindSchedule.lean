import FastpqDeployHashCompute

/-! Observe the short SHA updates and padding at the BL instructions.
A destination in update is relative to the context, and the source is
relative to the current input. Padding uses offsets from its callee SP.
The source of bzero is absent. The zero-length calls remain observable. -/
namespace Fastpq.Security.DeployBind
open NoritoProof (Bytes)
open WideStack (Stack)
open DeployReloc (updateEntry update)
open DeployHash (padEntry pad copy zero)
open ChallengeMachine (push pending)
open SignatureInput
set_option maxRecDepth 36000
set_option maxHeartbeats 2400000

structure Dispatch where
  base : Nat
  site : Nat
  dst : Nat
  src : Option Nat
  len : Nat
  target : Nat
  deriving DecidableEq

def Dispatch.link (q : Dispatch) (slide : Nat) := slide + q.base + 4*(q.site+1)
def Dispatch.raw (q : Dispatch) :=
  (if q.base = updateEntry then update else pad)[q.site]?

def initial : List Dispatch := [⟨updateEntry,64,64,some 0,32,copy⟩]
def later (n : Nat) : List Dispatch :=
  [⟨updateEntry,27,64+n,some 0,32,copy⟩,⟨updateEntry,64,64,some 32,0,copy⟩]
def finish : List Dispatch :=
  [⟨padEntry,23,ContextPad.buffer+97,none,15,zero⟩,
   ⟨padEntry,27,ContextPad.buffer+112,some ContextPad.trailer,16,copy⟩]
def imports := initial ++ later 32 ++ later 64 ++ finish

/-- Check the link and continuation actually left by each normalized
BL step. The branch proof below checks every recorded target against the
deployed opcode. Only the bzero call consumes its length in X1. -/
def observe (base ref site op x0 x1 x2 pc lr : Nat) (acc : List Dispatch) :=
  if op / 2^26 = 37 then
    let good := decide (pc = site+1 ∧ lr = ref+4*(site+1))
    let call : Dispatch := if op = 0x940ab36c then
        ⟨base,site,x0,none,x1,if good then zero else 0⟩
      else ⟨base,site,x0,some x1,x2,if good then copy else 0⟩
    acc ++ [call]
  else acc

def updates (src : Bytes) (lost : Nat → ContextUpdate.Scratch) (r : ContextUpdate.CPU)
    (acc : List Dispatch) : Nat → Option (List Dispatch)
  | 0 => none
  | fuel+1 => do
    let op ← ContextUpdate.text[r.pc]?
    if op = 0xd65f03c0 then return acc
    let t ← ContextUpdate.step src 32 lost r op
    let q := observe updateEntry ContextUpdate.entry r.pc op r.x0 r.v.x1 r.v.x2 t.pc t.s.x30 acc
    updates src lost t q fuel

def padding (suffix : Bytes) (r : ContextPad.CPU) (acc : List Dispatch) : Nat → Option (List Dispatch)
  | 0 => do guard r.returned.isSome; return acc
  | fuel+1 => do
    guard r.returned.isNone
    let op ← ContextPad.text[r.pc]?
    let t ← ContextPad.step suffix 16 r op
    let q := observe padEntry ContextPad.entry r.pc op r.x0 r.x1 r.x2 t.pc t.saved.x30 acc
    padding suffix t q fuel

private theorem tick (op : Nat) (src : Bytes) (lost : Nat → ContextUpdate.Scratch)
    (r : ContextUpdate.CPU) (acc : List Dispatch) (n : Nat)
    (fetched : ContextUpdate.text[r.pc]? = some op) (next : op ≠ 0xd65f03c0) :
    updates src lost r acc (n+1) =
      ((ContextUpdate.step src 32 lost r op).bind fun t =>
        updates src lost t (observe updateEntry ContextUpdate.entry r.pc op r.x0 r.v.x1 r.v.x2
          t.pc t.s.x30 acc) n) := by
  rw [updates,fetched]
  simp only [Option.bind_eq_bind,Option.bind_some,next,↓reduceIte] <;> rfl

local macro "march " : tactic => `(tactic| (
  rw [tick _ _ _ _ _ _ (by rfl) (by decide)]
  simp +decide only [ContextUpdate.step,ContextUpdate.start,ContextUpdate.bl,
    Option.bind_some,Option.bind_eq_bind,guard,pure,Pure.pure,↓reduceIte,
    Nat.reduceAdd,Nat.reduceSub,Nat.reducePow,Nat.reduceMod,Nat.reduceAnd,Nat.reduceOr,
    Nat.reduceMul]))

private theorem first (buf src : Bytes) (lost : Nat → ContextUpdate.Scratch) :
    updates src lost (ContextUpdate.start ⟨List.replicate 64 0,buf,0,0⟩ {} 32) [] 50 =
      some initial := by
  iterate 32 march
  rfl

private theorem second (buf src : Bytes) (lost : Nat → ContextUpdate.Scratch) :
    updates src lost (ContextUpdate.start ⟨List.replicate 64 0,buf,32,0⟩ {} 32) [] 50 =
      some (later 32) := by
  iterate 49 march
  rfl

private theorem third (buf src : Bytes) (lost : Nat → ContextUpdate.Scratch) :
    updates src lost (ContextUpdate.start ⟨List.replicate 64 0,buf,64,0⟩ {} 32) [] 50 =
      some (later 64) := by
  iterate 49 march
  rfl

private theorem last (buf suffix : Bytes) (lost : Nat → ContextPad.Scratch) :
    padding suffix {buf, used := 96, x2 := 16, saved := {}, clobber := lost} [] 50 =
      some finish := by rfl

def scan (m : Bytes × Nat) (input : Bytes) :=
  updates input (fun _ => {}) (ContextUpdate.start
    ⟨List.replicate 64 0,m.1,m.2,0⟩ {} input.length) [] 50

/-- Run the observers on the states passed through feed and finalize.
Each next input uses the actual result of the preceding push. -/
def callsSeen (s : Stack) (r key msg : Bytes) : Option (List Dispatch) := do
  let seed := ChallengeLink.ivBytes
  let a := ChallengeProgram.beginFrame s seed
  let l ← scan a r
  let b ← push ContextUpdate.text a r
  let m ← scan b key
  let c ← push ContextUpdate.text b key
  let n ← scan c msg
  let d ← push ContextUpdate.text c msg
  let f := ChallengeProgram.finishFrame s seed d.1 d.2
  let p ← padding f.trailer {buf := f.buf, used := f.used, x2 := f.trailer.length, saved := {}, clobber := fun _ => {}} [] 50
  return l ++ m ++ n ++ p

private theorem observed (s : Stack) (r key msg : Bytes) (hr : r.length = 32)
    (hk : key.length = 32) (hm : msg.length = 32) :
    callsSeen s r key msg = some imports := by
  have start : ChallengeProgram.beginFrame s ChallengeLink.ivBytes = pending [] :=
    ChallengeProgram.begin_eq s
  have one := ChallengeMachine.advance [] r (.inl rfl) hr
  rw [List.nil_append] at one
  have two := ChallengeMachine.advance r key (.inr (.inl hr)) hk
  have three := ChallengeMachine.advance (r++key) msg (.inr (.inr (by simp [hr,hk]))) hm
  have a : scan (pending []) r = some initial := by
    unfold scan; rw [hr]; exact first _ _ _
  have b : scan (pending r) key = some (later 32) := by
    unfold scan; rw [hk,show (pending r).2 = 32 from hr]; exact second _ _ _
  have c : scan (pending (r++key)) msg = some (later 64) := by
    unfold scan; rw [hm,show (pending (r++key)).2 = 64 by simp [pending,hr,hk]]
    exact third _ _ _
  have width : (r ++ key ++ msg).length = 96 := by simp [hr,hk,hm]
  have size : (pending (r ++ key ++ msg)).1.length = 128 := by simp [pending,hr,hk,hm]
  have n : (pending (r ++ key ++ msg)).2 = 96 := width
  have tail : (DecoderRefinement.writeLE 16 768).reverse.length = 16 := rfl
  simp only [callsSeen,start,a,one,b,two,c,three,n,ChallengeProgram.finish_eq s _ size,tail,last,
    bind,Option.bind_some]
  rfl

def Branch (q : Dispatch) (slide : Nat) : Prop :=
  ∃ w, q.raw = some w ∧ w / 2^26 = 37 ∧
    GuardControl.target (slide + q.base + 4*q.site) w = slide+q.target ∧
    q.link slide = slide + q.base + 4*q.site + 4

private theorem decoded (slide : Nat) (q : Dispatch) (hq : q ∈ imports) : Branch q slide := by
  have all : ∀ t ∈ imports, 2^28 ≤ t.base ∧
      (t.raw.map (fun w => (w / 2^26, GuardControl.target (t.base + 4*t.site) w))) =
        some (37,t.target) := by decide +kernel
  obtain ⟨bound,read⟩ := all q hq
  cases found : q.raw with
  | none => rw [found] at read; contradiction
  | some w =>
    rw [found,Option.map_some,Option.some.injEq,Prod.mk.injEq] at read
    refine ⟨w,found,read.1,?_,?_⟩
    · rw [Nat.add_assoc,GuardControl.shifted _ _ _ (by omega),read.2]
    · unfold Dispatch.link; omega

structure Schedule (s : Stack) (r key msg : Bytes) (slide : Nat) : Prop where
  seen : callsSeen s r key msg = some imports
  sites : ∀ q ∈ imports, q.target = copy ∨ q.target = zero
  branches : ∀ q ∈ imports, Branch q slide
  fed : ChallengeMachine.feed ContextUpdate.text ContextUpdate.text ContextUpdate.text s
    ChallengeLink.ivBytes r key msg = some (pending (r ++ key ++ msg))
  padded : ChallengeMachine.finalize ContextPad.text s ChallengeLink.ivBytes (pending (r ++ key ++ msg)) =
    some (Sha.iv,Sha.pad (r ++ key ++ msg))

theorem schedule (s : Stack) (r key msg : Bytes) (hr : r.length = 32)
    (hk : key.length = 32) (hm : msg.length = 32) (slide : Nat) :
    Schedule s r key msg slide :=
  ⟨observed s r key msg hr hk hm,by decide +kernel,decoded slide,
   ChallengeMachine.fed s r key msg hr hk hm,ChallengeMachine.padded s _ (by simp [hr,hk,hm])⟩

#print axioms schedule
end Fastpq.Security.DeployBind
