import Iroha.Isi.Custody.LockReachable

/-! Solvency at a physical custody partition, conditional on segregation of sources and
consistency of routing. These hypotheses are stated on movement endpoints and amounts.
The asset/retail kernel must discharge them to apply this result to an execution. -/
namespace Iroha.Isi.Custody.Locks

structure Flow where
  incoming : Nat := 0
  outgoing : Nat := 0

def flowAt (src dst key : AssetKey) (n : Nat) : Flow :=
  if src = dst then {} else ⟨if key = dst then n else 0, if key = src then n else 0⟩

def flow (k : Kernel) (d : AssetDefId) (key : AssetKey) (x : Leg) : Flow :=
  match k.route d x.src x.dst with
  | none => {}
  | some (ss,ds) => flowAt ⟨x.src,d,ss⟩ ⟨x.dst,d,ds⟩ key x.amount

def flows (k : Kernel) (d : AssetDefId) (key : AssetKey) : List Leg → Flow
  | [] => {}
  | x::rest =>
    let a := flow k d key x
    let b := flows k d key rest
    ⟨a.incoming + b.incoming,a.outgoing + b.outgoing⟩

theorem Moved.balance {k d xs l l'} (h : Moved k d xs l l') (key : AssetKey) :
    l'.amount key + (flows k d key xs).outgoing = l.amount key + (flows k d key xs).incoming := by
  induction xs generalizing l with
  | nil => cases h; rfl
  | cons x rest ih =>
    obtain ⟨mid,⟨_,ss,ds,route,_,hm⟩,ht⟩ := h
    obtain ⟨_,hle,_,_,_,_,_,_,hb⟩ := Ledger.move_ok hm
    have ht := ih ht
    let src : AssetKey := ⟨x.src,d,ss⟩
    let dst : AssetKey := ⟨x.dst,d,ds⟩
    have one : mid.amount key + (flow k d key x).outgoing =
        l.amount key + (flow k d key x).incoming := by
      change x.amount ≤ l.amount src at hle
      have he := hb key
      change mid.amount key = (if src = dst then _ else if key = src then _ else if key = dst then _ else _) at he
      simp only [flow,route]
      change mid.amount key + (flowAt src dst key x.amount).outgoing =
        l.amount key + (flowAt src dst key x.amount).incoming
      change mid.amount key = (if src = dst then l.amount key else if key = src then l.amount src - x.amount
        else if key = dst then l.amount dst + x.amount else l.amount key) at he
      by_cases hd : src = dst <;> by_cases hs : key = src <;> by_cases hd' : key = dst <;>
        simp only [flowAt,hd,hs,hd',if_true,if_false] at he ⊢ <;> simp_all <;> omega
    simp only [flows]
    omega

def liabilityAt (key : AssetKey) (scopeFor : Escrow.Id → Scope) : Option Escrow.Row → Nat
  | none => 0
  | some r => if key = ⟨r.custody,r.definition,scopeFor r.id⟩ then r.remaining else 0

def outstanding (ks : List Escrow.Id) (w : World State) (k : AssetKey) (sc : Escrow.Id → Scope) :=
  (ks.map fun i => liabilityAt k sc (rows w i)).sum

private theorem updatedSum {α : Type} (z : Nat → α) (f : α → Nat) (i : Nat) (x : α)
    (ks : List Nat) (hn : ks.Nodup) (hi : i ∈ ks) :
    (ks.map (fun j => f (Escrow.put z i x j))).sum + f (z i) =
      (ks.map (fun j => f (z j))).sum + f x := by
  induction ks with
  | nil => cases hi
  | cons hd tl ih =>
    obtain ⟨hne,hn⟩ := List.nodup_cons.mp hn
    by_cases he : hd = i
    · subst hd
      have hm : tl.map (fun j => f (Escrow.put z i x j)) = tl.map (fun j => f (z j)) := by
        apply List.map_congr_left
        intro j hj
        have hn' : j ≠ i := fun e => hne (e ▸ hj)
        simp [Escrow.put,hn']
      simp only [List.map_cons,List.sum_cons,hm]
      have hx : Escrow.put z i x i = x := if_pos rfl
      rw [hx]
      omega
    · have hm := ih hn ((List.mem_cons.mp hi).resolve_left (Ne.symm he))
      simp only [List.map_cons,List.sum_cons]
      have : Escrow.put z i x hd = z hd := if_neg he
      rw [this]
      omega

private theorem successor_custody {r r' now m} (h : successor r now m = some r') :
    r'.custody = r.custody ∧ r'.definition = r.definition := by
  cases m with
  | draw q e =>
    simp only [successor,Option.bind_eq_bind,Option.bind_eq_some_iff,Option.pure_def,
      Option.some.injEq] at h
    obtain ⟨_,_,he⟩ := h
    split at he <;> cases he <;> exact ⟨rfl,rfl⟩
  | cancel _ => cases h; exact ⟨rfl,rfl⟩
  | expire => cases h; exact ⟨rfl,rfl⟩

/-- A concrete route discipline at one key. Every successful opening in the finite domain
credits its assigned bucket in full; funding leaves existing custody untouched. A mutation
may debit that partition only up to the amount relinquished by the corresponding retained row.
The comparisons use the endpoint flow computed from the resolved legs before their execution. -/
inductive Routed (ks : List Escrow.Id) (k : AssetKey) (sc : Escrow.Id → Scope) :
    World State → World State → Prop where
  | start {w w' a i o p} (run : (openLock a i o).run w = .ok ((),w'))
      (planOK : prepareOpen w a i o = some p) (member : i.id ∈ ks)
      (flowOK : let atKey := flows w.fam.escrow.context.kernel p.row.definition k [fundLeg p.row]
                atKey.outgoing = 0 ∧ liabilityAt k sc (some p.row) ≤ atKey.incoming) :
      Routed ks k sc w w'
  | pay {w w' a c id m p} (run : (mutate a c id m).run w = .ok ((),w'))
      (planOK : plan w.fam w.ledger a c id m = some p) (member : id ∈ ks)
      (flowOK : let r := p.previous
                (flows w.fam.escrow.context.kernel r.definition k p.legs).outgoing ≤
                  if k = ⟨r.custody,r.definition,sc r.id⟩ then debit r m else 0) :
      Routed ks k sc w w'

private theorem fund_bound {newSum oldSum due cashNew cashOld incoming outgoing : Nat}
    (sum : newSum = oldSum + due) (backed : oldSum ≤ cashOld)
    (flowEq : cashNew + outgoing = cashOld + incoming)
    (outEq : outgoing = 0) (credit : due ≤ incoming) : newSum ≤ cashNew := by omega

private theorem pay_bound {newSum oldSum due due' cashNew cashOld incoming outgoing allowed : Nat}
    (sum : newSum + due = oldSum + due') (backed : oldSum ≤ cashOld)
    (flowEq : cashNew + outgoing = cashOld + incoming) (budget : due' + allowed = due)
    (charge : outgoing ≤ allowed) : newSum ≤ cashNew := by omega

theorem Routed.solvent {ks k sc w w'} (hs : Routed ks k sc w w') (hn : ks.Nodup)
    (hk : Keyed w) (hb : outstanding ks w k sc ≤ w.ledger.amount k) :
    outstanding ks w' k sc ≤ w'.ledger.amount k := by
  unfold outstanding at *
  cases hs with
  | @start a i o p run hp hi hf =>
    obtain ⟨pp,hpp,_,_,l,hl,s,hstore,rfl⟩ := open_ok.mp run
    rw [hp] at hpp; cases hpp
    have ⟨habs,he,_⟩ := prepareOpen_shape hp
    have hid : p.row.id = i.id := by rw [he]; rfl
    have hrows := recordOpening_rows hstore
    change (rows (⟨l,w.authz,s⟩ : World State)) = Escrow.put (rows w) p.row.id (some p.row) at hrows
    rw [hrows,hid]
    have sum := updatedSum (rows w) (liabilityAt k sc) i.id (some p.row) ks hn hi
    change rows w i.id = none at habs
    rw [habs] at sum
    have money := Moved.balance hl k
    have same : (ensured w p.row.custody).amount k = w.ledger.amount k := by
      unfold ensured; split <;> rfl
    rw [same] at money
    dsimp only at hf
    have zero := hf.1
    have credit := hf.2
    change (ks.map (fun j => liabilityAt k sc (Escrow.put (rows w) i.id (some p.row) j))).sum ≤ l.amount k
    have noDebt : liabilityAt k sc none = 0 := rfl
    rw [noDebt,Nat.add_zero] at sum
    exact fund_bound sum hb money zero credit
  | @pay a c id m p run hp hi hf =>
    obtain ⟨pp,hpp,l,hl,r,hr,s,hs,rfl⟩ := mutate_ok.mp run
    rw [hp] at hpp; cases hpp
    obtain ⟨_,_,_,hrow,_,_,_,_,_⟩ := plan_ok.mp hp
    change rows w id = some p.previous at hrow
    have ⟨hid,_,hrem⟩ := successor_budget hr
    have ⟨hc,hd⟩ := successor_custody hr
    have orig := hk _ _ hrow
    have hrows := write_rows hs
    change (rows (⟨l,w.authz,s⟩ : World State)) = Escrow.put (rows w) r.id (some r) at hrows
    rw [hrows,hid,orig]
    have sum := updatedSum (rows w) (liabilityAt k sc) id (some r) ks hn hi
    rw [hrow] at sum
    have money := Moved.balance hl k
    dsimp only at hf
    change _ ≤ l.amount k
    have before : liabilityAt k sc (some p.previous) =
      (if k = ⟨p.previous.custody,p.previous.definition,sc p.previous.id⟩ then p.previous.remaining else 0) := rfl
    have after : liabilityAt k sc (some r) =
      (if k = ⟨p.previous.custody,p.previous.definition,sc p.previous.id⟩ then r.remaining else 0) := by
      simp only [liabilityAt,hid,hc,hd]
    rw [before,after] at sum
    apply pay_bound sum hb money _ hf
    split <;> simp_all

inductive RoutedHistory (ks k sc) : World State → World State → Prop where
  | refl w : RoutedHistory ks k sc w w
  | step {first prev next} : RoutedHistory ks k sc first prev → Routed ks k sc prev next →
      RoutedHistory ks k sc first next

/-- Every prefix preserves coverage of the sum of open obligations, including several locks
assigned to the same partition. The theorem gives no cross-kernel asset-policy guarantee. -/
theorem RoutedHistory.solvent {ks k sc first last} (h : RoutedHistory ks k sc first last)
    (hn : ks.Nodup) (hk : Keyed first) (hb : outstanding ks first k sc ≤ first.ledger.amount k) :
    outstanding ks last k sc ≤ last.ledger.amount k := by
  suffices Keyed last ∧ outstanding ks last k sc ≤ last.ledger.amount k from this.2
  induction h with
  | refl => exact ⟨hk,hb⟩
  | @step prev next _ s ih =>
    have step : Step prev next := by
      cases s with
      | start run _ _ _ => exact Step.opening run
      | pay run _ _ _ => exact Step.mutation run
    exact ⟨step.keyed ih.1,s.solvent hn ih.1 ih.2⟩

end Iroha.Isi.Custody.Locks
