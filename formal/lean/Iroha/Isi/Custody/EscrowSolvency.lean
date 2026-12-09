import Iroha.Isi.Custody.EscrowBalances

/-! Aggregate solvency of every reachable marketplace/conditional escrow state in the
movement projection. Balances are summed across the covered partitions, obligations across
the actual escrow table. Custody addresses need not be injective in the hash input. -/
namespace Iroha.Isi.Custody.Escrow

def solvent (w : World State) (ks : List Scope) : Prop :=
  ∀ b, owed w.fam.tables b ≤ balance w.ledger ks b

private theorem member_le {α : Type} {x : α} {xs : List α} (f : α → Nat) (h : x ∈ xs) :
    f x ≤ sumBy xs f := by
  induction xs with
  | nil => cases h
  | cons y ys ih =>
    rcases List.mem_cons.mp h with rfl|ht
    · simp [sumBy]
    · have := ih ht
      simp only [sumBy,List.map_cons,List.sum_cons] at *
      omega

private theorem source_owed_zero {t : Tables} {d a} (h : existingCustody t d a = false) :
    owed t ⟨a,d⟩ = 0 := by
  have noneMatch (i) (hi : i ∈ t.rowKeys) : due ⟨a,d⟩ (t.rows i) = 0 := by
    cases hr : t.rows i with
    | none => rfl
    | some r =>
      have hh : ¬ (r.definition = d ∧ r.custody = a) := by
        rintro ⟨hd,hc⟩
        have hSome : existingCustody t d a = true :=
          List.any_eq_true.mpr ⟨i,hi,by simp [hr,hd,hc]⟩
        simp [h] at hSome
      by_cases eq : bucket r = ⟨a,d⟩
      · exact False.elim (hh ⟨congrArg Bucket.asset eq,congrArg Bucket.owner eq⟩)
      · simp [due,eq]
  unfold owed sumBy
  rw [List.map_congr_left (g := fun _ => 0) noneMatch]
  generalize t.rowKeys = keys
  clear noneMatch
  induction keys <;> simp_all

private theorem balance_withAccount (l : Ledger) (a : AccountId) (ks : List Scope) (b : Bucket) :
    balance (withAccount l a) ks b = balance l ks b := by
  cases ha : l.account a <;> simp [withAccount,ha,balance,Ledger.amount]

private theorem opening_solvent {w : World State} {s : State} {r : Row} {l pr}
    {ks : List Scope} (hn : ks.Nodup) (hc : covers w.fam.context.kernel ks)
    (hi : indexed w.fam.tables) (hv : solvent w ks) (hf : funded w.fam r (withAccount w.ledger r.custody) l)
    (hw : written w.fam r pr = some s) (hr : r.remaining = r.amount) :
    solvent ⟨l,w.authz,s⟩ ks := by
  obtain ⟨_,empty,_,hsrc,move⟩ := hf
  intro b
  change owed s.tables b ≤ balance l ks b
  have old := hv b
  have update := written_owed hw hi b
  have delta := moved_balance move hn hc b
  rw [balance_withAccount] at delta
  rw [empty] at update
  simp only [due,Option.map_none,Option.getD_none,Option.map_some,Option.getD_some,Nat.add_zero,hr] at update
  by_cases source : b = ⟨r.seller,r.definition⟩
  · have zero : owed w.fam.tables b = 0 := source ▸ source_owed_zero hsrc
    by_cases dst : b = bucket r
    · have enough : r.amount ≤ balance w.ledger ks b := by
        obtain ⟨_,src,dest,route,_,hm⟩ := move
        have bound := (Ledger.move_ok hm).2.1
        have hm' := (hc _ _ _ _ _ route).1
        have hsum := member_le (fun sc => (withAccount w.ledger r.custody).amount
          ⟨r.seller,r.definition,sc⟩) hm'
        change _ ≤ balance (withAccount w.ledger r.custody) ks ⟨r.seller,r.definition⟩ at hsum
        rw [balance_withAccount] at hsum
        simpa [source] using Nat.le_trans bound hsum
      have hd : b = ⟨r.custody,r.definition⟩ := dst
      rw [if_pos source,if_pos hd] at delta
      rw [if_pos dst.symm,zero] at update
      omega
    · rw [if_neg (Ne.symm dst),zero] at update
      omega
  · rw [if_neg source,Nat.add_zero] at delta
    by_cases dst : b = bucket r
    · have hd : b = ⟨r.custody,r.definition⟩ := dst
      rw [if_pos hd] at delta
      rw [if_pos dst.symm] at update
      omega
    · have hd : b ≠ ⟨r.custody,r.definition⟩ := dst
      rw [if_neg hd] at delta
      rw [if_neg (Ne.symm dst)] at update
      omega

private theorem payments_floor {s : State} {r : Row} {ls l l'} {ks : List Scope} (hn : ks.Nodup)
    (hc : covers s.context.kernel ks) (h : Payments s r ls l l') (b : Bucket) :
    balance l ks b ≤ balance l' ks b + (if b = bucket r then legTotal ls else 0) := by
  induction ls generalizing l with
  | nil => cases h; simp [legTotal]
  | cons x tail ih =>
    obtain ⟨a,q⟩ := x
    obtain ⟨m,⟨_,hm⟩,ht⟩ := h
    have mid := moved_balance hm hn hc b
    have rest := ih ht
    by_cases eq : b = bucket r
    · have heq : b = ⟨r.custody,r.definition⟩ := eq
      rw [if_pos heq] at mid
      simp only [if_pos eq,legTotal,List.map_cons,List.sum_cons] at rest ⊢
      omega
    · have heq : b ≠ ⟨r.custody,r.definition⟩ := eq
      rw [if_neg heq,Nat.add_zero] at mid
      simp only [if_neg eq,Nat.add_zero] at rest ⊢
      omega

private theorem finished_solvent {w w' : World State} {r n : Row} {ls} {ks : List Scope}
    (hn : ks.Nodup) (hc : covers w.fam.context.kernel ks) (hi : indexed w.fam.tables)
    (hv : solvent w ks) (old : w.fam.tables.rows r.id = some r)
    (acct : accounted r n ls) (h : Finished w w' r n ls) : solvent w' ks ∧ indexed w'.fam.tables := by
  obtain ⟨l,hl,s,hw,rfl⟩ := h
  refine ⟨?_,written_indexed hw hi⟩
  obtain ⟨hid,hd,hc',sum⟩ := acct
  have bk : bucket n = bucket r := by simp [bucket,hc',hd]
  intro b
  change owed s.tables b ≤ balance l ks b
  have oldBound := hv b
  have change := written_owed hw hi b
  rw [hid,old] at change
  have floor := payments_floor hn hc hl b
  by_cases eq : b = bucket r
  · simp only [due,Option.map_some,Option.getD_some,bk,if_pos eq.symm] at change
    rw [if_pos eq] at floor
    omega
  · simp only [due,Option.map_some,Option.getD_some,bk,if_neg (Ne.symm eq),Nat.add_zero] at change
    rw [if_neg eq,Nat.add_zero] at floor
    omega

theorem solvent_step {w w' : World State} {ks : List Scope} (hn : ks.Nodup)
    (hc : covers w.fam.context.kernel ks) (hi : indexed w.fam.tables)
    (hrows : coherent w.fam.tables.rows) (hv : solvent w ks) (hs : Step w w') :
    solvent w' ks ∧ indexed w'.fam.tables := by
  obtain ⟨c,h⟩ := hs
  cases c with
  | fresh m t a =>
    obtain ⟨p,hp,_,l,hm,_,s,hw,rfl⟩ := fresh_ok.mp h
    obtain ⟨_,_,_,_,_,ham⟩ := prepare_shape hp
    exact ⟨opening_solvent hn hc hi hv hm hw ham,written_indexed hw hi⟩
  | progress p id a =>
    obtain ⟨_,_,r,hr,_,_,s,hw,rfl⟩ := progress_ok.mp h
    have hid := (hrows _ _ hr).1
    have acc : accounted r (p.update a w.fam.context.now r) [] := by
      cases p <;> simp [accounted,Progress.update,legTotal]
    apply finished_solvent hn hc hi hv (hid ▸ hr) acc
    exact ⟨w.ledger,rfl,s,hw,rfl⟩
  | exit x id a =>
    obtain ⟨_,_,r,hr,⟨n,ls⟩,hp,hf⟩ := exit_ok.mp h
    obtain ⟨hid,hrow⟩ := hrows _ _ hr
    exact finished_solvent hn hc hi hv (hid ▸ hr) (exit_accounted hrow hp) hf
  | attest id e a =>
    obtain ⟨_,r,hr,o,_,mid,hm,⟨n,ls⟩,hp,hf⟩ := attest_ok.mp h
    obtain ⟨hid,_⟩ := hrows _ _ hr
    exact finished_solvent hn hc hi hv (hid ▸ hr) (attest_accounted hm hp) hf

/-- Every account's holdings of each definition cover *all* remaining obligations
assigned to it together. Includes every opening, progress step, close and time advance.
The finite scope universe must cover the routed partitions of movements in the trace. -/
theorem solvent_reachable {start w : World State} {ks : List Scope} (hn : ks.Nodup)
    (hc : ∀ m, Reaches start m → covers m.fam.context.kernel ks)
    (hi : indexed start.fam.tables) (hrows : coherent start.fam.tables.rows)
    (hv : solvent start ks) (reach : Reaches start w) :
    solvent w ks ∧ indexed w.fam.tables := by
  induction reach with
  | refl => exact ⟨hv,hi⟩
  | clock _ _ _ ih => exact ih
  | next before step ih =>
    exact solvent_step hn (hc _ before) ih.2 (reachable_coherent hrows before) ih.1 step

theorem solvent_from_empty {start w : World State} {ks : List Scope} (hn : ks.Nodup)
    (hc : ∀ m, Reaches start m → covers m.fam.context.kernel ks)
    (empty : ∀ id, start.fam.tables.rows id = none) (keys : start.fam.tables.rowKeys = [])
    (reach : Reaches start w) : ∀ b, owed w.fam.tables b ≤ balance w.ledger ks b := by
  apply (solvent_reachable hn hc ?_ ?_ ?_ reach).1
  · exact ⟨keys ▸ List.nodup_nil,fun id _ h => by simp [empty id] at h⟩
  · exact fun id _ h => by simp [empty id] at h
  · intro b
    simp [owed,keys,sumBy]

end Iroha.Isi.Custody.Escrow
