import Iroha.Core.Numeric

/-!
# The shared numeric ledger

`Ledger` models the two World tables that decide who owns numeric value: `assets`
(`AssetId → AssetValue`) and the `total_quantity` of every `asset_definitions` entry. Everything
else a handler reads or writes lives outside this structure, so no handler can create, destroy or
re-own value except through the primitive operations of this file. The source-closure checker
`formal/lean/tools/isi_catalog.py` enforces the same property on the Rust side: it lists every
production write to those tables and refuses a new one.

Rust counterparts: `state/fastpq_quantity_capture.rs` (`assign_prechecked_quantity_balance`,
`remove_quantity_balance`, `assign_quantity_supply`), `state.rs`
(`asset_quantity_fields`, `precheck_asset_total_amount_change`, `remove_asset_and_metadata`) and
`smartcontracts/isi/asset.rs` (`precheck_numeric_asset_transfer_delta_exact_with_control_policy`,
`precheck_numeric_asset_debit`, `precheck_numeric_asset_credit_exact`).
-/

namespace Iroha

structure AccountId where
  id : Nat
  deriving DecidableEq, Repr, Inhabited

structure AssetDefId where
  id : Nat
  deriving DecidableEq, Repr, Inhabited

structure DataSpaceId where
  id : Nat
  deriving DecidableEq, Repr, Inhabited

/-- `AssetBalanceScope`. -/
inductive Scope where
  | global
  | dataspace (id : DataSpaceId)
  deriving DecidableEq, Repr, Inhabited

/-- `AssetId`: one account's balance partition of one definition. -/
structure AssetKey where
  account : AccountId
  definition : AssetDefId
  scope : Scope
  deriving DecidableEq, Repr, Inhabited

/-- `InstructionExecutionError`, reduced to the classes that the theorems distinguish. -/
inductive Err where
  /-- A referenced object does not exist. -/
  | notFound
  /-- The object already exists. -/
  | alreadyExists
  /-- The authority lacks a permission or role. -/
  | unauthorized
  /-- Arithmetic outside the canonical domain, or not enough quantity. -/
  | arithmetic
  /-- The numeric specification rejects the value. -/
  | spec
  /-- A policy, lifecycle or custody rule rejects the operation. -/
  | policy
  /-- An instruction parameter or its required execution context is invalid. -/
  | invalidParameter
  /-- Malformed or non-canonical input. -/
  | malformed
  /-- A proof, signature or certificate did not verify. -/
  | verification
  /-- The instruction is not executable in this release. -/
  | closed
  deriving DecidableEq, Repr, Inhabited

/-- Numeric balances and definition totals. -/
structure Ledger where
  /-- `none` when the definition does not exist. -/
  spec : AssetDefId → Option NumericSpec
  /-- `none` when no balance entry is stored. -/
  bal : AssetKey → Option Nat
  /-- `AssetDefinition::total_quantity`. -/
  supply : AssetDefId → Nat
  /-- `WorldTransaction::account`: the account exists. -/
  account : AccountId → Bool

namespace Ledger

/-- Stored balance, with an absent entry read as zero. -/
def amount (l : Ledger) (k : AssetKey) : Nat := (l.bal k).getD 0

/-- Function update of one balance entry. -/
def setBal (l : Ledger) (k : AssetKey) (v : Option Nat) : Ledger :=
  { l with bal := fun k' => if k' = k then v else l.bal k' }

/-- Store a debited balance: a balance that reaches zero is removed. -/
def setDebited (l : Ledger) (k : AssetKey) (v : Nat) : Ledger :=
  l.setBal k (if v = 0 then none else some v)

/-- Function update of one definition total. -/
def setSupply (l : Ledger) (d : AssetDefId) (v : Nat) : Ledger :=
  { l with supply := fun d' => if d' = d then v else l.supply d' }

/-- Exact transparent movement between two balances of one definition. -/
def move (l : Ledger) (src dst : AssetKey) (q : Nat) : Except Err Ledger :=
  if src.definition ≠ dst.definition then .error .policy else
  match l.spec src.definition with
  | none => .error .notFound
  | some s =>
    if ¬ s.admits q then .error .spec else
    match l.bal src with
    | none => .error .notFound
    | some from₀ =>
      if ¬ s.admits from₀ then .error .spec else
      match checkedSub from₀ q with
      | none => .error .arithmetic
      | some from₁ =>
        if ¬ l.account dst.account then .error .notFound else
        if ¬ s.admits (if src = dst then from₁ else l.amount dst) then .error .spec else
        match checkedAdd (if src = dst then from₁ else l.amount dst) q with
        | none => .error .arithmetic
        | some to₁ =>
          if src = dst then .ok (l.setBal dst (some to₁))
          else .ok ((l.setDebited src from₁).setBal dst (some to₁))

/-- Issue `q` new units to `dst`, increasing the definition total by the same amount. -/
def mint (l : Ledger) (dst : AssetKey) (q : Nat) : Except Err Ledger :=
  match l.spec dst.definition with
  | none => .error .notFound
  | some s =>
    if ¬ l.account dst.account then .error .notFound else
    if ¬ s.admits q then .error .spec else
    if ¬ s.admits (l.amount dst) then .error .spec else
    match checkedAdd (l.amount dst) q with
    | none => .error .arithmetic
    | some bal =>
      if ¬ s.admits (l.supply dst.definition) then .error .spec else
      match checkedAdd (l.supply dst.definition) q with
      | none => .error .arithmetic
      | some total => .ok ((l.setBal dst (some bal)).setSupply dst.definition total)

/-- Destroy `q` units held by `src`, decreasing the definition total by the same amount. -/
def burn (l : Ledger) (src : AssetKey) (q : Nat) : Except Err Ledger :=
  match l.spec src.definition with
  | none => .error .notFound
  | some s =>
    if ¬ s.admits q then .error .spec else
    match l.bal src with
    | none => .error .notFound
    | some from₀ =>
      if ¬ s.admits from₀ then .error .spec else
      match checkedSub from₀ q with
      | none => .error .arithmetic
      | some from₁ =>
        if ¬ s.admits (l.supply src.definition) then .error .spec else
        match checkedSub (l.supply src.definition) q with
        | none => .error .arithmetic
        | some total => .ok ((l.setDebited src from₁).setSupply src.definition total)

/-- Move one complete balance entry to an unoccupied key of the same definition (account rekey). -/
def relocate (l : Ledger) (src dst : AssetKey) : Except Err Ledger :=
  if src.definition ≠ dst.definition then .error .policy else
  if src = dst then .error .policy else
  if l.bal dst ≠ none then .error .alreadyExists else
  match l.bal src with
  | none => .error .notFound
  | some q => .ok ((l.setBal src none).setBal dst (some q))

/-! ## Totals over an arbitrary finite set of balance keys -/

/-- Sum of the balances of definition `d` over the keys in `ks`. -/
def total (l : Ledger) (d : AssetDefId) : List AssetKey → Nat
  | [] => 0
  | k :: ks => (if k.definition = d then l.amount k else 0) + total l d ks

@[simp] theorem amount_setBal (l : Ledger) (k k' : AssetKey) (v : Option Nat) :
    (l.setBal k v).amount k' = if k' = k then v.getD 0 else l.amount k' := by
  unfold amount setBal
  by_cases h : k' = k <;> simp [h]

@[simp] theorem amount_setDebited (l : Ledger) (k k' : AssetKey) (v : Nat) :
    (l.setDebited k v).amount k' = if k' = k then v else l.amount k' := by
  unfold setDebited
  rw [amount_setBal]
  by_cases h : k' = k
  · by_cases hv : v = 0 <;> simp [h, hv]
  · simp [h]

@[simp] theorem amount_setSupply (l : Ledger) (d : AssetDefId) (v : Nat) (k : AssetKey) :
    (l.setSupply d v).amount k = l.amount k := rfl

/-- Two ledgers that agree on every listed key have the same total. -/
theorem total_congr {l l' : Ledger} {d : AssetDefId} :
    ∀ {ks : List AssetKey}, (∀ k ∈ ks, k.definition = d → l'.amount k = l.amount k) →
      l'.total d ks = l.total d ks
  | [], _ => rfl
  | k :: ks, h => by
    simp only [total]
    rw [total_congr (fun k' hk' => h k' (List.mem_cons_of_mem _ hk'))]
    by_cases hd : k.definition = d
    · simp [hd, h k List.mem_cons_self hd]
    · simp [hd]

/-- Changing exactly one listed balance changes the total by exactly that difference. -/
theorem total_update {l l' : Ledger} {d : AssetDefId} {k : AssetKey} (hd : k.definition = d) :
    ∀ {ks : List AssetKey}, ks.Nodup → k ∈ ks →
      (∀ k' ∈ ks, k' ≠ k → k'.definition = d → l'.amount k' = l.amount k') →
      l'.total d ks + l.amount k = l.total d ks + l'.amount k
  | [], _, hk, _ => absurd hk List.not_mem_nil
  | x :: ks, hn, hk, h => by
    have hx : x ∉ ks := (List.nodup_cons.1 hn).1
    have hn' : ks.Nodup := (List.nodup_cons.1 hn).2
    by_cases hxk : x = k
    · subst hxk
      have : l'.total d ks = l.total d ks := total_congr (fun k' hk' hd' =>
        h k' (List.mem_cons_of_mem _ hk') (fun e => hx (e ▸ hk')) hd')
      simp only [total, if_pos hd, this]
      omega
    · have hk' : k ∈ ks := (List.mem_cons.1 hk).resolve_left (fun e => hxk e.symm)
      have ih := total_update (l := l) (l' := l') hd hn' hk'
        (fun k' hm hne => h k' (List.mem_cons_of_mem _ hm) hne)
      have hhead : (if x.definition = d then l'.amount x else 0)
          = (if x.definition = d then l.amount x else 0) := by
        by_cases hxd : x.definition = d
        · simp [hxd, h x List.mem_cons_self hxk hxd]
        · simp [hxd]
      simp only [total, hhead]
      omega

/-! ## What a successful primitive did -/

/-- Explicit result of a successful movement. -/
theorem move_ok {l l' : Ledger} {src dst : AssetKey} {q : Nat}
    (h : l.move src dst q = .ok l') :
    src.definition = dst.definition ∧ q ≤ l.amount src ∧ (l.bal src).isSome ∧
    l.account dst.account = true ∧ (∃ s, l.spec src.definition = some s ∧ s.admits q = true) ∧
    l'.supply = l.supply ∧ l'.spec = l.spec ∧ l'.account = l.account ∧
    (∀ k, l'.amount k =
      if src = dst then l.amount k
      else if k = src then l.amount src - q
      else if k = dst then l.amount dst + q
      else l.amount k) := by
  unfold move at h
  split at h
  · cases h
  rename_i hdef
  have hdef : src.definition = dst.definition := Classical.byContradiction hdef
  split at h
  · cases h
  rename_i s hs
  split at h
  · cases h
  rename_i hq
  have hq : s.admits q = true := by simpa using hq
  split at h
  · cases h
  rename_i from₀ hfrom
  have hsrc : l.amount src = from₀ := by simp [amount, hfrom]
  split at h
  · cases h
  split at h
  · cases h
  rename_i from₁ hsub
  obtain ⟨hle, _, rfl⟩ := checkedSub_eq_some.1 hsub
  split at h
  · cases h
  rename_i hacc
  have hacc : l.account dst.account = true := by simpa using hacc
  refine ⟨hdef, hsrc ▸ hle, by simp [hfrom], hacc, ⟨s, hs, hq⟩, ?_⟩
  by_cases heq : src = dst
  · simp only [if_pos heq] at h
    split at h
    · cases h
    split at h
    · cases h
    rename_i to₁ hadd
    obtain ⟨_, rfl⟩ := checkedAdd_eq_some.1 hadd
    cases h
    refine ⟨rfl, rfl, rfl, fun k => ?_⟩
    subst heq
    rw [amount_setBal]
    by_cases hk : k = src
    · subst hk; simp [hsrc]; omega
    · simp [hk]
  · simp only [if_neg heq] at h
    split at h
    · cases h
    split at h
    · cases h
    rename_i to₁ hadd
    obtain ⟨_, rfl⟩ := checkedAdd_eq_some.1 hadd
    cases h
    refine ⟨rfl, rfl, rfl, fun k => ?_⟩
    rw [amount_setBal, amount_setDebited]
    have hds : ¬ dst = src := fun e => heq e.symm
    by_cases hk : k = dst
    · subst hk; simp [heq, hds]
    · by_cases hk' : k = src
      · simp [hk', heq, hsrc]
      · simp [hk, hk', heq]

/-- Explicit result of a successful issue. -/
theorem mint_ok {l l' : Ledger} {dst : AssetKey} {q : Nat} (h : l.mint dst q = .ok l') :
    l.account dst.account = true ∧ (∃ s, l.spec dst.definition = some s ∧ s.admits q = true) ∧
    l'.spec = l.spec ∧ l'.account = l.account ∧
    (∀ d, l'.supply d = if d = dst.definition then l.supply d + q else l.supply d) ∧
    (∀ k, l'.amount k = if k = dst then l.amount k + q else l.amount k) := by
  unfold mint at h
  split at h
  · cases h
  rename_i s hs
  split at h
  · cases h
  rename_i hacc
  split at h
  · cases h
  rename_i hq
  split at h
  · cases h
  split at h
  · cases h
  rename_i bal hb
  split at h
  · cases h
  split at h
  · cases h
  rename_i tot ht
  obtain ⟨_, rfl⟩ := checkedAdd_eq_some.1 hb
  obtain ⟨_, rfl⟩ := checkedAdd_eq_some.1 ht
  cases h
  refine ⟨by simpa using hacc, ⟨s, hs, by simpa using hq⟩, rfl, rfl, ?_, ?_⟩
  · intro d
    by_cases hd : d = dst.definition <;> simp [setSupply, setBal, hd]
  · intro k
    rw [amount_setSupply, amount_setBal]
    by_cases hk : k = dst <;> simp [hk]

/-- Explicit result of a successful destruction. -/
theorem burn_ok {l l' : Ledger} {src : AssetKey} {q : Nat} (h : l.burn src q = .ok l') :
    q ≤ l.amount src ∧ q ≤ l.supply src.definition ∧ (l.bal src).isSome ∧
    (∃ s, l.spec src.definition = some s ∧ s.admits q = true) ∧
    l'.spec = l.spec ∧ l'.account = l.account ∧
    (∀ d, l'.supply d = if d = src.definition then l.supply d - q else l.supply d) ∧
    (∀ k, l'.amount k = if k = src then l.amount k - q else l.amount k) := by
  unfold burn at h
  split at h
  · cases h
  rename_i s hs
  split at h
  · cases h
  rename_i hq
  split at h
  · cases h
  rename_i from₀ hfrom
  have hsrc : l.amount src = from₀ := by simp [amount, hfrom]
  split at h
  · cases h
  split at h
  · cases h
  rename_i f hf
  split at h
  · cases h
  split at h
  · cases h
  rename_i t ht
  obtain ⟨hle, _, rfl⟩ := checkedSub_eq_some.1 hf
  obtain ⟨hle', _, rfl⟩ := checkedSub_eq_some.1 ht
  cases h
  refine ⟨hsrc ▸ hle, hle', by simp [hfrom], ⟨s, hs, by simpa using hq⟩, rfl, rfl, ?_, ?_⟩
  · intro d
    by_cases hd : d = src.definition <;> simp [setSupply, setDebited, setBal, hd]
  · intro k
    rw [amount_setSupply, amount_setDebited]
    by_cases hk : k = src <;> simp [hk, hsrc]

/-- Explicit result of a successful relocation. -/
theorem relocate_ok {l l' : Ledger} {src dst : AssetKey} (h : l.relocate src dst = .ok l') :
    src.definition = dst.definition ∧ src ≠ dst ∧ l.bal dst = none ∧
    l'.supply = l.supply ∧ l'.spec = l.spec ∧ l'.account = l.account ∧
    (∀ k, l'.amount k =
      if k = src then 0 else if k = dst then l.amount src else l.amount k) := by
  unfold relocate at h
  split at h
  · cases h
  rename_i hdef
  split at h
  · cases h
  rename_i hne
  split at h
  · cases h
  rename_i hdst
  split at h
  · cases h
  rename_i q hq
  cases h
  refine ⟨Classical.byContradiction hdef, hne, Classical.byContradiction hdst,
    rfl, rfl, rfl, fun k => ?_⟩
  rw [amount_setBal, amount_setBal]
  have hsrc : l.amount src = q := by simp [amount, hq]
  by_cases hk : k = dst
  · have : ¬ dst = src := fun e => hne e.symm
    simp [hk, this, hsrc]
  · by_cases hk' : k = src <;> simp [hk, hk', hne]

/-! ## Conservation of the four primitives -/

/-- A movement conserves the total of every definition. -/
theorem move_total {l l' : Ledger} {src dst : AssetKey} {q : Nat}
    (h : l.move src dst q = .ok l') (d : AssetDefId) {ks : List AssetKey} (hn : ks.Nodup)
    (hs : src ∈ ks) (ht : dst ∈ ks) : l'.total d ks = l.total d ks := by
  obtain ⟨hdef, hle, _, _, _, _, _, _, ham⟩ := move_ok h
  by_cases heq : src = dst
  · exact total_congr (fun k _ _ => by simp [ham k, heq])
  · by_cases hd : src.definition = d
    · -- go through the ledger in which only the source has been debited
      let mid := l.setDebited src (l.amount src - q)
      have h₁ : mid.total d ks + l.amount src = l.total d ks + mid.amount src :=
        total_update hd hn hs (fun k' _ hne _ => by simp [mid, hne])
      have h₂ : l'.total d ks + mid.amount dst = mid.total d ks + l'.amount dst :=
        total_update (hdef ▸ hd) hn ht (fun k' _ hne _ => by
          rw [ham k']
          by_cases hk : k' = src <;> simp [mid, hk, hne, heq])
      have hdst : dst ≠ src := fun e => heq e.symm
      have e₁ : mid.amount src = l.amount src - q := by simp [mid]
      have e₂ : mid.amount dst = l.amount dst := by simp [mid, hdst]
      have e₃ : l'.amount dst = l.amount dst + q := by simp [ham dst, heq, hdst]
      omega
    · refine total_congr (fun k _ hk => ?_)
      rw [ham k]
      have hks : k ≠ src := fun e => hd (e ▸ hk)
      have hkd : k ≠ dst := fun e => hd (hdef ▸ e ▸ hk)
      simp [heq, hks, hkd]

/-- An issue adds exactly `q` to the issued definition's total and nothing to any other. -/
theorem mint_total {l l' : Ledger} {dst : AssetKey} {q : Nat} (h : l.mint dst q = .ok l')
    (d : AssetDefId) {ks : List AssetKey} (hn : ks.Nodup) (ht : dst ∈ ks) :
    l'.total d ks = l.total d ks + if d = dst.definition then q else 0 := by
  obtain ⟨_, _, _, _, _, ham⟩ := mint_ok h
  by_cases hd : dst.definition = d
  · have := total_update (l := l) (l' := l') hd hn ht (fun k' _ hne _ => by simp [ham k', hne])
    have e : l'.amount dst = l.amount dst + q := by simp [ham dst]
    simp [hd]; omega
  · rw [total_congr (l := l) (fun k _ hk => by
      have : k ≠ dst := fun e => hd (e ▸ hk)
      simp [ham k, this])]
    have : ¬ d = dst.definition := fun e => hd e.symm
    simp [this]

/-- A destruction removes exactly `q` from the definition's total and nothing from any other. -/
theorem burn_total {l l' : Ledger} {src : AssetKey} {q : Nat} (h : l.burn src q = .ok l')
    (d : AssetDefId) {ks : List AssetKey} (hn : ks.Nodup) (hs : src ∈ ks) :
    l'.total d ks + (if d = src.definition then q else 0) = l.total d ks := by
  obtain ⟨hle, _, _, _, _, _, _, ham⟩ := burn_ok h
  by_cases hd : src.definition = d
  · have := total_update (l := l) (l' := l') hd hn hs (fun k' _ hne _ => by simp [ham k', hne])
    have e : l'.amount src = l.amount src - q := by simp [ham src]
    simp [hd]; omega
  · rw [total_congr (l := l) (fun k _ hk => by
      have : k ≠ src := fun e => hd (e ▸ hk)
      simp [ham k, this])]
    have : ¬ d = src.definition := fun e => hd e.symm
    simp [this]

/-- A relocation conserves the total of every definition. -/
theorem relocate_total {l l' : Ledger} {src dst : AssetKey} (h : l.relocate src dst = .ok l')
    (d : AssetDefId) {ks : List AssetKey} (hn : ks.Nodup) (hs : src ∈ ks) (ht : dst ∈ ks) :
    l'.total d ks = l.total d ks := by
  obtain ⟨hdef, hne, hdst, _, _, _, ham⟩ := relocate_ok h
  by_cases hd : src.definition = d
  · let mid := l.setBal src none
    have h₁ : mid.total d ks + l.amount src = l.total d ks + mid.amount src :=
      total_update hd hn hs (fun k' _ hne _ => by simp [mid, hne])
    have h₂ : l'.total d ks + mid.amount dst = mid.total d ks + l'.amount dst :=
      total_update (hdef ▸ hd) hn ht (fun k' _ hne' _ => by
        rw [ham k']
        by_cases hk : k' = src <;> simp [mid, hk, hne'])
    have hds : dst ≠ src := fun e => hne e.symm
    have e₁ : mid.amount src = 0 := by simp [mid]
    have e₂ : mid.amount dst = 0 := by
      have : l.amount dst = 0 := by unfold amount; rw [hdst]; rfl
      simp [mid, hds, this]
    have e₃ : l'.amount dst = l.amount src := by simp [ham dst, hds]
    omega
  · refine total_congr (fun k _ hk => ?_)
    rw [ham k]
    have hks : k ≠ src := fun e => hd (e ▸ hk)
    have hkd : k ≠ dst := fun e => hd (hdef ▸ e ▸ hk)
    simp [hks, hkd]

end Ledger
end Iroha
