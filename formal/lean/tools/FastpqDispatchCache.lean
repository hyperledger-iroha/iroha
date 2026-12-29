import FastpqDispatchAcquire

/-! Join a lookup that starts cold to the ordinary selector path. A
successful lookup either observes an earlier completion or runs the
initializer. On a race the bytes returned through X0 belong to the
winner. Even a successfully computed local value is not substituted for
that load. A refused Try result takes the residual path instead.

TODO: refine Try::branch, the cold serializer, waiter wakeup and the ABI
return from get_or_init against the linked runtime. The result concerns
normal returns, without a fairness or termination assumption. -/

-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn get_or_try_compute(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn expect_entrypoint_hash(
namespace Fastpq.Security.DispatchCache
open DispatchWriterWords
open DispatchExpectWords (expectTest expectReturn)
open DispatchPublication (Cell Ticket Path Payload Step new sound)
open DispatchAcquire (Sample)
open DispatchCopy (Bytes word)
open DispatchCompare (read Contract)
open DispatchDigest (pair copied)
open SourceAdmission (Hash)
open AuthenticatedExecution (Evidence)
open DispatchNative (Data)
open DispatchOriginLayout (Raw)
open DispatchHandoff (Words)
set_option maxHeartbeats 300000
set_option maxRecDepth 8192

/-- A normal return from the forced Once either follows a completed
observation or follows the owner's successful exchange. The latter
can detach any queue. -/
inductive Returned (b : Payload) (tx : Nat) (s : Cell) : Cell → Prop
  | seen {u} (prior : Path b tx s u) (test : DispatchAtomic.tag u.control = 0) :
    Returned b tx s u
  | won {u : Cell} {t : Ticket} {v head} (prior : Path b tx s u)
      (own : u.owner = some t) (done : u.stored = true)
      (swap : DispatchAtomic.exchange false u.control = some (v,head)) :
      Returned b tx s ⟨v,none,true,u.history⟩

variable {b : Payload} {s u w : Cell} {tx sp : Nat} {noise : Hash} {m n : Bytes}

theorem completed (prefixPath : Path b tx (new noise) s) (exit : Returned b tx s u) :
    Path b tx (new noise) u ∧ u.control = 0 := by
  cases exit with
  | seen prior test =>
    have path := DispatchAcquire.append prefixPath prior
    exact ⟨path,((sound path).zero test).1⟩
  | won prior own done swap =>
    have path := DispatchAcquire.append prefixPath prior
    refine ⟨.next path (.publish own done swap),?_⟩
    rw [(DispatchAtomic.release _ ((sound path).owner _ own)).1] at swap
    cases swap
    rfl

private def imm (w : Nat) := w / 1024 % 4096
private def mov (w : Nat) := w / 32 % 65536
private def off (w : Nat) := w / 4096 % 512

/-- The shared get_or_try_init helper preserves its memo argument at
SP, joins the cached and initialized arms at slot 29 and reloads X0. -/
def pointer (tx : Nat) (fast : Bool) : Option Nat := do
  guard (computedTry[3]! == 0xf90003e0 && computedTry[29]! == 0xf9400fe0)
  let input := tx + imm DispatchMemoWords.memoForward[4]!
  if fast then
    guard ((computedTry.drop 20).take 4 == [0xf94003e8,0xf81f03a8,0xf85f03a8,0xf9000fe8])
  else
    guard ((computedTry.drop 26).take 2 == [0xf94003e8,0xf9000fe8])
  return input

theorem winner (tx : Nat) (fast : Bool) : pointer tx fast = some (tx+472) := by
  cases fast <;> rfl

/-- On return from get_or_init the pointer in X10 supplies two Q loads.
The previous local digest at FP - 192 is not their source. The second
half of that scratch area holds the winner. -/
def success (m : Bytes) (tx sp : Nat) (fast : Bool) : Option Bytes := do
  let ptr ← pointer tx fast
  let s := sp - 800
  let tmp := s + 432 + 16 * imm computedSubmit[19]!
  let buf := sp - 128
  let a := pair m tmp ptr
  let d := pair a (buf+off computedSubmit[23]!) tmp
  let out : Bytes := fun p => if p = buf then UInt8.ofNat (mov computedSubmit[26]!) else d p
  guard ((out buf).toNat == imm expectTest[10]!)
  return pair out (sp+133) (buf+off expectReturn[2]!)

structure Layout (tx sp : Nat) : Prop where
  warm : DispatchWarm.Layout tx sp
  room : 1648 ≤ sp
  apart : tx+512 ≤ sp-1648 ∨ sp+432 ≤ tx

theorem returned (m : Bytes) (layout : Layout tx sp) (fast : Bool) :
    ∃ left, success m tx sp fast = some left ∧ read left (sp+133) = read m (tx+472) := by
  obtain ⟨_,room,apart⟩ := layout
  let tmp := sp-800+432+32
  let a := pair m tmp (tx+472)
  let d := pair a (sp-128+1) tmp
  let out : Bytes := fun p => if p = sp-128 then 255 else d p
  refine ⟨pair out (sp+133) (sp-128+1),?_,?_⟩
  · unfold success
    rw [winner]
    dsimp only [Bind.bind,Option.bind]
    simp only [↓reduceIte]
    rfl
  · rw [copied _ _ _ (by omega)]
    have body : read out (sp-128+1) = read d (sp-128+1) := by
      apply Vector.ext
      intro i hi
      simp only [DispatchCompare.read,Vector.getElem_ofFn,out,
        show sp-128+1+i ≠ sp-128 by omega,↓reduceIte]
    rw [body]
    unfold d a
    rw [copied _ _ _ (by unfold tmp; omega),copied _ _ _ (by unfold tmp; omega)]

/-- The first observation may be a miss. The Try slot and a normal
get_or_init return are needed only in that case. `resume` is the
memory from which the caller loads the winner. -/
structure Lookup (b : Payload) (tx sp : Nat) where
  noise : Hash
  first : Cell
  joined : Cell
  last : Cell
  before : Bytes
  branch : Bytes
  resume : Bytes
  second : Bytes
  start : Path b tx (new noise) first
  initial : Sample first before tx
  hit : first.control = 0 → joined = first
  miss : first.control ≠ 0 →
    DispatchWriter.Source b branch tx (sp-1648) .computed ∧ Returned b tx first joined
  visible : Sample joined resume tx
  later : Path b tx joined last
  finalRead : Sample last second tx

/-- The result slot from Try::branch is read before get_or_init.
For a warm entry the computation is never requested. -/
def entry (q : Lookup b tx sp) (fast : Bool) : Option Bytes := do
  let x0 ← DispatchMemo.get q.before tx
  if x0 = 0 then
    guard ((q.branch (sp-1648+992)).toNat == imm computedBranch[6]!)
    success q.resume tx sp fast
  else DispatchWarm.entry q.before tx sp

theorem joined (q : Lookup b tx sp) :
    Path b tx (new q.noise) q.joined ∧ q.joined.control = 0 := by
  by_cases yes : q.first.control = 0
  · rw [q.hit yes]
    exact ⟨q.start,yes⟩
  · exact completed q.start (q.miss yes).2

theorem replies (layout : Layout tx sp) (q : Lookup b tx sp) (fast : Bool) :
    ∃ left right, entry q fast = some left ∧
      DispatchWarm.transaction q.second tx sp = some right ∧
      DispatchIdentity.Hit b (read left (sp+133)) ∧ DispatchIdentity.Hit b (read right (sp+296)) := by
  obtain ⟨path,ready⟩ := joined q
  have ok := q.visible.control.trans ready
  obtain ⟨warm,again,hit,_⟩ := DispatchAcquire.successive path q.later q.visible q.finalRead ok
  by_cases yes : q.first.control = 0
  · have first := q.initial.control.trans yes
    obtain ⟨left,right,a,t,h,k⟩ :=
      DispatchWarm.returns layout.warm (DispatchAcquire.observed q.start q.initial) again first hit
    refine ⟨left,right,?_,t,h,k⟩
    simp only [entry,DispatchMemo.get_eq,first,↓reduceIte,Bind.bind,Option.bind]
    simpa using a
  · obtain ⟨source,_⟩ := q.miss yes
    have tag := source.1
    obtain ⟨left,a,h⟩ := returned q.resume layout fast
    obtain ⟨_,right,_,t,_,k⟩ := DispatchWarm.returns layout.warm warm again ok hit
    have same := h.trans (DispatchAcquire.load path q.visible ready)
    have eq := same.trans (DispatchIdentity.value k).symm
    refine ⟨left,right,?_,t,eq.symm ▸ k,k⟩
    simp only [entry,DispatchMemo.get_eq,q.initial.control,yes,↓reduceIte,Bind.bind,Option.bind,tag]
    exact a

/-- The selector receives the same two return buffers for either
initial cache state. Its chosen path and slot output remain tied to
the meter call recorded by the joint witness theorem. -/
def Selected (d : Evidence) (l tx : Nat) (r a stack : Words) (mem privateStack : Bytes)
    (stale : Nat) (out : Raw) : Prop :=
  let sp := l+176
  ∀ (_layout : Layout tx sp) (q : Lookup d.tx.payloadBytes tx sp) (fast : Bool),
    ∃ original y fallback path left right,
      DispatchGuards.call (l+608) r a stack (word mem) = some original ∧
      original.reg 1 = tx ∧
      DispatchDecision.Saved sp (DispatchNative.put original 30 (DispatchCapture.originCallPC+36)) y ∧
      entry q fast = some left ∧ DispatchWarm.transaction q.second tx sp = some right ∧
      read left (sp+133) = DispatchOrigin.digest d ∧ read right (sp+296) = DispatchOrigin.digest d ∧
      (∀ cmp, Contract cmp → DispatchGuards.select sp mem y privateStack
        ⟨fun _ => read left (sp+133),fun _ => read right (sp+296)⟩ cmp = some path) ∧
      DispatchProvenance.Chosen path sp
        (DispatchNative.put original 30 (DispatchCapture.originCallPC+36)) y stale fallback
        (DispatchOriginLayout.read mem (l+608+6452)) out

theorem selected {d : Evidence} {l : Nat} {r a stack scratch : Words}
    {mem privateStack : Bytes} {spill stale : Nat} {out : Raw} {x : Data}
    (route : DispatchGuards.Trace d l tx r a stack scratch mem privateStack spill stale out x)
    (source : DispatchOrigin.digest d = ExecutorEntry.entry d.tx.payloadBytes) :
    Selected d l tx r a stack mem privateStack stale out := by
  intro layout q fast
  obtain ⟨original,_,fallback,path,y,_,call,_,txreg,_,_,_,_,_,saved,_,_,request,chosen,_⟩ := route
  obtain ⟨p,_,owner,_,choose⟩ := request
  rw [owner] at choose
  obtain ⟨left,right,e,t,h,k⟩ := replies layout q fast
  exact ⟨original,y,fallback,path,left,right,call,txreg,saved,e,t,
    (DispatchIdentity.value h).trans source.symm,(DispatchIdentity.value k).trans source.symm,
    fun cmp ok => choose _ cmp ⟨h,k⟩ ok,chosen⟩

#print axioms completed
#print axioms winner
#print axioms returned
#print axioms joined
#print axioms replies
#print axioms selected
end Fastpq.Security.DispatchCache
