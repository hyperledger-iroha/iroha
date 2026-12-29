import FastpqDispatchBorrow

/-! Def-use projection for a signed external transaction reaching the
ordinary Initial meter. A register is a MIR function and local number.
Shared references retain their owner even when the fee input or the
slice changes places. The rows describe the selected path through normal
calls, including both reads of the transaction accessor.
TODO: prove reference validity, the skipped call effects and correspondence
of these projected locals to their loaded machine addresses. -/

-- Rust: crates/iroha_core/src/tx.rs::fn execute_signed_transaction_in_overlay(
-- Rust: crates/iroha_core/src/tx.rs::fn validate_transaction_with_runtime_executor(
-- Rust: crates/iroha_core/src/executor.rs::pub(crate) fn new(transaction: &'a SignedTransaction)
-- Rust: crates/iroha_core/src/executor.rs::pub(crate) fn transaction(&self)
-- Rust: crates/iroha_core/src/executor.rs::fn execute_transaction_body(
-- Rust: crates/iroha_core/src/executor.rs::fn execute_metered_instructions(
namespace Fastpq.Security.DispatchFeeMir
open NoritoProof (Bytes)
open AuthenticatedExecution (Evidence)
open TransactionAuth (Signed)
open DispatchBorrow (Place)
set_option maxRecDepth 16384
set_option maxHeartbeats 1000000

/-- Address of the signed owner and of its original instruction slice. -/
structure Source where
  owner : Nat
  transaction : Signed
  first : Nat

structure Call where
  state : Nat
  source : Source
  instruction : Source
  place : Place
  address : Nat
  index : Nat
  direct : Bool
  authority : Source

def Call.transaction (c : Call) := c.source.transaction

def Call.Abi (c : Call) (o : Nat → Nat) : Prop :=
  o 0 = c.state ∧ o 1 = c.source.owner ∧ o 2 = c.address ∧
  o 3 = c.index ∧ o 4 = (if c.direct then 1 else 0)

inductive Value where
  | external (s : Source)
  | tx (s : Source)
  | state (id : Nat)
  | fee (s : Source)
  | authority (s : Source)
  | instructions (s : Source)
  | iter (s : Source)
  | position (n : Nat)
  | item (s : Source) (place : Place)
  | call (c : Call)

inductive Op where
  | pass | external | new | field | authority | instructions | iter | next | originTrue
  deriving Repr

/-- The last operand of originTrue is the authority retained in the
meter for its closure. The other four are the actual reference and
index operands of direct_trigger_lifecycle_origin. -/
def eval : Op → List Value → Option (List Value)
  | .pass, vs => some vs
  | .external, [.external s] => some [.tx s]
  | .new, [.tx s] => some [.fee s]
  | .field, [.fee s] => some [.tx s]
  | .authority, [.tx s] => some [.authority s]
  | .instructions, [.tx s] => some [.instructions s]
  | .iter, [.instructions s] => some [.iter s]
  | .next, [.iter s] => do
      let (i,p,_) ← DispatchBorrow.next s.transaction.payload.instructions 0
      return [.position i, .item s p]
  | .originTrue, [.state k,.tx tx,.item slice (.item j),.position i,.authority a] =>
      some [.call ⟨k,tx,slice,.item j,slice.first+16*j,i,true,a⟩]
  | _, _ => none

/-- A row may pass locals to a callee or return the callee's local zero.
For grouped projections bb is the call site or the last defining block. -/
structure Row where
  fn : String
  bb : Nat
  op : Op
  src : String
  inputs : List Nat
  dst : String
  outputs : List Nat

def before : List Row :=
  [⟨"external",23,.pass,"external",[1],"external",[27]⟩,
   ⟨"external",26,.external,"external",[27],"external",[32]⟩,
   ⟨"external",26,.pass,"external",[32,2],"signed",[1,2]⟩,
   ⟨"signed",45,.pass,"signed",[1],"fee_input",[1]⟩,
   ⟨"fee_input",2,.new,"fee_input",[1],"fee_input",[0]⟩,
   ⟨"signed",45,.pass,"fee_input",[0],"signed",[56]⟩,
   ⟨"signed",46,.pass,"signed",[56],"signed",[55]⟩,
   ⟨"signed",49,.pass,"signed",[55],"transaction",[1]⟩,
   ⟨"transaction",0,.field,"transaction",[1],"transaction",[0]⟩,
   ⟨"signed",49,.pass,"transaction",[0],"signed",[63]⟩,
   ⟨"signed",127,.pass,"signed",[55,2],"validate",[1,2]⟩,
   ⟨"validate",0,.pass,"validate",[1],"transaction",[1]⟩,
   ⟨"transaction",0,.field,"transaction",[1],"transaction",[0]⟩,
   ⟨"validate",0,.pass,"transaction",[0],"validate",[5]⟩,
   ⟨"validate",1,.authority,"validate",[5],"validate",[4]⟩,
   ⟨"validate",4,.pass,"validate",[2,4,1],"execute_fee",[2,3,4]⟩,
   ⟨"execute_fee",7,.pass,"execute_fee",[2,3,4],"body",[2,3,4]⟩,
   ⟨"body",0,.field,"body",[4],"body",[6]⟩,
   ⟨"body",337,.instructions,"body",[6],"body",[494]⟩,
   ⟨"body",338,.pass,"body",[494],"original",[1]⟩,
   ⟨"original",6,.pass,"original",[1],"original",[4]⟩,
   ⟨"original",7,.pass,"original",[4],"original",[0]⟩,
   ⟨"body",338,.pass,"original",[0],"body",[493]⟩,
   ⟨"body",339,.pass,"body",[493],"body",[492]⟩,
   ⟨"body",349,.pass,"body",[492],"body",[501]⟩,
   ⟨"body",352,.pass,"body",[2,3,4,501],"meter",[2,3,4,5]⟩,
   ⟨"meter",0,.field,"meter",[4],"meter",[13]⟩,
   ⟨"meter",39,.iter,"meter",[5],"meter",[77]⟩,
   ⟨"meter",40,.pass,"meter",[77],"meter",[76]⟩,
   ⟨"meter",41,.pass,"meter",[76],"meter",[75]⟩,
   ⟨"meter",42,.pass,"meter",[75],"meter",[78]⟩,
   ⟨"meter",43,.pass,"meter",[78],"meter",[80]⟩]

def yieldRow : Row := ⟨"meter",45,.next,"meter",[80],"meter",[82,83]⟩

def after : List Row :=
  [⟨"meter",84,.pass,"meter",[2],"meter",[135]⟩,
   ⟨"meter",84,.originTrue,"meter",[135,13,83,82,3],"meter",[134]⟩]

def Row.render (r : Row) :=
  let nums := fun (xs : List Nat) => String.intercalate "," (xs.map toString)
  let label := ((reprStr r.op).splitOn ".").getLast?.getD ""
  s!"{r.fn} {r.bb} {label} {r.src} {nums r.inputs} {r.dst} {nums r.outputs}"

abbrev Env := String → Nat → Option Value

def write (e : Env) (fn : String) (n : Nat) (v : Value) : Env :=
  fun f i => if i == n && f == fn then some v else e f i

def bind (e : Env) (fn : String) : List Nat → List Value → Option Env
  | [], [] => some e
  | n::ns, v::vs => bind (write e fn n v) fn ns vs
  | _, _ => none

def step (e : Env) (r : Row) : Option Env := do
  let inputs ← r.inputs.mapM (e r.src)
  let outputs ← eval r.op inputs
  bind e r.dst r.outputs outputs

def execute (s : Source) (state : Nat) : Option Env :=
  let e := write (write (fun _ _ => none) "external" 1 (.external s)) "external" 2 (.state state)
  do
    let b ← before.foldlM step e
    let y ← step b yieldRow
    after.foldlM step y

def finish (e : Env) : Option Call := do
  let .call c ← e "meter" 134 | none
  return c

def run (raw : Bytes) (tx state first : Nat) : Option Call := do
  let signed ← PaymentInput.extract raw
  let e ← execute ⟨tx,signed,first⟩ state
  finish e

def target (s : Source) (state : Nat) : Call :=
  ⟨state,s,s,.item 0,s.first,0,true,s⟩

variable {raw : Bytes} {d : Evidence}

/-- Explicitly retain the post-admission accessor, the validator's
accessor, and the two field reads used by the body and meter. -/
theorem projected (s : Source) (state : Nat)
    (single : s.transaction.payload.instructions = [.transfer d.action]) :
    ∃ e, execute s state = some e ∧
      e "signed" 55 = some (.fee s) ∧ e "signed" 63 = some (.tx s) ∧
      e "validate" 5 = some (.tx s) ∧ e "body" 6 = some (.tx s) ∧
      e "meter" 4 = some (.fee s) ∧ e "meter" 13 = some (.tx s) ∧
      finish e = some (target s state) := by
  have next : DispatchBorrow.next s.transaction.payload.instructions 0 =
      some (0,.item 0,1) := by rw [single]; rfl
  have stepNext : eval .next [.iter s] = some [.position 0,.item s (.item 0)] := by
    simp only [eval,next]; rfl
  let initial := write (write (fun _ _ => none) "external" 1 (.external s)) "external" 2 (.state state)
  let b := (before.foldlM step initial).getD initial
  let y := write (write b "meter" 82 (.position 0)) "meter" 83 (.item s (.item 0))
  have prefixOk : before.foldlM step initial = some b := rfl
  have yields : step b yieldRow = some y := by
    change (eval .next [.iter s]).bind (bind b "meter" [82,83]) = _
    rw [stepNext]
    rfl
  let e := (after.foldlM step y).getD initial
  refine ⟨e,?_,rfl,rfl,rfl,rfl,rfl,rfl,rfl⟩
  change (before.foldlM step initial).bind (fun a => (step a yieldRow).bind (fun j => after.foldlM step j)) = _
  rw [prefixOk]
  change (step b yieldRow).bind (fun j => after.foldlM step j) = _
  rw [yields]
  rfl

theorem delivered (signed : PaymentInput.extract raw = some d.tx)
    (single : d.tx.payload.instructions = [.transfer d.action]) (tx state first : Nat) :
    run raw tx state first = some (target ⟨tx,d.tx,first⟩ state) := by
  obtain ⟨e,ok,_,_,_,_,_,_,endCall⟩ := projected (d := d) ⟨tx,d.tx,first⟩ state single
  unfold run
  rw [signed]
  change (execute ⟨tx,d.tx,first⟩ state).bind finish = _
  rw [ok]
  exact endCall

theorem abi (signed : PaymentInput.extract raw = some d.tx)
    (single : d.tx.payload.instructions = [.transfer d.action])
    {o : Nat → Nat} {s tx first : Nat}
    (state : o 0 = s) (owner : o 1 = tx) (item : o 2 = first)
    (index : o 3 = 0) (flag : o 4 = 1) :
    ∃ c, run raw tx s first = some c ∧ c.Abi o ∧ c.transaction = d.tx :=
  ⟨_,delivered signed single tx s first,⟨state,owner,item,index,flag⟩,rfl⟩

def Verified (raw : Bytes) (d : Evidence) : Prop :=
  ∀ tx state first wrapped profile, ∃ c f,
    run raw tx state first = some c ∧ DispatchBorrow.prepare raw state wrapped profile = some f ∧
    c = target ⟨tx,d.tx,first⟩ state ∧ c.transaction = f.input.transaction ∧
    c.instruction = c.source ∧ c.authority = c.source ∧
    c.place = f.captures.item ∧ c.index = f.captures.index ∧
    f.load c.place = some (.transfer (TransferDispatch.stated d).source
      (TransferDispatch.stated d).receiver (TransferDispatch.stated d).quantity)

theorem verified (signed : PaymentInput.extract raw = some d.tx)
    (single : d.tx.payload.instructions = [.transfer d.action]) : Verified raw d := by
  intro tx state first wrapped profile
  exact ⟨_,_,delivered signed single tx state first,DispatchBorrow.frame signed single state wrapped profile,
    rfl,rfl,rfl,rfl,rfl,rfl,(DispatchBorrow.loads single state).2.2.2⟩

#print axioms projected
#print axioms delivered
#print axioms abi
#print axioms verified

end Fastpq.Security.DispatchFeeMir
