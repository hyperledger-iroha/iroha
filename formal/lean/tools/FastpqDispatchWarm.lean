import FastpqDispatchMemo
import FastpqDispatchExpectWords
import FastpqDispatchGuards

/-! Specialize the origin test to two observations of a published
transaction identity. This is a corollary of the selector trace. It
uses the two concrete call frames and the successful Result::expect
branch. The second call may observe different memory from the first.

TODO: derive publication, frame ownership and ABI returns in the linked
node. The two unused address pairs for expect's failure message and
caller location do not affect the successful projection. -/

-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn hash(&self)
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn hash_as_entrypoint(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn expect_entrypoint_hash(
namespace Fastpq.Security.DispatchWarm
open DispatchExpectWords DispatchMemoWords
open DispatchCopy (Bytes word)
open DispatchCompare (read Memcmp Contract)
open DispatchDigest (pair copied)
open DispatchCapture (target)
open DispatchMemo (Observed)
open AuthenticatedExecution (Evidence)
open DispatchIdentity (Replies Hit)
open DispatchNative (Data destination)
open DispatchHandoff (Words)
open DispatchOriginLayout (Raw)
set_option maxRecDepth 8192
set_option maxHeartbeats 850000

/-- Test placements for the nine member-relative calls, with the same
cgu.1 and cgu.4 placements as the three digest comparisons. -/
def Edges : Prop :=
  entryHashPC = DispatchGuardWords.entryHashPC ∧ txHashPC = DispatchDigestWords.txHashPC ∧
  target entryHashPC entryHash 2 expectEntryPC = some expectEntryPC ∧
  target txHashPC txHash 5 expectEntryPC = some expectEntryPC ∧
  target txHashPC txHash 13 (0xc000000+DispatchDigestWords.fromEntryPC) =
    some (0xc000000+DispatchDigestWords.fromEntryPC) ∧
  target txHashPC txHash 16 (0xc000000+asTxPC) = some (0xc000000+asTxPC) ∧
  target expectEntryPC expectEntry 6 memoForwardPC = some memoForwardPC ∧
  target expectEntryPC expectEntry 15 (0xd000000+expectTestPC) = some (0xd000000+expectTestPC) ∧
  target memoForwardPC memoForward 5 (0xb000000+memoStartPC) = some (0xb000000+memoStartPC) ∧
  target (0xb000000+memoStartPC) memoStart 12 (0xe000000+onceGetPC) = some (0xe000000+onceGetPC) ∧
  target (0xe000000+onceGetPC) onceGet 6 (0xf000000+atomicStartPC) = some (0xf000000+atomicStartPC) ∧
  expectTest[12]! = 0x37000048 ∧
  destination (expectTestPC+52) expectTest[13]! = expectReturnPC ∧
  asTx = DispatchDigestWords.fromEntry ∧
  asTx = [0x3dc00000,0x3d800100,0x3dc00400,0x3d800500,0xd65f03c0] ∧
  expectReturn = [0xf94007e8,0xf9400be9,0x3cc01120,0x3d800100,0x3cc11120,
    0x3d800500,0xa94a7bfd,0x9102c3ff,0xd65f03c0]

theorem edges : DispatchMemo.Edges ∧ Edges := by
  exact ⟨DispatchMemo.edges,by unfold Edges; decide +kernel⟩

private def imm (w : Nat) := w / 1024 % 4096

/-- At the shared helper, SP + 16 is both the X8 result slot on the
memo call and the X0 argument to Result::expect. Succeeds only when
SUBS W8, W8, #255 sets Z, so TBNZ falls through. -/
def expectOk (m : Bytes) (tx sp dst : Nat) : Option Bytes := do
  let slot := sp + imm expectEntry[4]!
  let out ← DispatchMemo.run m tx (sp-656) slot
  guard ((out slot).toNat == imm expectTest[10]!)
  let offset := expectReturn[2]! / 4096 % 512
  return pair out dst (slot+offset)

theorem expected {b m tx sp dst}
    (obs : Observed b m tx) (ready : word m (tx+504) = 0)
    (frame : DispatchMemo.Frame tx (sp-656) (sp+16)) (apart : sp+128 ≤ dst) :
    ∃ out, expectOk m tx sp dst = some out ∧ Hit b (read out dst) := by
  obtain ⟨out,run,tag,hit,_⟩ := DispatchMemo.hot obs frame ready
  refine ⟨pair out dst (sp+16+1),?_,?_⟩
  · unfold expectOk
    dsimp only
    rw [show imm expectEntry[4]! = 16 from rfl,run]
    dsimp only [Bind.bind,Option.bind]
    rw [tag]
    rfl
  · rw [copied _ _ _ (by omega)]
    exact hit

/-- SP is the stack pointer in direct_trigger_lifecycle_origin. The
entrypoint saves one FP/LR pair. SignedTransaction::hash uses a
128-byte frame to move its two Q registers through two conversions. -/
def entry (m : Bytes) (tx sp : Nat) :=
  expectOk m tx (sp-16-128) (sp+133)

def transaction (m : Bytes) (tx sp : Nat) : Option Bytes := do
  let base := sp - imm txHash[0]!
  let fp := base + imm txHash[2]!
  let input := base + imm txHash[4]!
  let out ← expectOk m tx (base-128) input
  let raw := fp - imm txHash[7]!
  let converted := base + imm txHash[11]!
  let temp := pair out raw input
  let bytes := pair temp converted raw
  return pair bytes (sp+416-120) converted

/-- Space for the deepest acquire call includes the 32-byte OnceLock
and 48-byte atomic frames. The caller owns the selector's 432 bytes. -/
structure Layout (tx sp : Nat) : Prop where
  aligned : tx % 8 = 0
  stack : sp % 16 = 0
  room : 992 ≤ sp
  upper : sp+432 ≤ 2^64 ∧ tx+512 ≤ 2^64
  privateFrames : sp+432 ≤ tx ∨ tx+512 ≤ sp-992

theorem returns {b m n tx sp} (layout : Layout tx sp)
    (first : Observed b m tx) (second : Observed b n tx)
    (ready : word m (tx+504) = 0) (again : word n (tx+504) = 0) :
    ∃ left right, entry m tx sp = some left ∧ transaction n tx sp = some right ∧
      Hit b (read left (sp+133)) ∧ Hit b (read right (sp+296)) := by
  obtain ⟨aligned,_,_,_,_⟩ := layout
  have a : DispatchMemo.Frame tx (sp-16-128-656) (sp-16-128+16) :=
    ⟨aligned,by omega,by omega,by omega,by omega⟩
  have t : DispatchMemo.Frame tx (sp-128-128-656) (sp-128-128+16) :=
    ⟨aligned,by omega,by omega,by omega,by omega⟩
  obtain ⟨left,call,hit⟩ := expected (dst := sp+133) first ready a (by omega)
  obtain ⟨out,other,got⟩ := expected (dst := sp-128+16) second again t (by omega)
  let p := sp-128
  let temp := pair out (p+80) (p+16)
  let bytes := pair temp (p+48) (p+80)
  refine ⟨left,pair bytes (sp+296) (p+48),call,?_,hit,?_⟩
  · unfold transaction
    dsimp only
    rw [show imm txHash[0]! = 128 from rfl,show imm txHash[2]! = 112 from rfl,
      show imm txHash[4]! = 16 from rfl,show imm txHash[7]! = 32 from rfl,
      show imm txHash[11]! = 48 from rfl,other,
      show sp-128+112-32 = sp-128+80 by omega,show sp+416-120 = sp+296 by omega]
    rfl
  · unfold bytes temp
    rw [copied _ _ _ (by omega),copied _ _ _ (by omega),copied _ _ _ (by omega)]
    exact got

/-- Specialization of the selector's universal reply clause. Both
payloads are read at the actual result addresses. -/
theorem select {d : Evidence} {sp tx m n mem privateStack y path}
    (layout : Layout tx sp) (first : Observed d.tx.payloadBytes m tx)
    (second : Observed d.tx.payloadBytes n tx)
    (ready : word m (tx+504) = 0) (again : word n (tx+504) = 0)
    (choose : ∀ answers cmp, DispatchIdentity.Valid d tx answers → Contract cmp →
      DispatchGuards.select sp mem y privateStack answers cmp = some path) :
    ∃ left right, entry m tx sp = some left ∧ transaction n tx sp = some right ∧
      ∀ cmp, Contract cmp → DispatchGuards.select sp mem y privateStack
        ⟨fun _ => read left (sp+133),fun _ => read right (sp+296)⟩ cmp = some path := by
  obtain ⟨left,right,a,t,h,k⟩ := returns layout first second ready again
  exact ⟨left,right,a,t,fun cmp ok => choose _ cmp ⟨h,k⟩ ok⟩

/-- Keep the path and output chosen in the original meter trace. This
instantiation requires neither a supplied digest reply nor the equality
of the two snapshots. It does require a published entry at both reads. -/
theorem trace {d : Evidence} {l tx : Nat} {r a stack scratch : Words}
    {mem privateStack m n : Bytes} {spill stale : Nat} {out : Raw} {x : Data}
    (route : DispatchGuards.Trace d l tx r a stack scratch mem privateStack spill stale out x)
    (layout : Layout tx (l+176)) (first : Observed d.tx.payloadBytes m tx)
    (second : Observed d.tx.payloadBytes n tx)
    (ready : word m (tx+504) = 0) (again : word n (tx+504) = 0) :
    let sp := l+176
    ∃ original y fallback path left right,
      DispatchGuards.call (l+608) r a stack (word mem) = some original ∧
      original.reg 1 = tx ∧
      DispatchDecision.Saved sp (DispatchNative.put original 30 (DispatchCapture.originCallPC+36)) y ∧
      entry m tx sp = some left ∧ transaction n tx sp = some right ∧
      (∀ cmp, Contract cmp → DispatchGuards.select sp mem y privateStack
        ⟨fun _ => read left (sp+133),fun _ => read right (sp+296)⟩ cmp = some path) ∧
      DispatchProvenance.Chosen path sp
        (DispatchNative.put original 30 (DispatchCapture.originCallPC+36)) y stale fallback
        (DispatchOriginLayout.read mem (l+608+6452)) out := by
  obtain ⟨original,_,fallback,path,y,_,call,_,txreg,_,_,_,_,_,saved,_,_,request,chosen,_⟩ := route
  obtain ⟨q,_,owner,_,choose⟩ := request
  rw [owner] at choose
  obtain ⟨left,right,e,t,ok⟩ := select layout first second ready again choose
  exact ⟨original,y,fallback,path,left,right,call,txreg,saved,e,t,ok,chosen⟩

#print axioms trace
#print axioms edges
#print axioms expected
#print axioms returns
#print axioms select
end Fastpq.Security.DispatchWarm
