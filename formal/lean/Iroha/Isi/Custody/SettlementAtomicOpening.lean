import Iroha.Isi.Custody.SettlementAtomicApply
import Iroha.Isi.Custody.EscrowNativeOperations

/-! Conditional openings are all prepared against the same original state. Account creation
precedes the prefunded batch. UID checks and capture/index publication then use each preceding
opening's actual successor. A refused operation discards the overlay. -/
namespace Iroha.Isi.Custody.Settlement.Atomic
open NativeWorld (nl el)
open Iroha.Isi.Asset.Batch (mapProg ListSteps)

def movement (m : Movement) : Leg := ⟨m.source,{m.source with account := m.recipient},m.amount⟩
def funding (p : Escrow.Prepared) : Leg :=
  ⟨Escrow.sourceKey p.row p.row.seller,Escrow.sourceKey p.row p.row.custody,p.row.amount⟩

def openings (w : World NativeWorld.State) (i : Intent) : Option (List Escrow.Prepared) := do
  let v := EscrowNative.localView w
  guard (resolvedValid (i.movements.map movement))
  let ps ← i.escrows.mapM fun e => do
    guard (e.source.scope == .global)
    Escrow.prepareFresh v (.conditional e.beneficiary e.conditions e.expiry.toNat)
      ⟨e.id,e.source.definition,e.amount,e.evidence⟩ e.source.account
  guard (i.movements.all (fun m => !ps.any (fun p => p.row.custody == m.recipient)))
  return ps

def account (p : Escrow.Prepared) := el (Escrow.ensureAccount p.row.custody)

def retain (p : Escrow.Prepared) : Prog NativeWorld.State Unit := do
  let w ← view
  let v := EscrowNative.localView w
  require (Escrow.checkOpening v.fam.uid v.fam.tables v.ledger p.row p.limit) .policy
  el (Escrow.write p.row (some p.cap))

def executeMovements (ec : EncodeControls) (a : AccountId) (i : Intent) : Prog NativeWorld.State Unit := do
  let w ← view
  let ps ← expect (openings w i) .policy
  let _ ← mapProg account ps
  nl (batch ec a (i.movements.map movement) (ps.map funding))
  let _ ← mapProg retain ps
  pure ()

def Funded (ec : EncodeControls) (a : AccountId) (i : Intent) (w v : World NativeWorld.State) : Prop :=
  ∃ ps, openings w i = some ps ∧ ∃ created n, ListSteps account ps w created n ∧
  ∃ k, BatchSuccess ec a (i.movements.map movement) (ps.map funding)
      (Joined.sub NativeWorld.numericLens (NativeWorld.synced n)) k ∧
  ∃ kept, ListSteps retain ps (NativeWorld.synced (Joined.merge NativeWorld.numericLens (NativeWorld.synced n) k)) kept v

theorem funded_ok (ec a i w v) {u : Unit} : (executeMovements ec a i).run w = .ok (u,v) ↔ Funded ec a i w v := by
  cases u
  isi_ok [executeMovements,Funded,Iroha.Isi.Asset.Batch.mapProg_ok,nl,NativeWorld.liftSync_ok,batch_ok]
  grind

theorem funded_within (ec a i) : (executeMovements ec a i).Within Escrow.openingEffects := by
  have acc (p) : (account p).Within Escrow.openingEffects :=
    NativeWorld.liftSync_within rfl _ (Escrow.ensure_within rfl _)
  have ret (p) : (retain p).Within Escrow.openingEffects := by
    unfold retain el
    effects [NativeWorld.liftSync_within rfl _ (Escrow.write_within rfl _ _)]
  have numeric (x f) : (nl (batch ec a x f)).Within Escrow.openingEffects := by
    apply NativeWorld.liftSync_within rfl
    exact Prog.Within.mono (c := Effects.transfers) (c' := Escrow.openingEffects) (fun _ => rfl) (fun h => h)
      (fun e => by cases e <;> simp [Effects.allows,Effects.transfers,Escrow.openingEffects])
      (batch_within ec a x f)
  unfold executeMovements
  effects [Iroha.Isi.Asset.Batch.mapProg_within acc,Iroha.Isi.Asset.Batch.mapProg_within ret,numeric]

end Iroha.Isi.Custody.Settlement.Atomic
