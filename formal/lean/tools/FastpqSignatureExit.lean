import FastpqGroupEquation
import FastpqAffineMachine
import FastpqGroupRecode
import FastpqKeyMachine
import FastpqBorrowedCall

/-! The borrowed verification path after public key validation. Preserve the
short-circuit order of the length, identity and scalar checks. The group
calculation is a thunk, so none of these rejection paths needs a point.
The signed-window evaluator uses the mapped call schedule and the
field blocks, including the ten inversion rounds. TODO: prove that the
byte-level memory operations implement the field-slot model. -/
namespace Fastpq.Security.SignatureExit
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack)
open NoritoProof (Bytes)
open SignatureInput (Point order compress)
open DecoderRefinement (little writeLE)
set_option maxRecDepth 16384
set_option maxHeartbeats 800000

def gate (adapter : List Nat) (sig : Bytes) (next : Unit → Option UInt64) : Option UInt64 :=
  if adapter[16]? = some (0xf10002ff + 64*1024) ∧ adapter[17]? = some 0x540002c1 ∧
      adapter[39]? = some 0x92800000 then
    if sig.length = 64 then
      (BorrowedKey.identity adapter sig).bind fun skip =>
        if skip then some 0xffffffffffffffff else next ()
    else some 0xffffffffffffffff
  else none

def run (m : Process) (slide : Nat) (a : Caller) (s t : Stack) (lr : UInt64)
    (sig : Bytes) (compute : Unit → Option Point) : Option UInt64 :=
  (ContextLink.words m (slide+BorrowedLink.entry) 66).bind fun adapter =>
    gate adapter sig fun _ => BorrowedCall.dispatch m slide a s t lr sig compute

private theorem gate_eq (sig : Bytes) (next : Unit → Option UInt64) :
    gate BorrowedLink.borrowed sig next =
      if sig.length ≠ 64 then some 0xffffffffffffffff
      else if sig.take 32 = writeLE 32 1 then some 0xffffffffffffffff
      else next () := by
  have eq : BorrowedLink.borrowed[16]? = some (0xf10002ff+64*1024) ∧
      BorrowedLink.borrowed[17]? = some 0x540002c1 ∧
      BorrowedLink.borrowed[39]? = some 0x92800000 := by decide +kernel
  by_cases n : sig.length = 64
  · simp only [gate,eq,and_self,ne_eq,n,not_true_eq_false,↓reduceIte,BorrowedKey.identity_eq sig n,
      Option.bind_some,decide_eq_true_eq]
  · simp only [gate,eq,and_self,ne_eq,n,not_false_eq_true,↓reduceIte]

variable {m : Process} {slide : Nat}
private theorem sequence (h : BorrowedLink.Mapped m slide) (v : ScalarLink.Valid slide)
    (a : Caller) (s t : Stack) (lr : UInt64) (sig : Bytes) (compute : Unit → Option Point) :
    run m slide a s t lr sig compute =
      if sig.length ≠ 64 then some 0xffffffffffffffff
      else if sig.take 32 = writeLE 32 1 then some 0xffffffffffffffff
      else BorrowedCall.dispatch m slide a s t lr sig compute := by
  rw [run,(BorrowedLink.code h v).1,Option.bind_some,gate_eq]

theorem decision (h : BorrowedLink.Mapped m slide) (v : ScalarLink.Valid slide)
    (a : Caller) (s t : Stack) (lr : UInt64) (depth : 2560 ≤ a.sp)
    (sig : Bytes) (n : sig.length = 64) {compute : Unit → Option Point} {p : Point}
    (result : compute () = some p) :
    (run m slide a s t lr sig compute).any BorrowedCall.success =
      (decide (sig.take 32 ≠ writeLE 32 1) &&
       (decide (little (sig.drop 32) < order) && decide (compress p = sig.take 32))) := by
  rw [sequence h v]
  by_cases eq : sig.take 32 = writeLE 32 1
  · simp only [ne_eq,n,eq,not_true_eq_false,decide_false,Bool.false_and,↓reduceIte]
    rfl
  · simp only [ne_eq,n,eq,not_true_eq_false,not_false_eq_true,decide_true,Bool.true_and,↓reduceIte]
    exact BorrowedCall.decision h v a s t lr depth sig n result

theorem malformed (h : BorrowedLink.Mapped m slide) (v : ScalarLink.Valid slide)
    (a : Caller) (s t : Stack) (lr : UInt64) (sig : Bytes) (bad : sig.length ≠ 64)
    (compute : Unit → Option Point) :
    run m slide a s t lr sig compute = some 0xffffffffffffffff := by
  rw [sequence h v]
  simp [bad]

theorem rejected (h : BorrowedLink.Mapped m slide) (v : ScalarLink.Valid slide)
    (a : Caller) (s t : Stack) (lr : UInt64) (sig : Bytes) (n : sig.length = 64)
    (bad : ¬ little (sig.drop 32) < order) (compute : Unit → Option Point) :
    run m slide a s t lr sig compute = some 0xffffffffffffffff := by
  rw [sequence h v,BorrowedCall.scalarFailure h v a s t lr sig n bad compute]
  simp

open WideStack (get)
open SignatureInput (affine decodePoint verifyEd)
open SourceAdmission (Hash)

/-- X3 carries the actual slice length into the check at word 16. -/
def forLength (len : UInt64) : Caller := ⟨65536,by decide,by decide,by decide,fun r =>
  match r with
  | 0 => 4160
  | 1 => 32
  | 2 => 8192
  | 3 => len
  | 4 => 12288
  | 5 => 32
  | _ => 0⟩

private theorem room (n : UInt64) : 2848 ≤ (forLength n).sp :=
  (by decide : 2848 ≤ 65536)

def outer := forLength 64

theorem layout (s : Stack) (sig key msg : Bytes)
    (n : sig.length = 64) (k : key.length = 32) (w : msg.length = 32) :
    KeyMachine.Before outer (ChallengeInputs.place s sig key msg) sig key msg := by
  have original := ChallengeInputs.available s sig key msg n k w
  exact ⟨by decide,rfl,rfl,rfl,Or.inl (by decide),Or.inl (by decide),Or.inl (by decide),
    original.signature,original.message,original.encoded⟩

def coordinates (a : Caller) (s : Stack) : Point :=
  let atKey := (a.reg 0).toNat
  affine (little (get s atKey 32)) (little (get s (atKey+32) 32))

/-- Entry data outside the two scalar spills and eight rows can be
arbitrary. GroupEquation.decision is independent of both initial states. -/
def scratch : GroupOps.State := ⟨fun _ => 0,0,GroupScan.one⟩

def group (m : Process) (slide : Nat) (u : AffineMachine.Args) :=
  GroupPath.projected m slide (fun _ => 0) scratch u.2.1 u.1 u.2.2

/-- Recover the point and challenge from the copied key, the signature
and the message slice in the same stack. -/
def frameArgs (m : Process) (slide : Nat) (a : Caller) (s : Stack) : Option AffineMachine.Args := do
  let sig := get s (a.reg 1).toNat 64
  let (block,t) ← ChallengeInputs.entered m slide a s
  let mem := ChallengeStack.compressed a s sig block t
  let again := ChallengeStack.recover a s sig block t
  AffineMachine.execute m slide a mem sig again (coordinates a s)

def compute (m : Process) (slide : Nat) (a : Caller) (s : Stack) : Option Point :=
  (frameArgs m slide a s).bind (group m slide)

def wrapper (a : Caller) (depth : 2848 ≤ a.sp) (other : Nat → UInt64)
    (args : UInt64 × UInt64 × UInt64 × UInt64 × UInt64) : Caller :=
  {BorrowedKey.inner a depth other with reg := fun r => match r with
    | 0 => args.1
    | 1 => args.2.1
    | 2 => args.2.2.2.1
    | 3 => args.2.2.2.2
    | _ => other r}

private theorem forwarded (a : Caller) (depth : 2848 ≤ a.sp) (other : Nat → UInt64) :
    wrapper a depth other
      ((BorrowedKey.base a+112).toUInt64,a.reg 2,64,a.reg 4,a.reg 5) =
      BorrowedKey.inner a depth other := by rfl

def handoff (code : List Nat) (a : Caller) (depth : 2848 ≤ a.sp)
    (s t : Stack) (other : Nat → UInt64) (next : Caller → Stack → Option UInt64) :=
  if t (BorrowedKey.base a+8) = 0 then
    (BorrowedKey.invoke code a s t).bind fun pair =>
      next (wrapper a depth other pair.1) pair.2
  else some 0xffffffffffffffff

private theorem passed (a : Caller) (depth : 2848 ≤ a.sp)
    (s t : Stack) (other : Nat → UInt64) (next : Caller → Stack → Option UInt64)
    (tag : t (BorrowedKey.base a+8) = 0) :
    handoff BorrowedLink.borrowed a depth s t other next =
      next (BorrowedKey.inner a depth other) (BorrowedKey.transferred a s t) := by
  simp only [handoff,tag,↓reduceIte,BorrowedKey.called a s t tag,Option.bind_some,forwarded]

/-- Start after public key validation. The length and identity branches
precede the constructor call. A nonzero constructor tag bypasses the
wrapper. The return path reads R from the restored signature pointer. -/
def adapter (m : Process) (slide : Nat) (a : Caller) (depth : 2848 ≤ a.sp)
    (s t scratch : Stack) (other : Nat → UInt64) (lr : UInt64) : Option UInt64 :=
  (ContextLink.words m (slide+BorrowedLink.entry) 66).bind fun code =>
    gate code (get s (a.reg 2).toNat (a.reg 3).toNat) fun _ =>
      handoff code a depth s t other fun c mem =>
        BorrowedCall.dispatch m slide c mem scratch lr (ReturnFrame.readBack c mem scratch lr)
          (fun _ => compute m slide c mem)

theorem constructorError (h : BorrowedLink.Mapped m slide) (v : ScalarLink.Valid slide)
    (a : Caller) (depth : 2848 ≤ a.sp) (s t scratch : Stack) (other : Nat → UInt64) (lr : UInt64)
    (bad : t (BorrowedKey.base a+8) ≠ 0) :
    adapter m slide a depth s t scratch other lr = some 0xffffffffffffffff := by
  simp only [adapter,(BorrowedLink.code h v).1,Option.bind_some,gate_eq,handoff,bad,↓reduceIte,ite_self]

private theorem fromFrame (h : BorrowedLink.Mapped m slide) (v : ScalarLink.Valid slide)
    {a s t p sig key} {msg : Hash} (ok : decodePoint key = some p)
    (inputs : BorrowedKey.Inputs a s t p sig key msg.toList)
    (other : Nat → UInt64) :
    frameArgs m slide (BorrowedKey.inner a inputs.depth other) (BorrowedKey.transferred a s t) =
      some (SignatureInput.challenge key msg (sig.take 32),SignatureInput.opposite p,
        little (sig.drop 32)) := by
  have handed := BorrowedKey.handed inputs other
  have len : sig.length = 64 := by rw [← inputs.signature]; simp [WideStack.get]
  have native := ImportLink.context h.1.1
  have image := ChallengeLink.affine (ContextLink.challenge native)
  obtain ⟨x,y,point⟩ := AffineArgs.decoded ok
  have recovered : coordinates (BorrowedKey.inner a inputs.depth other)
      (BorrowedKey.transferred a s t) = p := by
    rw [coordinates]
    rw [handed.x,handed.y,AffineArgs.read _ x,AffineArgs.read _ y,← point]
  obtain ⟨block,t',called,receipt⟩ := ChallengeInputs.borrowed native v handed.borrow
  simp only [frameArgs,handed.borrow.signature,called,bind,Option.bind_some,recovered,
    ChallengeStack.recovered,AffineMachine.arguments image v _ _ _ len _ ok,receipt.digest,
    SignatureInput.challenge,SignatureInput.transcript]

private theorem bindResult {u : Option AffineMachine.Args} {arg : AffineMachine.Args}
    {q : Point} (f : AffineMachine.Args → Option Point)
    (args : u = some arg) (point : f arg = some q) : u.bind f = some q := by
  rw [args,Option.bind_some,point]

theorem agreement (h : BorrowedLink.Mapped m slide) (v : ScalarLink.Valid slide)
    (a : Caller) (s t : Stack) (lr : UInt64) (depth : 2560 ≤ a.sp)
    {p key} {sig : Bytes} {msg : Hash} (ok : decodePoint key = some p) (len : sig.length = 64)
    (u : Option AffineMachine.Args)
    (args : u = some (SignatureInput.challenge key msg (sig.take 32),
      SignatureInput.opposite p,little (sig.drop 32))) :
    (run m slide a s t lr sig (fun _ => u.bind (group m slide))).any BorrowedCall.success =
      verifyEd key msg sig := by
  have width : (sig.drop 32).length = 32 := by simp [len]
  by_cases valid : little (sig.drop 32) < order
  · obtain ⟨q,calcPoint,eq⟩ := GroupEquation.decision h.1 v ok
      (SignatureInput.challenge key msg (sig.take 32)) _ (Nat.mod_lt _ (by decide)) valid
      (fun _ => 0) scratch
    have frame := bindResult (q := q) (group m slide) args calcPoint
    refine (decision h v a s t lr depth sig len
      (compute := fun _ => u.bind (group m slide)) frame).trans ?_
    rw [eq]
    simp only [verifyEd,SignatureInput.expected,ok,Option.any_some,len,decide_true,Bool.true_and,
      Bool.and_assoc,SignatureInput.scalarBytes_eq _ width]
    rfl
  · have no := rejected h v a s t lr sig len valid (fun _ => u.bind (group m slide))
    refine (congrArg (fun val => val.any BorrowedCall.success) no).trans ?_
    simp only [verifyEd,ok,Option.any_some,SignatureInput.scalarBytes_eq _ width,valid,
      decide_false,Bool.and_false,Bool.false_and]
    rfl

theorem fromBorrowed (h : BorrowedLink.Mapped m slide) (v : ScalarLink.Valid slide)
    {a s t p sig key} {msg : Hash} (ok : decodePoint key = some p)
    (inputs : BorrowedKey.Inputs a s t p sig key msg.toList)
    (scratch : Stack) (other : Nat → UInt64) (lr : UInt64) :
    (adapter m slide a inputs.depth s t scratch other lr).any BorrowedCall.success =
      verifyEd key msg sig := by
  let c := BorrowedKey.inner a inputs.depth other
  let mem := BorrowedKey.transferred a s t
  have handed := BorrowedKey.handed inputs other
  have len : sig.length = 64 := by rw [← inputs.signature]; simp [WideStack.get]
  have same : adapter m slide a inputs.depth s t scratch other lr =
      run m slide c mem scratch lr sig (fun _ => compute m slide c mem) := by
    have length : (a.reg 3).toNat = 64 := by rw [inputs.sigLength]; rfl
    rw [adapter,run,(BorrowedLink.code h v).1,Option.bind_some,Option.bind_some]
    rw [length,inputs.signature]
    apply congrArg (gate BorrowedLink.borrowed sig)
    funext _
    rw [passed a inputs.depth s t other _ inputs.tag]
    exact congrArg (fun bytes => BorrowedCall.dispatch m slide c mem scratch lr bytes
      (fun _ => compute m slide c mem)) (handed.finalRead scratch lr)
  exact (congrArg (fun val => val.any BorrowedCall.success) same).trans
    (agreement h v c mem scratch lr handed.depth ok len _ (fromFrame h v ok inputs other))

/-- Read the signature only after the length comparison. The success
path fetches the constructor itself before reading its result tag. -/
def entry (m : Process) (slide : Nat) (a : Caller) (depth : 2848 ≤ a.sp)
    (s scratch : Stack) (other : Nat → UInt64) (lr : UInt64) :=
  (ContextLink.words m (slide+BorrowedLink.entry) 66).bind fun code =>
    gate code (if (a.reg 3).toNat = 64 then get s (a.reg 2).toNat 64 else []) fun _ =>
      (KeyMachine.execute m slide a s).bind fun t =>
        handoff code a depth s t other fun c mem =>
          BorrowedCall.dispatch m slide c mem scratch lr (ReturnFrame.readBack c mem scratch lr)
            (fun _ => compute m slide c mem)

theorem lowered (h : BorrowedLink.Mapped m slide) (v : ScalarLink.Valid slide)
    {a s t sig key msg} (b : KeyMachine.Before a s sig key msg)
    (e : KeyMachine.execute m slide a s = some t)
    (scratch : Stack) (other : Nat → UInt64) (lr : UInt64) :
    entry m slide a b.depth s scratch other lr =
      adapter m slide a b.depth s t scratch other lr := by
  have n : (a.reg 3).toNat = 64 := by rw [b.sigLength];rfl
  simp only [entry,adapter,(BorrowedLink.code h v).1,Option.bind_some,n,↓reduceIte,e]

theorem fromInput (h : BorrowedLink.Mapped m slide) (v : ScalarLink.Valid slide)
    {a s p sig key} {msg : Hash} (ok : decodePoint key = some p)
    (b : KeyMachine.Before a s sig key msg.toList)
    (scratch : Stack) (other : Nat → UInt64) (lr : UInt64) :
    (entry m slide a b.depth s scratch other lr).any BorrowedCall.success =
      verifyEd key msg sig := by
  obtain ⟨t,e,args⟩ := KeyMachine.supplies h v ok b
  rw [lowered h v b e]
  exact fromBorrowed h v ok args scratch other lr

theorem rejectedLength (h : BorrowedLink.Mapped m slide) (v : ScalarLink.Valid slide)
    (a : Caller) (depth : 2848 ≤ a.sp) (s scratch : Stack) (other : Nat → UInt64) (lr : UInt64)
    (bad : (a.reg 3).toNat ≠ 64) :
    entry m slide a depth s scratch other lr = some 0xffffffffffffffff := by
  simp only [entry,(BorrowedLink.code h v).1,Option.bind_some,bad,↓reduceIte,gate_eq,List.length_nil]
  rfl

/-- A longer list cannot be represented by the arm64 slice ABI. -/
def native (m : Process) (slide : Nat) (s : Stack) (key : Bytes) (msg : Hash) (sig : Bytes) :=
  if sig.length < 2^64 then
    entry m slide (forLength sig.length.toUInt64) (room sig.length.toUInt64)
      (ChallengeInputs.place s sig key msg.toList) s (fun _ => 0) 0
  else none

theorem native_eq (h : BorrowedLink.Mapped m slide) (v : ScalarLink.Valid slide)
    (s : Stack) (msg : Hash) (sig : Bytes) {p key} (ok : decodePoint key = some p) :
    (native m slide s key msg sig).any BorrowedCall.success = verifyEd key msg sig := by
  by_cases n : sig.length = 64
  · have before := layout s sig key msg.toList n (SignatureInput.strict ok).1 (by simp)
    simp only [native,n,show 64 < 2^64 by decide,↓reduceIte]
    exact fromInput h v ok before s (fun _ => 0) 0
  · simp only [native,verifyEd,ok,Option.any_some,n,decide_false,Bool.false_and]
    split
    · rename_i fits
      have bad : ((forLength sig.length.toUInt64).reg 3).toNat ≠ 64 := by
        change sig.length.toUInt64.toNat ≠ 64
        change sig.length % 2^64 ≠ 64
        rw [Nat.mod_eq_of_lt fits]
        exact n
      rw [rejectedLength h v _ (room sig.length.toUInt64) _ _ _ _ bad]
      rfl
    · rfl

structure Checked : Prop where
  relocated : GroupText.records.foldlM GroupReloc.relocate GroupText.object = some GroupText.parts
  linked : BorrowedLink.records.foldlM BorrowedLink.relocate BorrowedLink.object = some BorrowedLink.high
  copyAndCall : BorrowedKey.Checked
  failure : ∀ m slide, BorrowedLink.Mapped m slide → ScalarLink.Valid slide →
    ∀ a depth s (t : Stack) scratch other lr, t (BorrowedKey.base a+8) ≠ 0 →
      adapter m slide a depth s t scratch other lr = some 0xffffffffffffffff
  base : GroupBase.Checked
  streams : GroupRecode.Checked
  constants : GroupRecode.wide 0 = GroupRecode.x4 ∧ GroupRecode.wide 4 = GroupRecode.x5 ∧
    GroupRecode.x7 = 8*((2^64-1)/15) ∧ GroupRecode.x8 = GroupRecode.x7%2^60
  mapping : ∀ m slide, BorrowedLink.Mapped m slide → ScalarLink.Valid slide →
    ContextLink.words m (slide+ScalarLink.entry) 5822 = some GroupLink.body ∧
    ContextLink.words m (slide+BorrowedLink.entry) 66 = some BorrowedLink.borrowed ∧
    ContextLink.words m (slide+BorrowedLink.wrapper) 11 = some BorrowedLink.high ∧
    GroupLink.limbs m (slide+GroupText.table) = some GroupText.constants ∧
    GroupFlow.trace m slide = some GroupFlow.exactCost
  preserved : ∀ rest m slide t, BorrowedLink.Mapped m slide →
    BorrowedLink.Mapped (ImportLink.overlay rest m slide t) slide
  targets : ∀ slide,
    BorrowedLink.call (slide+BorrowedLink.entry+52) BorrowedLink.borrowed[13]! = slide+0x100a99134 ∧
    BorrowedLink.call (slide+BorrowedLink.entry+144) BorrowedLink.borrowed[36]! = slide+0x100e8e3e0 ∧
    BorrowedLink.call (slide+BorrowedLink.entry+240) BorrowedLink.borrowed[60]! = slide+BorrowedLink.wrapper ∧
    BorrowedLink.call (slide+BorrowedLink.wrapper+24) BorrowedLink.high[6]! = slide+ScalarLink.entry ∧
    BorrowedLink.call (slide+BorrowedLink.entry+260) BorrowedLink.borrowed[65]! = slide+BorrowedLink.entry+160
  jump : ∀ slide, ReturnFrame.next (slide+ScalarLink.entry+10328) ReturnFrame.pop[5]! =
      slide+ScalarLink.entry+23164 ∧ slide+ScalarLink.entry+(ScalarMachine.exitAt false).1*4 =
      slide+ScalarLink.entry+23256
  readBack : ∀ a s sig key msg, ChallengeInputs.Borrow a s sig key msg →
    2560 ≤ a.sp → ReturnFrame.SignatureSafe a → ∀ t lr, ReturnFrame.readBack a s t lr = sig
  short : ∀ m slide, BorrowedLink.Mapped m slide → ScalarLink.Valid slide →
    ∀ a s t lr (sig : Bytes), sig.length ≠ 64 → ∀ compute,
      run m slide a s t lr sig compute = some 0xffffffffffffffff
  noncanonical : ∀ m slide, BorrowedLink.Mapped m slide → ScalarLink.Valid slide →
    ∀ a s t lr (sig : Bytes), sig.length = 64 → (¬ little (sig.drop 32) < order) → ∀ compute,
      run m slide a s t lr sig compute = some 0xffffffffffffffff
  writes : ∀ a : Caller, 2560 ≤ a.sp →
    (∀ i ∈ GroupFlow.writes, ReturnFrame.groupSP a+i+16 ≤ ReturnFrame.groupSP a+1440 ∨
      (WideStack.src a ≤ ReturnFrame.groupSP a+i ∧ ReturnFrame.groupSP a+i+16 ≤ WideStack.src a+64)) ∧
    ReturnFrame.groupSP a-192 = a.sp-2560 ∧ WideStack.src a+64 ≤ a.sp-80

theorem checked : Checked :=
  ⟨GroupReloc.relocated,BorrowedLink.relocated,BorrowedKey.checked,
    fun _ _ h v => constructorError h v,GroupBase.checked,
    GroupRecode.checked,GroupRecode.materialized,fun _ _ h v => ⟨GroupLink.complete h.1 v,
      (BorrowedLink.code h v).1,(BorrowedLink.code h v).2,
      GroupLink.generator h.1,GroupFlow.linked h.1 v⟩,
    fun rest _ _ t h => BorrowedLink.boundImports rest h t,
    BorrowedLink.targets,ReturnFrame.targets,fun _ _ _ _ _ h => ReturnMachine.readBack h,
    fun _ _ h v => malformed h v,fun _ _ h v => rejected h v,GroupFlow.output⟩

end Fastpq.Security.SignatureExit
