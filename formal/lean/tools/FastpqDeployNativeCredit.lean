import FastpqDeployNativeCursor
import FastpqDeploySettlement

/-! The reserve reply, mutable reservation and prepared output of
prepare_owned in the post-ThinLTO arm64 object from Core unit 62.

The cursor decoder's producer region names the prepared output here,
and the table region names the two borrowed policy inputs. The record
phase names the reserve return. The verified phase begins after the
materializer. We trace intact words only. The six windows have explicit
entry states. We do not infer that a call succeeded from its relocation.

TODO: derive the entry registers across omitted instructions, prove
nonaliasing and stack validity, and verify the ABIs, callee effects,
actual branch relocation and loading. In particular the intervening
digest work and memcpy must preserve the two words at SP+16. -/

-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::fn prepare_owned<'a>(
-- Rust: crates/iroha_allocation/src/lib.rs::fn reserve_bytes(
namespace Fastpq.Security.DeployNativeCredit
open DeployNativeCursor
open DeployContext (read64)
open DeployResult (Image)
open DeployCredit (install owner)
open DeploySplit (Account fromImage)
open DeployPrepare (window)
set_option maxRecDepth 16384
set_option maxHeartbeats 300000

def windows : List (Nat × List Nat) := [
  (0x146564, [0xaa0003f3]),
  (0x146844, [0x910083e8, 0xaa1503e0, 0x94000000]),
  (0x146850, [0xa94227ea, 0xf9401be8, 0xb100055f, 0x54000860]),
  (0x146968, [0x9112c3ea, 0xa90123e9, 0x3cc38300, 0x3d812fe0, 0xf9402719, 0x3dc01700, 0x3c818140, 0xad4006e0, 0xad1187e0, 0xf94012e8, 0xf9012be8, 0xf90263f9, 0x910083e8, 0x9112c3e2, 0x9108c3e3, 0x910043e5, 0xaa1403e0, 0xaa1603e1, 0xaa1503e4, 0x94000000]),
  (0x146cac, [0x91008260, 0x910aa3e1, 0x52804102, 0x94000000]),
  (0x146cbc, [0xa94127e8, 0xa900527a, 0xa9015676, 0xf9011668, 0xf9011a69, 0x39095e7c])]

/-- Three additional encodings in this unit, with nonnegative offsets. -/
def execute (pc w : Nat) (s : State) : Option State :=
  let rt := bits w 0 5
  let rn := bits w 5 5
  let top := w &&& 0xffc00000
  if w ≥ 2^32 then none
  else if w &&& 0xffe00000 = 0xa9000000 then
    pair s false 8 rt (bits w 10 5) rn (bits w 15 6 * 8)
  else if top = 0x3dc00000 ∨ top = 0x3d800000 then
    access s (top == 0x3dc00000) 16 rt rn (bits w 10 12 * 16)
  else step pc w s

def block (pc : Nat) (s : State) : List Nat → Option State
  | [] => some s
  | w :: rest => (execute pc w s).bind (fun t => block (pc+4) t rest)

/-- Stop at an unrelocated call. The extractor checks its symbol. -/
def call (pc : Nat) (s : State) (dest : Nat) : List Nat → Option State
  | [] => none
  | [w] => if w = 0x94000000 ∧ pc = dest then some s else none
  | w :: u :: rest => (execute pc w s).bind (fun t => call (pc+4) t dest (u::rest))

structure Projection where
  buffer : Value
  test : List Effect
  ownerIn : Value
  sizeIn : Value
  argument : Value
  copy : List Value
  writes : List Effect
  deriving DecidableEq, Repr

def traceCredit : List (Nat × List Nat) → Option Projection
  | [(p,a),(q,b),(r,c),(u,d),(v,e),(y,f)] => do
    let first ← block p {regs := [(0,.ptr .producer 0),(31,.ptr .stack 0)]} a
    let before ← call q first 0x14684c b
    let hit ← block r {before with phase := .record} c
    let work := put (put hit 23 (.ptr .table 0)) 24 (.ptr .table 4096)
    let arg ← call u work 0x1469b4 d
    let finish : State := {regs := [(19,get first 19),(31,.ptr .stack 0)],phase := .verified}
    let cp ← call v finish 0x146cb8 e
    let post ← block y finish f
    return ⟨get before 8,hit.effects,stackRead .record 16 arg.writes,
      stackRead .record 24 arg.writes,get arg 5,[get cp 0,get cp 1,get cp 2],post.effects.reverse⟩
  | _ => none

def summary : Projection :=
  ⟨.ptr .stack 32,[.branch true (.word .stack 32 .record 1) (.imm 0) 0x146968],
    .word .stack 40 .record 0,.word .stack 48 .record 0,.ptr .stack 16,
    [.ptr .producer 32,.ptr .stack 680,.imm 520],
    [.store 0 8 .unknown,.store 8 8 .unknown,.store 16 8 .unknown,.store 24 8 .unknown,
     .store 552 8 (.word .stack 16 .verified 0),.store 560 8 (.word .stack 24 .verified 0),
     .store 599 1 .unknown]⟩

theorem decoded : traceCredit windows = some summary := by decide +kernel

/-- Interpret only words whose sources belong to the reserve reply or
the borrowed reservation. Other words stay unobserved. -/
def read (reply after : Image) : Value → Option Nat
  | .word .stack off .record n =>
    if 32 ≤ off ∧ off+8 ≤ 112 then some ((read64 reply (off-32)+n)%2^64) else none
  | .word .stack off .verified n =>
    if 16 ≤ off ∧ off+8 ≤ 32 then some ((read64 after (off-16)+n)%2^64) else none
  | .imm n => some n
  | _ => none

def atWord (off : Nat) (writes : List Effect) :=
  writes.foldl (fun prior effect =>
    match effect with
    | .store dst width v =>
      if off+8 ≤ dst ∨ dst+width ≤ off then prior
      else if off = dst ∧ width = 8 then v else Value.unknown
    | _ => prior) Value.unknown

def account (reply after : Image) (a n : Value) : Option Account := do
  let ptr ← read reply after a
  let left ← read reply after n
  return ⟨ptr,left⟩

def transfer (reply after : Image) : Option (Account × Account) := do
  let t ← traceCredit windows
  let start ← account reply after t.ownerIn t.sizeIn
  let final ← account reply after (atWord 552 t.writes) (atWord 560 t.writes)
  return (start, final)

theorem moved (reply after : Image) :
    transfer reply after =
      some (fromImage (window reply 8 16),fromImage after) := by
  have word (x : Image) (i : Nat) : read64 x i % 2^64 = read64 x i :=
    Nat.mod_eq_of_lt (DeployDemand.readBound _ _ 8)
  have get1 : atWord 552 summary.writes = Value.word .stack 16 .verified 0 := by decide
  have get2 : atWord 560 summary.writes = Value.word .stack 24 .verified 0 := by decide
  have route : summary.ownerIn = Value.word .stack 40 .record 0 := rfl
  have count : summary.sizeIn = Value.word .stack 48 .record 0 := rfl
  rw [DeploySplit.fromWindow]
  simp [transfer,decoded,get1,get2,route,count,account,read,fromImage,word]

/-- CMN #1 followed by B.EQ takes the success edge precisely for the
reserve result's all-ones tag, independently of the payload words. -/
def target (reply : Image) : Option Nat := do
  let t ← traceCredit windows
  let [.branch true a b pc] := t.test | none
  let left ← read reply reply a
  let right ← read reply reply b
  if left = right then some pc else none

theorem granted (reply : Image) :
    target reply = some 0x146968 ↔ read64 reply 0 = DeployPrepare.maxWord := by
  have hit : summary.test = [.branch true (.word .stack 32 .record 1) (.imm 0) 0x146968] := rfl
  have eq := cmn (read64 reply 0) (DeployDemand.readBound _ _ 8)
  simp [target,decoded,hit,read,eq,DeployPrepare.maxWord]

theorem funded {c env o r s slot} (run : DeployDurable.Normal (install c env) o r s slot)
    (valid : DeployBinding.Addressable (install c env) o) (store : DeployRecover.decision o = 198)
    (chain : DeployCredit.Chain c env)
    (live : ∀ e, DeployBinding.selected (install c env) o = some e → owner c env e.pool < 2^64) :
    ∃ e, DeployCredit.Receipt c env o e ∧
      let w := DeployBinding.work (install c env) e
      let n := DeployDemand.total w
      let reply := DeployCredit.reserve c env e.pool n
      let after := (DeployCredit.materialize (DeployCredit.plan c env e n)).2
      target reply = some 0x146968 ∧ transfer reply after =
        some (⟨owner c env e.pool,n⟩,⟨owner c env e.pool,read64 w.second 8⟩) := by
  obtain ⟨e,receipt⟩ := DeployCredit.collected run valid store chain live
  obtain ⟨other,h,rest⟩ := DeployDurable.funded run valid store
  have eq := Option.some.inj (h.entry.symm.trans receipt.bound.entry)
  subst other
  obtain ⟨fits,_,_,tag,_,_,bytes⟩ := rest
  refine ⟨e,receipt,?_⟩
  intro w n reply after
  have start := (DeployCredit.acquired c env e.pool n chain fits (live e h.entry) tag).2
  have final := (DeploySplit.returnedReservation o.prepared after bytes).symm.trans receipt.balance
  refine ⟨(granted reply).mpr tag,?_⟩
  rw [moved,final]
  exact congrArg (fun a => some (a,DeploySplit.Account.mk (owner c env e.pool) (read64 w.second 8))) start

/-- The cursor instruction and the reservation trace refer to a single
recovery, with the same cursor and selected entry. -/
theorem cursor {c env o r s slot}
    (run : DeployDurable.Normal (install c env) o r s slot)
    (valid : DeployBinding.Addressable (install c env) o)
    (chain : DeployCredit.Chain c env)
    (live : ∀ e, DeployBinding.selected (install c env) o = some e → owner c env e.pool < 2^64)
    (m : View) (rep : Represents m o) (ready : DeployRecover.Ready o)
    (done : o.verifyReturned = true) (pos : o.cursor < o.count) (limit : o.count < 2^64) :
    outcome m = some (.write 79392 8 (o.cursor+1)) ↔
    ∃ e, DeployCredit.Receipt c env o e ∧
      let w := DeployBinding.work (install c env) e
      let n := DeployDemand.total w
      let reply := DeployCredit.reserve c env e.pool n
      let after := (DeployCredit.materialize (DeployCredit.plan c env e n)).2
      target reply = some 0x146968 ∧ transfer reply after =
        some (⟨owner c env e.pool,n⟩,⟨owner c env e.pool,read64 w.second 8⟩) := by
  rw [DeployNativeCursor.exactStore run m rep ready done pos limit]
  constructor
  · intro checks
    exact funded run valid ((DeployDurable.exactStore run).mpr ⟨ready,done,checks⟩) chain live
  · rintro ⟨_,receipt,_⟩
    exact ⟨receipt.bound.checks,receipt.bound.length⟩

#print axioms cursor
#print axioms decoded
#print axioms moved
#print axioms granted
#print axioms funded
end Fastpq.Security.DeployNativeCredit
