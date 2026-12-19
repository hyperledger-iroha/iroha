import Iroha.Isi.Privacy.SettlementFinalize
import Iroha.Isi.Privacy.SettlementRotation

/-! Every private-settlement instruction preserves an existing spend's original receipt
reference. Governance sees the same pools, origins, registered pools and finalized legs
published by carriers. A funding lock pinned by a registered bridge bundle keeps its escrow row,
and its custody balance does not decrease, under every modelled step except Finalize. Abort and
the block-start expiry sweep release the pins. -/
namespace Iroha.Isi.Privacy.Settlement

def governanceLens : Lens CarrierState State where
  get := CarrierState.toState
  put s t := {s with toState := t}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

theorem governed_spends {p : Prog State Unit} {w v : World CarrierState}
    (h : (p.lift governanceLens).run w = .ok ((),v)) : v.fam.nullifiers = w.fam.nullifiers := by
  rw [Prog.run_lift] at h
  split at h
  · contradiction
  · cases h; rfl

/-- A generic native escrow mutation (`CancelAssetLock`, `DrawdownAssetLock`, `ExpireAssetLock`,
their controlled and waterfall forms, and any other write of an existing escrow row): it moves
custody and rewrites the row. It refuses a lock that a registered bundle pins
(`reject_pinned_lock`, and the row-write check in `insert_asset_escrow_with_capture`). Its other
admission rules are those of `Iroha.Isi.Custody.Locks`. The step relations below admit it only
when its source is not the custody account of another escrow id: custody is derived per id
(`escrow_custody_account_id`), generic debits from a custody account are refused
(`asset.rs`, the custody check of the transfer path), and every custody movement rewrites the row
of its own id. -/
def escrowStep (id : Nat) (row : Option AccountLock) (src dst : AssetKey) (q : Nat) :
    Prog CarrierState Unit := do
  let w ← view
  require (!pinned w.fam.staged id) .policy
  move src dst q
  setFam {w.fam with escrows := putRow w.fam.escrows id row}

theorem escrowStep_ok {id row src dst q} {w w' : World CarrierState} :
    (escrowStep id row src dst q).run w = .ok ((),w') ↔
    pinned w.fam.staged id = false ∧ ∃ l, w.ledger.move src dst q = .ok l ∧
      w' = {w with ledger := l, fam := {w.fam with escrows := putRow w.fam.escrows id row}} := by
  isi_ok [escrowStep]
  constructor
  · rintro ⟨hp,_,⟨l,hl,rfl⟩,rfl⟩
    exact ⟨hp,l,hl,rfl⟩
  · rintro ⟨hp,l,hl,rfl⟩
    exact ⟨hp,_,⟨l,hl,rfl⟩,rfl⟩

/-- `expired_private_settlement_staged_lock_keys_v1`: the exact rows of every registered bundle
whose manifest expired before this height. -/
def expiredKeys (c : Material) (s : CarrierState) : Option (List Resource) :=
  if s.ctx.height = 0 then some [] else
  ((s.staged.filterMap fun row => match row with
    | (.bundle id, .barrier b _ _) =>
      if id = b.manifest.bundle ∧ b.manifest.expiry < s.ctx.height then some b else none
    | _ => none).mapM (exactLocks c.toWire s.staged)).map List.flatten

/-- The block-start sweep (`reconcile_expired_private_settlement_staged_locks_v1`). It releases
every expired bundle's rows, pins included. It fails (at block start, a node panic) if some
expired bundle's rows are not exact. -/
def sweep (c : Material) : Prog CarrierState Unit := do
  let w ← view
  let ks ← expect (expiredKeys c w.fam) .policy
  setFam (removeLocks w.fam ks)

theorem sweep_ok {c} {w w' : World CarrierState} :
    (sweep c).run w = .ok ((),w') ↔
    ∃ ks, expiredKeys c w.fam = some ks ∧ w' = {w with fam := removeLocks w.fam ks} := by
  isi_ok [sweep]

theorem lookupLock_removed {rows : List (Resource × Lock)} {ks : List Resource} {k : Resource}
    (hk : k ∈ ks) : lookupLock (rows.filter (fun row => !ks.contains row.1)) k = none := by
  unfold lookupLock
  rw [List.find?_eq_none.2]
  · rfl
  · intro r hr he
    have hm := (List.mem_filter.1 hr).2
    simp only [beq_iff_eq] at he
    subst he
    simp [hk] at hm

theorem lookupLock_mem {rows : List (Resource × Lock)} {k : Resource} {v : Lock}
    (h : lookupLock rows k = some v) : (k,v) ∈ rows := by
  unfold lookupLock at h
  cases hf : rows.find? (fun e => e.1 == k) with
  | none => rw [hf] at h; cases h
  | some r =>
    rw [hf] at h
    cases h
    have hk : r.1 = k := by simpa using List.find?_some hf
    have hm := List.mem_of_find?_eq_some hf
    rw [← hk]
    exact hm

/-- The exact rows of a bundle include one row per lock its bundle row pins. -/
theorem exactLocks_pins {c : Wire} {rows : List (Resource × Lock)} {b old : Barrier} {h : Nat}
    {pins : List Nat} {ks : List Resource} (he : exactLocks c rows b = some ks)
    (hl : lookupLock rows (.bundle b.manifest.bundle) = some (.barrier old h pins)) :
    ∀ x ∈ pins, Resource.accountLock x ∈ ks := by
  intro x hx
  simp only [exactLocks, hl, Option.bind_eq_bind, Option.bind] at he
  split at he
  · cases he
  · split at he
    · cases he
    · cases he
      simp only [Barrier.resourceRows, List.map_cons, List.map_append, List.mem_cons,
        List.mem_append, List.map_map]
      right; right
      simp only [List.mem_map, Function.comp_def]
      obtain ⟨i,hi,rfl⟩ := List.getElem_of_mem hx
      exact ⟨(pins[i],i), List.mem_zipIdx_iff_getElem?.2 (by simp [hi]), rfl⟩

/-- The block-start sweep releases every lock pinned by a bundle whose manifest has expired. -/
theorem sweep_unpins {c} {w w' : World CarrierState} (h : (sweep c).run w = .ok ((),w'))
    {id : Nat} {b : Barrier} {hb : Nat} {pins : List Nat}
    (hl : lookupLock w.fam.staged (.bundle id) = some (.barrier b hb pins))
    (hk : b.manifest.bundle = id) (hx : b.manifest.expiry < w.fam.ctx.height) :
    ∀ x ∈ pins, pinned w'.fam.staged x = false := by
  intro x hxp
  obtain ⟨ks,hks,rfl⟩ := sweep_ok.1 h
  have h0 : w.fam.ctx.height ≠ 0 := by omega
  unfold expiredKeys at hks
  rw [if_neg h0] at hks
  obtain ⟨bks,hbks,rfl⟩ := Option.map_eq_some_iff.1 hks
  have hmem : b ∈ w.fam.staged.filterMap (fun row => match row with
      | (.bundle id, .barrier b _ _) =>
        if id = b.manifest.bundle ∧ b.manifest.expiry < w.fam.ctx.height then some b else none
      | _ => none) :=
    List.mem_filterMap.2 ⟨_,lookupLock_mem hl,by simp [hk.symm,hx]⟩
  obtain ⟨kb,hkb,hex⟩ := mapM_cover hbks b hmem
  have hpin := exactLocks_pins hex (hk ▸ hl) x hxp
  show (lookupLock (w.fam.staged.filter (fun row => !bks.flatten.contains row.1)) _).isSome = false
  rw [lookupLock_removed (List.mem_flatten.2 ⟨kb,hkb,hpin⟩)]
  rfl

theorem sweep_escrows {c} {w w' : World CarrierState} (h : (sweep c).run w = .ok ((),w')) :
    w'.fam.escrows = w.fam.escrows ∧ w'.ledger = w.ledger ∧ w'.fam.nullifiers = w.fam.nullifiers := by
  obtain ⟨_,_,rfl⟩ := sweep_ok.1 h
  exact ⟨rfl,rfl,rfl⟩

theorem abortPlan_keys {c : Material} {s : CarrierState} {a : AccountId} {m : Manifest} {r : Reason}
    {binding : Binding} {receipt : AbortReceipt} {ks : List Resource}
    (hp : abortPlan c s a m r = some (binding, receipt, ks)) :
    abortKeys c s receipt = some ks ∧ receipt.bundle = m.bundle := by
  unfold abortPlan at hp
  simp only [Option.bind_eq_bind] at hp
  split at hp
  · cases hp
  · cases hd : c.manifestHash m with
    | none => simp [hd] at hp
    | some d =>
      cases hi : c.abortHash m r with
      | none => simp [hd, hi] at hp
      | some i =>
        cases hb : consume c s d i with
        | none => simp [hd, hi, hb] at hp
        | some bd =>
          simp only [hd, hi, hb, Option.bind] at hp
          split at hp
          · cases hp
          · split at hp
            · cases hp
            · cases hk : abortKeys c s (AbortReceipt.mk m.network m.bundle d s.ctx.height r) with
              | none => simp [hk] at hp
              | some ks' =>
                simp only [hk, Option.pure_def, Option.some.injEq, Prod.mk.injEq] at hp
                obtain ⟨rfl,rfl,rfl⟩ := hp
                exact ⟨hk,rfl⟩

/-- Abort releases every lock its bundle pinned. `hk` is the bundle-key invariant: the bundle row
under `.bundle id` stores a barrier of bundle `id` (Register writes it so, and restore checks it). -/
theorem abort_unpins {c a m r} {w w' : World CarrierState} (h : (abort c a m r).run w = .ok ((),w'))
    {b : Barrier} {hb : Nat} {pins : List Nat}
    (hl : lookupLock w.fam.staged (.bundle m.bundle) = some (.barrier b hb pins))
    (hk : b.manifest.bundle = m.bundle) :
    ∀ x ∈ pins, pinned w'.fam.staged x = false := by
  intro x hxp
  obtain ⟨⟨binding,receipt,ks⟩,hp,rfl⟩ := (abort_ok ..).1 h
  obtain ⟨hak,hrb⟩ := abortPlan_keys hp
  have hex : exactLocks c.toWire w.fam.staged b = some ks := by
    unfold abortKeys at hak
    rw [hrb, hl] at hak
    simp only at hak
    split at hak
    · cases hak
    · split at hak
      · exact hak
      · cases hak
  have hpin := exactLocks_pins hex (hk ▸ hl) x hxp
  show (lookupLock (w.fam.staged.filter (fun row => !ks.contains row.1)) _).isSome = false
  rw [lookupLock_removed hpin]
  rfl

/-- Every step but Finalize: governance, Register, Abort, a generic escrow mutation and the
block-start expiry sweep. -/
inductive Other (c : Material) : World CarrierState → World CarrierState → Prop
  | activation : ((activate c.hashes a g ns).lift governanceLens).run w = .ok ((),v) → Other c w v
  | rotation : ((rotate c.hashes a e g).lift governanceLens).run w = .ok ((),v) → Other c w v
  | registration : (prepare c a b plan).run w = .ok ((),v) → Other c w v
  | abortion : (abort c a m reason).run w = .ok ((),v) → Other c w v
  | escrow : (escrowStep eid row src dst q).run w = .ok ((),v) →
      (∀ j a, src.account = c.custodyAccount w.fam.network j a → j = eid) → Other c w v
  | expiry : (sweep c).run w = .ok ((),v) → Other c w v

theorem governed_escrows {p : Prog State Unit} {w v : World CarrierState}
    (h : (p.lift governanceLens).run w = .ok ((),v)) : v.fam.escrows = w.fam.escrows := by
  rw [Prog.run_lift] at h
  split at h
  · contradiction
  · cases h; rfl

/-- A governance program with table effects only leaves every balance unchanged. -/
theorem governed_ledger {p : Prog State Unit} (hp : p.Within Effects.tables) {w v : World CarrierState}
    (h : (p.lift governanceLens).run w = .ok ((),v)) : v.ledger.bal = w.ledger.bal := by
  rw [Prog.run_lift] at h
  cases hr : p.run ⟨w.ledger, w.authz, governanceLens.get w.fam⟩ with
  | error e => rw [hr] at h; cases h
  | ok r =>
    obtain ⟨a, w''⟩ := r
    rw [hr] at h
    cases h
    exact (hp.ledger_eq rfl rfl rfl rfl hr).1

/-- A lock pinned by a registered bundle is unchanged by every step except Finalize. -/
theorem pinned_lock_unchanged {c w v x} (h : Other c w v) (hp : pinned w.fam.staged x = true) :
    v.fam.escrows x = w.fam.escrows x := by
  cases h with
  | activation he => rw [governed_escrows he]
  | rotation he => rw [governed_escrows he]
  | registration he =>
    obtain ⟨_,_,rfl⟩ := (prepare_ok ..).1 he
    rfl
  | abortion he =>
    obtain ⟨_,_,rfl⟩ := (abort_ok ..).1 he
    rfl
  | escrow he _hsrc =>
    rename_i eid _ _ _ _
    obtain ⟨hn,_,_,rfl⟩ := escrowStep_ok.1 he
    have hne : x ≠ eid := by rintro rfl; rw [hp] at hn; cases hn
    simp [putRow, hne]
  | expiry he => rw [(sweep_escrows he).1]

/-- The custody balance of a lock pinned by a registered bundle does not decrease under every
step except Finalize: a generic escrow step moves out of its own id's custody only, and a pinned
id refuses it. Deposits into the custody account are not excluded. -/
theorem pinned_custody_kept {c w v x} (h : Other c w v) (hp : pinned w.fam.staged x = true)
    {k : AssetKey} (hk : k.account = c.custodyAccount w.fam.network x k.definition) :
    w.ledger.amount k ≤ v.ledger.amount k := by
  cases h with
  | activation he =>
    have hb := governed_ledger (activate_effects ..) he
    simp only [Ledger.amount, hb, Nat.le_refl]
  | rotation he =>
    have hb := governed_ledger (rotate_effects ..) he
    simp only [Ledger.amount, hb, Nat.le_refl]
  | registration he =>
    obtain ⟨_,_,rfl⟩ := (prepare_ok ..).1 he
    exact Nat.le_refl _
  | abortion he =>
    have hb := (abort_preserves_funds he).1
    simp only [hb, Nat.le_refl]
  | escrow he hsrc =>
    rename_i eid _ src dst q
    obtain ⟨hn,l,hl,rfl⟩ := escrowStep_ok.1 he
    have hxe : x ≠ eid := by rintro rfl; rw [hp] at hn; cases hn
    have hne : k ≠ src := fun e => hxe (hsrc x k.definition (by rw [← e]; exact hk))
    obtain ⟨_,_,_,_,_,_,_,_,hm⟩ := Ledger.move_ok hl
    show w.ledger.amount k ≤ l.amount k
    rw [hm k]
    by_cases h1 : src = dst
    · simp only [if_pos h1, Nat.le_refl]
    · rw [if_neg h1, if_neg hne]
      by_cases h3 : k = dst
      · rw [if_pos h3, h3]; exact Nat.le_add_right _ _
      · simp only [if_neg h3, Nat.le_refl]
  | expiry he =>
    have hb := (sweep_escrows he).2.1
    simp only [hb, Nat.le_refl]

inductive Reachable (c : Material) (start : World CarrierState) : World CarrierState → Prop
  | initial : Reachable c start start
  | activation : Reachable c start w → ((activate c.hashes a g ns).lift governanceLens).run w = .ok ((),v) →
      Reachable c start v
  | rotation : Reachable c start w → ((rotate c.hashes a e g).lift governanceLens).run w = .ok ((),v) →
      Reachable c start v
  | registration : Reachable c start w → (prepare c a b plan).run w = .ok ((),v) → Reachable c start v
  | abortion : Reachable c start w → (abort c a m reason).run w = .ok ((),v) → Reachable c start v
  | finalization : Reachable c start w → (finalize c a packet plan).run w = .ok ((),v) → Reachable c start v
  | escrow : Reachable c start w → (escrowStep eid row src dst q).run w = .ok ((),v) →
      (∀ j a, src.account = c.custodyAccount w.fam.network j a → j = eid) → Reachable c start v
  | expiry : Reachable c start w → (sweep c).run w = .ok ((),v) → Reachable c start v

theorem reachable_nullifier_immutable {c start v k ref} (h : Reachable c start v)
    (spent : start.fam.nullifiers k = some ref) : v.fam.nullifiers k = some ref := by
  induction h with
  | initial => exact spent
  | activation _ he hi => rw [governed_spends he]; exact hi
  | rotation _ he hi => rw [governed_spends he]; exact hi
  | registration _ he hi => rw [(prepare_no_finalization he).2.2.2.1]; exact hi
  | abortion _ he hi => rw [(abort_preserves_funds he).2.2]; exact hi
  | finalization _ he hi => exact finalized_spend_persists he hi
  | escrow _ he _ hi =>
    obtain ⟨_,_,_,rfl⟩ := escrowStep_ok.1 he
    exact hi
  | expiry _ he hi => rw [(sweep_escrows he).2.2]; exact hi

end Iroha.Isi.Privacy.Settlement
