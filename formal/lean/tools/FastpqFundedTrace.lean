import FastpqFundedSlice
import FastpqFundedHistory

/-! A balance path has a single owner, determined by the dictionary.
Use full asset names when counting live balances across a tape. The
selected transfer gate uses the incarnation in its own namespace.
Relabelling leaves the execution of the original entries unchanged. -/
namespace Fastpq.Security.FundedTrace
open FundedTape
open FundedKey (Asset Port encode name)
open FundedHistory (History Owned chronology initial finish)
open FundedIntervals (Table)
open EffectExecution (State Entry execute)
set_option maxHeartbeats 1800000
set_option maxRecDepth 8192

def code (a : Asset) := StatementBinding.name (name a)

theorem code_eq {a b} : code a = code b ↔ a = b :=
  ⟨fun h => FundedKey.name_eq.mp (StatementBinding.name_eq h),fun h => congrArg code h⟩

def port (tab : Table) (p : UInt32) := FundedKey.read ((tab.raw p.toNat).getD [])

def balance : Port → Option Nat
  | .balance i k => some (code ⟨k.definition,i⟩)
  | _ => none

def owner (tab : Table) (p : UInt32) :=
  if (tab.raw p.toNat).isSome then balance (port tab p) else none

theorem vacant {tab : Table} {p : UInt32} (empty : tab.raw p.toNat = none) :
    owner tab p = none := by simp [owner,empty]

def label (tab : Table) (u : Entry) :=
  {u with asset := code (port tab u.first.path).asset}

def trace (o : Result) := o.rows.map (label o.table)

theorem paths {t lim o} {i : Nat} {e : Effect} {u : Entry} (pass : prepare t lim = some o) (hit : t[i]? = some e)
    (row : o.rows[i]? = some u) :
    port o.table u.first.path = e.op.ports.1 ∧ port o.table u.second.path = e.op.ports.2 ∧
    (label o.table u).asset = code e.asset ∧ Owned (owner o.table) (label o.table u) := by
  obtain ⟨_,_,idx,d,_⟩ := selected pass hit
  rw [row] at idx
  cases idx
  obtain ⟨same,kind,a,b⟩ := FundedSlice.addresses d
  have valid := (FundedDictionary.built (prepared pass).1).1
  have left : port o.table u.first.path = e.op.ports.1 := by
    rw [port,(FundedDictionary.inverse valid _ _).mp a,Option.getD_some,FundedKey.recover]
  have right : port o.table u.second.path = e.op.ports.2 := by
    rw [port,(FundedDictionary.inverse valid _ _).mp b,Option.getD_some,FundedKey.recover]
  have occupied {p : UInt32} {k} (found : FundedDictionary.locate o.table k = some p) :
      owner o.table p = balance (port o.table p) := by
    have live : (o.table.raw p.toNat).isSome = true := by
      rw [(FundedDictionary.inverse valid _ _).mp found];rfl
    simp only [owner,live,↓reduceIte]
  refine ⟨left,right,by simp only [label,left,Effect.asset],?_⟩
  simp only [Owned,FundedHistory.firstBalance,FundedHistory.secondBalance,label,occupied a,occupied b,left,right,kind]
  cases h : e.op <;>
    simp only [Effect.asset,h,Op.ports,Port.asset] at same <;>
    simp [Op.ports,Op.kind,balance,Port.asset]
  exact congrArg code same.symm

theorem checked {t lim o} (pass : prepare t lim = some o) :
    (∀ u ∈ trace o, EffectExecution.check u = true) ∧
    (∀ u ∈ trace o, Owned (owner o.table) u) := by
  have good : ∀ u ∈ o.rows, EffectExecution.check (label o.table u) = true ∧
      Owned (owner o.table) (label o.table u) := by
    intro u mem
    obtain ⟨i,row⟩ := List.mem_iff_getElem?.mp mem
    have size := (indexed (prepared pass).2).1
    have lt := (List.getElem?_eq_some_iff.mp row).choose
    have hit := List.getElem?_eq_getElem (l := t) (i := i) (by omega)
    obtain ⟨_,_,idx,_,ar⟩ := selected pass hit
    rw [row] at idx
    cases idx
    exact ⟨ar,(paths pass hit row).2.2.2⟩
  constructor <;> intro u mem <;> obtain ⟨v,occ,rfl⟩ := List.mem_map.mp mem
  · exact (good v occ).1
  · exact (good v occ).2

theorem execution (tab : Table) (rows : List Entry) (s : State) :
    execute s (rows.map (label tab)) = execute s rows := by
  induction rows generalizing s with
  | nil => rfl
  | cons u us ih =>
    simp only [execute,List.map_cons,List.foldlM_cons] at ih ⊢
    change (EffectExecution.applyEntry s u >>= _) = _
    exact congrArg (fun f => EffectExecution.applyEntry s u >>= f) (funext ih)

def Serial (o : Result) (h : FundedHistory.History) :=
  (∀ s : State, execute (initial (trace o) s) o.rows = some (finish h s) ∧
      (execute s o.rows = some (finish h s) ↔ initial (trace o) s = s)) ∧
  (∀ a, Effects.sumFor a Effects.balanceChange ((trace o).map EffectExecution.view) =
        Effects.sumFor a Effects.supplyChange ((trace o).map EffectExecution.view)) ∧
  ∀ xs e ys, trace o = xs ++ e::ys → e.kind = .retire →
    (∀ next ∈ ys, next.asset ≠ e.asset) ∧
    ∀ k v, owner o.table k = some e.asset → h.last k = some v → QuantityWords.units v = 0

theorem serial {t lim o h} (pass : prepare t lim = some o) (order : chronology (trace o) = some h) :
    Serial o h := by
  obtain ⟨ar,owned⟩ := checked pass
  refine ⟨fun s => ?_,fun a => ?_,fun xs e ys eq tag => ?_⟩
  · rw [← execution o.table,← execution o.table o.rows s]
    exact ⟨FundedHistory.serial ar order s,FundedHistory.agreement ar order s⟩
  · let zero : QuantityWords.Units := ⟨List.replicate 19 0,by simp,0⟩
    exact EffectExecution.conserved a (FundedHistory.serial ar order (fun _ => zero))
  · rw [eq] at order owned
    exact ⟨(FundedHistory.retirement order tag).2.2,fun _ _ key seen =>
      FundedHistory.retired_zero order tag owned key seen⟩

end Fastpq.Security.FundedTrace
