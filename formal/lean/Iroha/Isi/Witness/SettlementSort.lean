import Iroha.Isi.Witness.NumericBase
import Iroha.Isi.Custody.SettlementCatalogue
import Iroha.Isi.Custody.RepoExecution

/-! Kernel-evaluable variants of the two-leg settlement programs.

`List.mergeSort` is defined by well-founded recursion, which Lean's kernel cannot unfold on lists of
two or more elements. The batch aggregation that every bilateral settlement runs sorts three lists
that hold at most two elements here. `sorter` is `List.mergeSort` on every list (`sorter_eq`), but
sorts a list of at most two elements by one comparison. The primed programs replace the three sorts
and are equal to the registered models (`..._eq`), so their kernel-checked success transfers. -/

namespace Iroha.Isi.Witness.Sort
open Iroha.Isi.Asset Iroha.Isi.Asset.Batch Iroha.Isi.Custody.Settlement
open Iroha.Isi.Asset.Numeric (Plan W)

def sort2 {α : Type} (le : α → α → Bool) : List α → List α
  | [a, b] => if le a b then [a, b] else [b, a]
  | l => l

theorem mergeSort_le2 {α : Type} (le : α → α → Bool) (l : List α) (h : l.length ≤ 2) :
    l.mergeSort le = sort2 le l := by
  match l, h with
  | [], _ => simp [sort2]
  | [a], _ => simp [sort2]
  | [a, b], _ =>
    simp [sort2, List.mergeSort]
    by_cases hab : le a b = true <;> simp [hab]

def sorter {α : Type} (l : List α) (le : α → α → Bool) : List α :=
  if l.length ≤ 2 then sort2 le l else l.mergeSort le

theorem sorter_eq {α : Type} (l : List α) (le : α → α → Bool) : sorter l le = l.mergeSort le := by
  unfold sorter
  by_cases h : l.length ≤ 2
  · simp [h, mergeSort_le2 le l h]
  · simp [h]

def aggregate' (w : W) (ps : List Plan) : Except Err Aggregate := do
  let _ ← uidCheck w ps
  let keys := allKeys ps
  let initial := keys.map (fun k => (k,w.ledger.amount k))
  let v ← ps.foldlM (stage w) ⟨w.ledger.amount,[]⟩
  for k in sorter (ps.map Plan.source).eraseDups (fun x y => Numeric.tokenKey x ≤ Numeric.tokenKey y) do
    Numeric.moderation w.fam.custody k (v.amount k)
  for p in ps do
    Numeric.reserveFloor w.fam.custody w.ledger p.source (v.amount p.source)
  let cs ← ps.foldlM (fun gs p => accumulate gs (p.source.account,p.source.definition) p) []
  let cs := sorter cs (fun a b => [a.key.1.id,a.key.2.id] ≤ [b.key.1.id,b.key.2.id])
  let controls ← cs.mapM (prepareControl w)
  let rs ← ps.foldlM (fun gs p => match p.retail with
    | none => pure gs
    | some u => accumulate gs u.key p) []
  let rs := sorter rs (fun a b => usageOrder a.key ≤ usageOrder b.key)
  let usage ← rs.mapM (prepareRetail w)
  return ⟨v.plans.reverse,initial,controls,usage⟩

theorem aggregate'_eq : aggregate' = Batch.aggregate := by
  funext w ps
  unfold aggregate' Batch.aggregate
  simp only [sorter_eq]
  rfl

/-! ### The registered programs with the kernel-evaluable aggregation -/

open Iroha.Isi.Custody.Settlement.AssetPair in
def exec' (env : Identity) (tag : Tag) (bytes : List UInt8) (a : AccountId) (x y : Leg) :
    Prog Numeric.State Unit := do
  let ps ← both x y
  let ag ← Numeric.read fun w => aggregate' w [ps.1,ps.2]
  executePrepared env tag bytes a ag

theorem exec'_eq : @exec' = @AssetPair.exec := by
  funext env tag bytes a x y
  unfold exec' AssetPair.exec
  rw [aggregate'_eq]

open Bilateral Combined in
def bilateral' (k : Kind) (c : Context) (a : AccountId) (p : Proposal) : Prog Full Unit := do
  let ps ← preflight c.encoding k a p
  let _ ← (AssetPair.both ps.1 ps.2).lift assetLens
  let bytes ← expect (c.encodeBinding p.id (c.encoding.hash k p) p.order p.atomicity) .malformed
  let ls := ordered p.order ps.1 ps.2
  (exec' c.transcript .settlement bytes a ls.1 ls.2).lift assetLens
  modifyFam (publish c k a p ps)

theorem bilateral'_eq : @bilateral' = @Bilateral.exec := by
  funext k c a p
  unfold bilateral' Bilateral.exec
  rw [exec'_eq]

open Iroha.Isi.Custody.Repo Combined in
def settlePlan' (env : AssetExec) (a : AccountId) (p : Iroha.Isi.Custody.Repo.Plan) : Prog Full Unit := do
  (exec' env .repo p.binding a p.cash p.collateral).lift assetLens
  modifyFam fun f => {f with localState := store f.localState p.nextRow}

open Iroha.Isi.Custody.Repo in
theorem settlePlan'_eq : @settlePlan' = @settlePlan := by
  funext env a p
  unfold settlePlan' settlePlan
  rw [exec'_eq]

open Iroha.Isi.Custody.Repo Combined in
def opening' (e : Encoding) (env : AssetExec) (a : AccountId) (t : Terms) (tm : Nat) : Prog Full Unit := do
  let p ← (Opening.prepare e a t tm).lift localLens
  settlePlan' env a p

open Iroha.Isi.Custody.Repo Combined in
def closing' (e : Encoding) (env : AssetExec) (a : AccountId) (id tm : Nat) : Prog Full Unit := do
  let p ← (Closing.prepare e a id tm).lift localLens
  settlePlan' env a p

open Iroha.Isi.Custody.Repo in
theorem opening'_eq : @opening' = @Opening.exec := by
  funext e env a t tm
  unfold opening' Opening.exec
  rw [settlePlan'_eq]

open Iroha.Isi.Custody.Repo in
theorem closing'_eq : @closing' = @Closing.exec := by
  funext e env a id tm
  unfold closing' Closing.exec
  rw [settlePlan'_eq]

end Iroha.Isi.Witness.Sort
