import Iroha.Isi.Custody.EscrowAccounting

/-! Account-level custody accounting aggregates the exact balance partitions named in
`scopes`. It permits different routed source and destination scopes and shared custody
keys across records. The theorem requires the list to cover every route being accounted. -/
namespace Iroha.Isi.Custody.Escrow

def sumBy {α : Type} (xs : List α) (f : α → Nat) := (xs.map f).sum

private theorem sum_equation {α : Type} (xs : List α) {f g h j : α → Nat}
    (eqn : ∀ x, f x + g x = h x + j x) : sumBy xs f + sumBy xs g = sumBy xs h + sumBy xs j := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    simp only [sumBy,List.map_cons,List.sum_cons] at ih ⊢
    have := eqn x
    omega

private theorem sum_absent {α : Type} [DecidableEq α] (xs : List α) (k : α) (q : Nat)
    (hn : k ∉ xs) : sumBy xs (fun x => if x = k then q else 0) = 0 := by
  induction xs with
  | nil => rfl
  | cons a xs ih =>
    have ne : a ≠ k := by rintro rfl; exact hn List.mem_cons_self
    simpa [sumBy,ne] using ih (fun h => hn (List.mem_cons_of_mem a h))

private theorem sum_one {α : Type} [DecidableEq α] (xs : List α) (k : α) (q : Nat) (hn : xs.Nodup)
    (hm : k ∈ xs) : sumBy xs (fun x => if x = k then q else 0) = q := by
  induction xs with
  | nil => cases hm
  | cons a xs ih =>
    obtain ⟨hne,hnd⟩ := List.nodup_cons.mp hn
    by_cases e : a = k
    · subst a
      simp only [sumBy,List.map_cons,List.sum_cons]
      exact Nat.add_zero _ ▸ congrArg (q + ·) (sum_absent xs k q hne)
    · simpa [sumBy,e] using ih hnd ((List.mem_cons.mp hm).resolve_left (Ne.symm e))

structure Bucket where
  owner : AccountId
  asset : AssetDefId
  deriving DecidableEq

def bucket (r : Row) : Bucket := ⟨r.custody,r.definition⟩

def balance (l : Ledger) (ks : List Scope) (b : Bucket) :=
  sumBy ks (fun sc => l.amount ⟨b.owner,b.asset,sc⟩)

def covers (k : Kernel) (ks : List Scope) : Prop :=
  ∀ d a b s t, k.route d a b = some (s,t) → s ∈ ks ∧ t ∈ ks

/-- Double-entry accounting for an arbitrary account/definition pair over all its routed partitions. -/
theorem moved_balance {k cls d src dst q l l'} (h : Moved k cls d src dst q l l')
    {ks : List Scope} (hn : ks.Nodup) (hc : covers k ks) (b : Bucket) :
    balance l' ks b + (if b = ⟨src,d⟩ then q else 0) =
      balance l ks b + (if b = ⟨dst,d⟩ then q else 0) := by
  obtain ⟨_,s,t,hr,_,hm⟩ := h
  obtain ⟨hs,ht⟩ := hc _ _ _ _ _ hr
  obtain ⟨_,hle,_,_,_,_,_,_,ham⟩ := Ledger.move_ok hm
  let source : AssetKey := ⟨src,d,s⟩
  let dest : AssetKey := ⟨dst,d,t⟩
  let key := fun sc => (⟨b.owner,b.asset,sc⟩ : AssetKey)
  let debit := if b = ⟨src,d⟩ then q else 0
  let credit := if b = ⟨dst,d⟩ then q else 0
  have agg := sum_equation ks (f := fun sc => l'.amount (key sc))
    (g := fun sc => if sc = s then debit else 0) (h := fun sc => l.amount (key sc))
    (j := fun sc => if sc = t then credit else 0) (by
      intro sc
      dsimp only
      have keyS : key sc = source ↔ b = ⟨src,d⟩ ∧ sc = s := by cases b; simp [key,source,and_assoc]
      have keyD : key sc = dest ↔ b = ⟨dst,d⟩ ∧ sc = t := by cases b; simp [key,dest,and_assoc]
      have ds : (if sc = s then debit else 0) = (if key sc = source then q else 0) := by
        simp only [keyS]
        by_cases ea : b = ⟨src,d⟩ <;> by_cases es : sc = s <;> simp [ea,es,debit]
      have dt : (if sc = t then credit else 0) = (if key sc = dest then q else 0) := by
        simp only [keyD]
        by_cases ea : b = ⟨dst,d⟩ <;> by_cases es : sc = t <;> simp [ea,es,credit]
      rw [ds,dt,ham (key sc)]
      change (if source = dest then _ else if key sc = source then _ else if key sc = dest then _ else _) +
        (if key sc = source then q else 0) = _ + (if key sc = dest then q else 0)
      by_cases eq : source = dest
      · simp [eq]
      · by_cases hs' : key sc = source
        · simp only [if_neg eq,hs',Nat.add_zero]
          exact Nat.sub_add_cancel hle
        · simp only [if_neg eq,if_neg hs',Nat.add_zero]
          by_cases ht' : key sc = dest
          · simp [ht',dest]
          · simp only [if_neg ht',Nat.add_zero])
  rw [sum_one ks s debit hn hs,sum_one ks t credit hn ht] at agg
  exact agg

def due (b : Bucket) (r : Option Row) := (r.map (fun x => if bucket x = b then x.remaining else 0)).getD 0

def owed (t : Tables) (b : Bucket) := sumBy t.rowKeys (fun i => due b (t.rows i))

def indexed (t : Tables) : Prop := t.rowKeys.Nodup ∧ ∀ i r, t.rows i = some r → i ∈ t.rowKeys

theorem written_keys {s s' : State} {r pr} (h : written s r pr = some s') :
    s'.tables.rowKeys = if r.id ∈ s.tables.rowKeys then s.tables.rowKeys else r.id :: s.tables.rowKeys := by
  simp only [written, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
  obtain ⟨_,_,t,ht,he⟩ := h
  cases he
  obtain ⟨_,_,rfl⟩ := Option.map_eq_some_iff.mp ht
  simp [publish]

theorem written_indexed {s s' : State} {r pr} (h : written s r pr = some s') (hi : indexed s.tables) :
    indexed s'.tables := by
  obtain ⟨hn,hm⟩ := hi
  constructor
  · rw [written_keys h]; split <;> simp_all
  · intro i n hh
    rw [written_rows h] at hh
    rw [written_keys h]
    by_cases he : i = r.id
    · subst i; split <;> simp_all
    · have hmem := hm i n (by simpa [put,he] using hh)
      split <;> simp_all

theorem written_owed {s s' : State} {r pr} (h : written s r pr = some s') (hi : indexed s.tables) (b : Bucket) :
    owed s'.tables b + due b (s.tables.rows r.id) = owed s.tables b + due b (some r) := by
  unfold owed
  rw [written_keys h,written_rows h]
  by_cases hm : r.id ∈ s.tables.rowKeys
  · rw [if_pos hm]
    have eq := sum_equation s.tables.rowKeys
      (f := fun i => due b (put s.tables.rows r.id (some r) i))
      (g := fun i => if i = r.id then due b (s.tables.rows r.id) else 0)
      (h := fun i => due b (s.tables.rows i))
      (j := fun i => if i = r.id then due b (some r) else 0)
      (by intro i; by_cases he : i = r.id <;> simp [put,he,Nat.add_comm])
    simpa only [sum_one _ _ _ hi.1 hm] using eq
  · rw [if_neg hm]
    have hnone : s.tables.rows r.id = none := by
      cases hh : s.tables.rows r.id with
      | none => rfl
      | some v => exact False.elim (hm (hi.2 _ _ hh))
    have keep := List.map_congr_left (g := fun i => due b (s.tables.rows i)) (l := s.tables.rowKeys)
      (f := fun i => due b (put s.tables.rows r.id (some r) i)) (fun i hmem => by
        have ne : i ≠ r.id := by rintro rfl; exact hm hmem
        simp [put,ne])
    simp only [sumBy,List.map_cons,List.sum_cons,keep,hnone]
    simp [due,put,Nat.add_comm]

end Iroha.Isi.Custody.Escrow
