import Iroha.Isi.Account.RekeyReferences

/-! Bond recording preflight and entitlement moves during controller replacement. A claimed
entitlement is historical. Only an unclaimed one referenced by an enumerated cash flow is
moved, and its stored ID determines the keys used by the mutation pass. -/

namespace Iroha.Isi.Account.Rekey.Bonds
open References (Table erase insert replace)

structure Flow where
  index : Nat
  recording : Bool

structure Bond where
  id : AssetDefId
  issuer : AccountId
  payingAgent : AccountId
  flows : List Flow
  rest : Nat

abbrev Key := AssetDefId × Nat × AccountId

structure Entitlement where
  key : Key
  claimedAt : Option UInt64
  rest : Nat

structure State where
  vaults : AccountId → Option AssetDefId
  bonds : Table AssetDefId Bond
  rights : Table Key Entitlement

def recordingClear (s : State) (l : Ledger) (old : AccountId) (id : AssetDefId) (b : Bond) : Bool :=
  match b.flows.find? Flow.recording with
  | none => true
  | some f => l.amount ⟨old,id,.global⟩ == 0 && (s.rights.lookup (id,f.index,old)).isNone

def guard (old : AccountId) : Prog State Unit := do
  let w ← view
  require ((w.fam.vaults old).isNone) .policy
  require (w.fam.bonds.all (fun (k,v) => recordingClear w.fam w.ledger old k v)) .policy

theorem guard_ok (old : AccountId) (w w' : World State) :
    (guard old).run w = .ok ((),w') ↔ w.fam.vaults old = none ∧
    (∀ r ∈ w.fam.bonds, recordingClear w.fam w.ledger old r.1 r.2 = true) ∧ w' = w := by
  isi_ok [guard, List.all_eq_true, Option.isNone_iff_eq_none]

def toMove (s : State) (old : AccountId) : List Entitlement :=
  s.bonds.flatMap fun (id,record) =>
    record.flows.filterMap fun f =>
      (s.rights.lookup (id,f.index,old)).filter (fun e => e.claimedAt.isNone)

def nextKey (e : Entitlement) (new : AccountId) : Key := (e.key.1,e.key.2.1,new)

def applyEntitlements (new : AccountId) : List Entitlement → Table Key Entitlement →
    Except Err (Table Key Entitlement)
  | [], rights => .ok rights
  | e::tail, rights =>
    let k := nextKey e new
    if (rights.lookup k).isSome then .error .alreadyExists else
      applyEntitlements new tail (insert (erase rights e.key) k {e with key := k})

def nextBonds (s : State) (old new : AccountId) : Table AssetDefId Bond :=
  s.bonds.foldl (fun out (_,record) =>
    if record.issuer = old ∨ record.payingAgent = old then
      insert out record.id { record with
        issuer := replace old new record.issuer
        payingAgent := replace old new record.payingAgent }
    else out) s.bonds

def moveRights (old new : AccountId) : Prog State Unit := do
  let w ← view
  let bonds := nextBonds w.fam old new
  setFam {w.fam with bonds := bonds}
  match applyEntitlements new (toMove w.fam old) w.fam.rights with
  | .error e => fail e
  | .ok updated => modifyFam fun s => {s with rights := updated}

theorem moveRights_ok (old new : AccountId) (w w' : World State) :
    (moveRights old new).run w = .ok ((),w') ↔
    ∃ rs, applyEntitlements new (toMove w.fam old) w.fam.rights = .ok rs ∧
      w' = {w with fam := {w.fam with bonds := nextBonds w.fam old new, rights := rs}} := by
  cases h : applyEntitlements new (toMove w.fam old) w.fam.rights <;>
    simp [moveRights, h, eq_comm]

theorem moveRights_within (old new : AccountId) : (moveRights old new).Within Effects.tables := by
  unfold moveRights; effects

theorem moves_only_unclaimed (s : State) (old : AccountId) {e : Entitlement} (h : e ∈ toMove s old) :
    e.claimedAt = none := by
  obtain ⟨⟨key,b⟩,_,hb⟩ := List.mem_flatMap.1 h
  obtain ⟨flow,_,hf⟩ := List.mem_filterMap.1 hb
  cases hlookup : s.rights.lookup (key,flow.index,old) with
  | none => simp [hlookup] at hf
  | some r =>
    cases hr : r.claimedAt <;> simp [hlookup, Option.filter, hr] at hf
    subst e; assumption

end Iroha.Isi.Account.Rekey.Bonds
