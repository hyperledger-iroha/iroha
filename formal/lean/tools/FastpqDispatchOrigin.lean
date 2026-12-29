import FastpqDispatchMeter
import FastpqDispatchConstructor
import FastpqDispatchFeeMir

/-! Origin classification at the signed instruction slot. Indexing a
batch counts contract calls as well as instructions. Addresses model
Rust pointer identity, independently of instruction contents.
The projection follows normally returning callees and valid references.
TODO: derive the fee object lifetime, callback and journal fields,
and the identity hash reads in one loaded execution. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn direct_trigger_lifecycle_origin(
-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn derived_trigger_lifecycle_origin(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn hash_as_entrypoint(
namespace Fastpq.Security.DispatchOrigin
open DispatchScope (Origin)
open AuthenticatedExecution (Evidence)
open SourceAdmission (Hash)
open DispatchHandoff (Words)
set_option maxHeartbeats 1000000
set_option maxRecDepth 8000

inductive Body where
  | instructions (base length : Nat)
  | batch (items : List (Option Nat))
  | other

/-- A contract call occupies a batch slot with no instruction pointer. -/
def slot (body : Body) (i : Nat) : Option Nat :=
  match body with
  | .instructions base len => if i < len then some (base+16*i) else none
  | .batch xs => xs[i]?.join
  | .other => none

def derived (o : Option Origin) : Origin :=
  .derived (match o with
    | some (.derived callback) => callback
    | some (.invocationPolicy callback _) => some callback
    | _ => none)

structure Context where
  journal : Option Origin
  sealed : Option Bool
  active : Bool
  network : Option Hash
  call : Option Hash
  transaction : Option Hash
  entryIndex : Option UInt64

def Context.enabled (c : Context) := c.journal.isSome || c.sealed.isSome

/-- The three hash comparisons use the same bytes. SignedTransaction.hash
retags the memoized entrypoint digest. The entrypoint index need only exist. -/
def Matches (c : Context) (e : Hash) : Prop :=
  c.network = some e ∧ c.call = some e ∧ c.transaction = some e ∧ c.entryIndex ≠ none

inductive Guard where
  | enabled | direct | active | same | networkNe | callNe | txNe | missing

inductive Control where
  | go (dest : Nat)
  | test (g : Guard) (onZero other : Nat)
  | kind (instructions batch other : Nat)
  | fallback (dest : Nat)
  | narrow (dest : Nat)
  | ret | invalid

/-- The control projection shares its target lists with the compiler replay.
Hash, slice and option operations are folded into their consuming tests. -/
def code : Nat → Control
  | 0 => .go 1 | 1 => .go 32 | 32 => .go 33 | 33 => .go 2
  | 2 => .test .enabled 6 3 | 3 => .test .direct 6 4
  | 4 => .go 5 | 5 => .test .active 7 6 | 6 => .fallback 31
  | 7 => .go 8 | 8 => .kind 11 10 9 | 9 => .go 15
  | 10 => .go 13 | 11 => .go 12 | 12 => .go 15 | 13 => .go 14
  | 14 => .go 15 | 15 => .go 16 | 16 => .go 17
  | 17 => .test .same 28 18 | 18 => .go 19 | 19 => .test .networkNe 20 28
  | 20 => .go 21 | 21 => .go 22 | 22 => .test .callNe 23 28
  | 23 => .go 24 | 24 => .go 25 | 25 => .test .txNe 26 28
  | 26 => .go 27 | 27 => .test .missing 29 28 | 28 => .fallback 31
  | 29 => .go 30 | 30 => .narrow 31 | 31 => .ret | _ => .invalid

def successors (i : Nat) : List Nat :=
  match code i with
  | .go n | .fallback n | .narrow n => [n]
  | .test _ a b => [a,b]
  | .kind a b c => [a,b,c]
  | _ => []

structure Input where
  body : Body
  address : Nat
  index : Nat
  direct : Bool
  entry : Hash

def test (c : Context) (x : Input) : Guard → Bool
  | .enabled => c.enabled
  | .direct => x.direct
  | .active => c.active
  | .same => decide (slot x.body x.index = some x.address)
  | .networkNe => decide (c.network ≠ some x.entry)
  | .callNe => decide (c.call ≠ some x.entry)
  | .txNe => decide (c.transaction ≠ some x.entry)
  | .missing => decide (c.entryIndex = none)

/-- bb31 returns the value moved to _0. Fuel exhaustion and missing
return values have no result. -/
def run (c : Context) (x : Input) : Nat → Nat → Option Origin → Option Origin
  | 0, _, _ => none
  | fuel+1, pc, value =>
    let step := fun n => run c x fuel n value
    match code pc with
    | .go n => step n
    | .test g z t => if test c x g then step t else step z
    | .kind i b o => match x.body with
      | .instructions .. => step i | .batch _ => step b | .other => step o
    | .fallback n => run c x fuel n (some (derived c.journal))
    | .narrow n => run c x fuel n (some (if x.index < 2^32 then
        .directNetworkInstruction (UInt32.ofNat x.index) else derived c.journal))
    | .ret => value
    | .invalid => none

def eligible (c : Context) (x : Input) : Prop :=
  c.enabled = true ∧ x.direct = true ∧ c.active = false ∧
  slot x.body x.index = some x.address ∧ Matches c x.entry ∧ x.index < 2^32

def origin (c : Context) (x : Input) := run c x 34 0 none

private theorem combine {α : Type} (p q : Prop) [Decidable p] [Decidable q] (a b : α) :
    (if p then (if q then a else b) else b) = (if p ∧ q then a else b) := by
  by_cases h : p <;> simp [h]

theorem result (c : Context) (x : Input) :
    origin c x = some (if @decide (eligible c x) (by unfold eligible Matches; infer_instance) then
      .directNetworkInstruction (UInt32.ofNat x.index) else derived c.journal) := by
  rcases x with ⟨(_ | _ | _),addr,idx,direct,e⟩ <;>
    by_cases ha : c.active = true <;> by_cases resultMem : c.entryIndex = none <;>
    simp [origin,run,code,test,eligible,Matches,ha,resultMem,← apply_ite some,combine,and_assoc]

theorem direct_iff (c : Context) (x : Input) (j : UInt32) :
    origin c x = some (.directNetworkInstruction j) ↔
      eligible c x ∧ UInt32.ofNat x.index = j := by
  rw [result]
  split <;> simp_all [derived]

theorem fallback (c : Context) (x : Input) (no : ¬ eligible c x) :
    origin c x = some (derived c.journal) := by
  rw [result]
  simp [no]

/-- No choice of hashes or callbacks can make a copied instruction at
another address into the original signed slot. -/
theorem foreign (c : Context) (x : Input) (p : Nat)
    (atSlot : slot x.body x.index = some p) (different : p ≠ x.address) :
    origin c x = some (derived c.journal) := by
  apply fallback
  intro yes
  exact different (Option.some.inj (atSlot.symm.trans yes.2.2.2.1))

theorem batch (xs ys : List (Option Nat)) (p : Nat) :
    slot (.batch (xs ++ none :: some p :: ys)) xs.length = none ∧
    slot (.batch (xs ++ none :: some p :: ys)) (xs.length+1) = some p := by
  simp [slot]

/-- Use the same payload digest as the admitted external transaction.
The state projection deduces capture enablement from journal and seal. -/
def digest (d : Evidence) := TransactionAuth.hash d.env (TransactionAuth.external d.tx.payloadBytes)

def input (d : Evidence) (base : Nat) (o : Words) : Input :=
  ⟨.instructions base d.tx.payload.instructions.length, o 2, o 3, decide (o 4 = 1), digest d⟩

def Current (c : Context) (d : Evidence) : Prop :=
  c.enabled = true ∧ c.active = false ∧ Matches c (digest d)

def Classified (d : Evidence) (base : Nat) (o : Words) : Prop :=
  let x := input d base o
  slot x.body x.index = some x.address ∧
  ∀ c, (origin c x = some (.directNetworkInstruction 0) ↔ Current c d) ∧
    (¬ Current c d → origin c x = some (derived c.journal)) ∧
    ∀ q, q ≠ base → origin c { x with address := q } = some (derived c.journal)

theorem classified {d : Evidence} {base : Nat} {o : Words}
    (single : d.tx.payload.instructions = [.transfer d.action])
    (item : o 2 = base) (ordinal : o 3 = 0) (body : o 4 = 1) :
    Classified d base o := by
  let x := input d base o
  have selected : slot x.body x.index = some base := by
    simp [x,input,single,ordinal,slot]
  have addr : x.address = base := item
  have eq : slot x.body x.index = some x.address := by rw [addr,selected]
  refine ⟨eq,?_⟩
  intro c
  have yes : eligible c x ↔ Current c d := by
    unfold eligible
    rw [eq,show x.index = 0 from ordinal,show x.direct = true by simp [x,input,body]]
    simp [Current,show x.entry = digest d from rfl]
  refine ⟨?_,fun no => fallback c x (mt yes.mp no),fun q ne => ?_⟩
  · change origin c x = _ ↔ _
    rw [direct_iff,yes,show x.index = 0 from ordinal]
    exact and_iff_left rfl
  · exact foreign c {x with address := q} base selected (Ne.symm ne)

/-- The five arguments at the native call identify the same state, signed
owner, instruction address, index and direct-body flag as the MIR projection.
All register facts refer to the same execution of the meter. -/
def Delivered (raw : NoritoProof.Bytes) (d : Evidence) (r : Words) (sp : Nat)
    (a stack h scratch : Words) (resultMem : DispatchCopy.Bytes) (x : DispatchNative.Data) (tx : Nat) : Prop :=
  ∃ saved fee reg got y o,
    DispatchCapture.exec sp h (DispatchCapture.meterOrigin ++ DispatchCapture.meterSpill)
      ⟨r,a⟩ = some saved ∧
    DispatchCapture.exec sp h DispatchCapture.meterFee saved = some fee ∧
    DispatchCapture.exec sp h (DispatchCapture.iterNext.take 1) fee = some reg ∧
    (DispatchIterator.construct (fee.slot 752) (fee.slot 760) stack).bind
      (fun c => DispatchIterator.run 59
        (DispatchIterator.start (DispatchMeter.nextRegs reg) stack c)) = some got ∧
    DispatchCapture.following sp h ⟨got.reg,fee.slot⟩ = some (18,y) ∧
    DispatchCapture.exec sp h (DispatchCapture.originCall.take 8) y = some o ∧
    o.reg 0 = r 1 ∧ o.reg 1 = tx ∧ o.reg 2 = r 4 ∧ o.reg 3 = 0 ∧ o.reg 4 = 1 ∧
    o.reg 8 = sp+6452 ∧ Classified d (r 4) o.reg ∧
    (∃ c, DispatchFeeMir.run raw tx (r 1) (r 4) = some c ∧ c.Abi o.reg ∧ c.transaction = d.tx) ∧
    DispatchCapture.exec sp (DispatchCopy.word resultMem) (DispatchCapture.setup.take 22)
      (DispatchMeter.afterOrigin sp o scratch resultMem) = some x

variable {raw : NoritoProof.Bytes} {d : Evidence}

theorem delivered (signed : PaymentInput.extract raw = some d.tx)
    (single : d.tx.payload.instructions = [.transfer d.action])
    {r sp a stack h scratch resultMem x} (ran : DispatchMeter.Metered d r sp a stack h scratch resultMem x) :
    Delivered raw d r sp a stack h scratch resultMem x (h (r 3)) := by
  obtain ⟨_,saved,fee,reg,got,y,o,save,read,_,next,_,iterate,_,_,_,_,step,_,_,
    call,state,owner,item,ordinal,body,buf,exit,_⟩ := ran
  exact ⟨saved,fee,reg,got,y,o,save,read,next,iterate,step,call,state,owner,item,ordinal,body,buf,
    classified single item ordinal body,DispatchFeeMir.abi signed single state owner item ordinal body,exit⟩

/-- Use the constructor's byte memory for the object read by the meter.
X3 points at the result buffer. No hypothesis fixes the loaded X1 value. -/
def Constructed (raw : NoritoProof.Bytes) (d : Evidence) : Prop :=
  ∀ noise m, DispatchConstructor.Layout m →
    ∀ r l t u, DispatchLifecycle.Layout r l t u → DispatchMeter.Input d r →
      r 3 = m.reg 8 → ∀ a stack scratch resultMem,
        let h := DispatchConstructor.heap noise m
        ∃ x, DispatchMeter.Metered d r (l+608) a stack h scratch resultMem x ∧
          Delivered raw d r (l+608) a stack h scratch resultMem x (m.reg 0) ∧
          (DispatchConstructor.inspect noise m).reg 0 = m.reg 0

theorem constructed (signed : PaymentInput.extract raw = some d.tx)
    (single : d.tx.payload.instructions = [.transfer d.action]) : Constructed raw d := by
  intro noise m layout r l t u frame input fee a stack scratch resultMem
  obtain ⟨_,_,_,_,owner,_,read⟩ := DispatchConstructor.verified noise m layout
  obtain ⟨count,_⟩ := DispatchMeter.arguments signed single input
  obtain ⟨x,ran⟩ := DispatchMeter.metered single frame count a stack
    (DispatchConstructor.heap noise m) scratch resultMem
  have got := delivered signed single ran
  rw [fee,owner] at got
  exact ⟨x,ran,got,read⟩

def Verified (raw : NoritoProof.Bytes) (d : Evidence) : Prop :=
  (∀ c x j, origin c x = some (.directNetworkInstruction j) ↔
      eligible c x ∧ UInt32.ofNat x.index = j) ∧
  (∀ xs ys p, slot (.batch (xs ++ none :: some p :: ys)) xs.length = none ∧
      slot (.batch (xs ++ none :: some p :: ys)) (xs.length+1) = some p) ∧
  Constructed raw d ∧
  ∀ r sp a stack h scratch resultMem x, DispatchMeter.Metered d r sp a stack h scratch resultMem x →
    Delivered raw d r sp a stack h scratch resultMem x (h (r 3))

theorem verified (signed : PaymentInput.extract raw = some d.tx)
    (single : d.tx.payload.instructions = [.transfer d.action]) : Verified raw d :=
  ⟨direct_iff,batch,constructed signed single,fun _ _ _ _ _ _ _ _ ran => delivered signed single ran⟩

#print axioms delivered
#print axioms constructed
#print axioms classified
#print axioms verified
#print axioms result
#print axioms direct_iff
#print axioms fallback
#print axioms foreign
#print axioms batch
end Fastpq.Security.DispatchOrigin
