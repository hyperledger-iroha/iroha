import Iroha.Isi.Finance.BondState

/-! # Resumable, 512-entry record-date snapshots

Holder balances and escrow records are scanned in key order, strictly after the last key.
An exactly full final page needs a further call to establish exhaustion. Moving an escrow
entitlement removes the old payment and recomputes the seller's combined rounded payment.
-/
namespace Iroha.Isi.Finance.Bond.RecordCashflow

structure Totals where
  holders : Nat
  units : Nat
  due : Nat
  rows : Entitlements
  cursor : Cursor

def putRow (x : Totals) (d : AssetDefId) (i : Nat) (a : AccountId) (e : Option Entitlement) :=
  fun d' i' a' => if d' = d ∧ i' = i ∧ a' = a then e else x.rows d' i' a'

def credit (d : AssetDefId) (i : Nat) (rate : Nat) (sp : NumericSpec) (x : Totals)
    (a : AccountId) (q : Nat) : Except Err Totals := do
  let previous := x.rows d i a
  let units ← need (checkedAdd ((previous.map Entitlement.units).getD 0) q)
  let amount ← need (pay units rate sp)
  let remaining ← need (checkedSub x.due ((previous.map Entitlement.amount).getD 0))
  let due ← need (checkedAdd remaining amount)
  let total ← need (checkedAdd x.units q)
  let holders := x.holders + previous.isNone.toNat
  if previous.isNone then guardE (holders ≤ maxU32) .arithmetic
  return {x with units := total, due, holders, rows := putRow x d i a (some ⟨units,amount,none⟩)}

def take (d : AssetDefId) (i : Nat) (x : Totals) (a : AccountId) :
    Except Err (Option Nat × Totals) := do
  let some e := x.rows d i a | return (none,x)
  let due ← need (checkedSub x.due e.amount)
  let units ← need (checkedSub x.units e.units)
  guardE (0 < x.holders) .arithmetic
  return (some e.units, {x with holders := x.holders-1, due, units, rows := putRow x d i a none})

def excluded (s : State) (r : Record) (a : AccountId) :=
  a == r.terms.issuer || a == r.vault || (s.vaults a).isSome || (s.gameCustody a).isSome ||
    s.amxCustody == some a

def holder (w : World State) (r : Record) (d : AssetDefId) (i rate : Nat) (sp : NumericSpec)
    (x : Totals) (k : AssetKey) : Except Err Totals := do
  let x := {x with cursor := {x.cursor with afterAsset := some k}}
  let q := w.ledger.amount k
  if q == 0 || excluded w.fam r k.account then return x
  credit d i rate sp x k.account q

def escrow (s : State) (r : Record) (d : AssetDefId) (i rate : Nat) (sp : NumericSpec)
    (x : Totals) (e : Escrow) : Except Err Totals := do
  let x := {x with cursor := {x.cursor with afterEscrow := some e.id}}
  if e.definition != r.id then return x
  let (units, x) ← take d i x e.custody
  let some q := units | return x
  if excluded s r e.seller then return x
  credit d i rate sp x e.seller q

def orderKey (k : AssetKey) : List Nat :=
  [k.account.id,k.definition.id, match k.scope with | .global => 0 | .dataspace d => d.id+1]

def page (w : World State) (d : AssetDefId) (r : Record) (f : Flow) (i : Nat)
    (sp : NumericSpec) (cursor : Cursor) : Except Err (Totals × Bool) := do
  let mut x : Totals := ⟨f.holders,f.entitled,f.due,w.fam.entitlements,cursor⟩
  let mut budget := 512
  if cursor.phase == .holders then
    let keys := ((w.fam.assetIndex r.id).filter
      (fun k => cursor.afterAsset.all (fun last => decide (orderKey last < orderKey k)))).take budget
    x ← keys.foldlM (holder w r d i f.terms.rate sp) x
    if keys.length == budget then return (x,false)
    budget := budget-keys.length
    x := {x with cursor := {x.cursor with phase := .escrows}}
  let entries := (w.fam.escrows.filter
    (fun e => x.cursor.afterEscrow.all (· < e.id))).take budget
  x ← entries.foldlM (escrow w.fam r d i f.terms.rate sp) x
  return (x,entries.length < budget)

def starting (r : Record) (f : Flow) (i now : Nat) : Except Err Cursor := do
  match f.status with
  | .scheduled =>
    guardE (f.terms.recordDate ≤ now)
    guardE (!(r.flows.take i).any (fun prior => prior.status == .scheduled || prior.status == .recording))
    return {}
  | .recording => need f.recording .policy
  | _ => throw .policy

def after (s : State) (r : Record) (f : Flow) (i : Nat) (x : Totals) (done_ : Bool) : State :=
  let f' := {f with
    holders := x.holders, entitled := x.units, due := x.due,
    recording := if done_ then none else some x.cursor,
    recordedAt := if done_ then some s.now else f.recordedAt,
    status := if done_ then .recorded else .recording}
  let r' := {r.setFlow i f' with frozen := r.frozen || (done_ && f.terms.kind == .redemption)}
  {s.store r' with entitlements := x.rows}

def exec (_authority : AccountId) (d : AssetDefId) (i : Nat) : Prog State Unit := do
  let w ← view
  let r ← expect (w.fam.load d) .notFound
  require r.servicing .policy
  let f ← expect r.flows[i]? .notFound
  let cursor ← fromResult (starting r f i w.fam.now)
  let sp ← expect (w.ledger.spec r.terms.payment) .notFound
  let result ← fromResult (page w d r f i sp cursor)
  setFam (after w.fam r f i result.1 result.2)

theorem characterization (a d i w w') : (exec a d i).run w = .ok ((),w') ↔
    ∃ r, w.fam.load d = some r ∧ r.servicing ∧ ∃ f, r.flows[i]? = some f ∧
    ∃ cursor, starting r f i w.fam.now = .ok cursor ∧
    ∃ sp, w.ledger.spec r.terms.payment = some sp ∧
    ∃ result, page w d r f i sp cursor = .ok result ∧
       w' = {w with fam := after w.fam r f i result.1 result.2} := by
  isi_ok [exec, fromResult_ok]

theorem within (a d i) : (exec a d i).Within Effects.tables := by
  unfold exec; effects [fromResult_within]

theorem exec_permissionless (a : AccountId) :
    ∃ (d : AssetDefId) (i : Nat) (w w' : World State), (exec a d i).run w = .ok ((),w') := by
  let d : AssetDefId := ⟨0⟩
  let f : Flow := {terms := ⟨0,.redemption,10,20,0⟩}
  let r : Record := {
    id := d, vault := ⟨1⟩, terms := {(default : Terms) with payment := ⟨1⟩}
    outstanding := 1, flows := [f]}
  let s : State := {(default : State) with now := 10, bonds := [r], assetIndex := fun _ => [], escrows := []}
  let w : World State := ⟨⟨fun _ => some ⟨none⟩,fun _ => none,fun _ => 0,fun _ => false⟩,
    ⟨fun _ => [],fun _ => [],fun _ => none⟩,s⟩
  exact ⟨d,0,w,_, (characterization ..).2 ⟨r,rfl,rfl,f,rfl,_,rfl,_,rfl,_,rfl,rfl⟩⟩

isi "iroha.bond" / "RecordCashflow" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/bond.rs::impl Execute for RecordBondCashflow",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn credit(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn take(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn excluded_holder(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn record_holders_page(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn record_escrows_page(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn ensure_servicing(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn load(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn store(",
    "crates/iroha_data_model/src/bond.rs::pub fn holder_payment(",
    "crates/iroha_core/src/state/range_bounds.rs::pub fn index_members_after"]
  model := exec
  characterization := [characterization]
  effects := [within]
  authority := [exec_permissionless]

end Iroha.Isi.Finance.Bond.RecordCashflow
