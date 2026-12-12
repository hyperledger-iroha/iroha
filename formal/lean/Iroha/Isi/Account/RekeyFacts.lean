import Iroha.Isi.Account.RekeyEffects
import Iroha.Isi.Registry.AccountFrame

/-! What a successful identity change does to balances, accounts and owned objects, for every
state whose balance-key enumeration is complete. -/
namespace Iroha.Isi.Account.Rekey.Whole
open Iroha.Isi.Account.Alias (put)
open Iroha.Isi.Registry (AccountFrame.accounts)

theorem held_nodup {s : Preflight.State} (nd : s.assetKeys.Nodup) (l : Ledger) (old : AccountId) :
    (Preflight.held s l old).Nodup := by
  unfold Preflight.held
  refine List.Pairwise.filterMap _ ?_ nd
  rintro ⟨a,d,x⟩ ⟨b,e,y⟩ ne p hp q hq eq
  subst eq
  split at hp <;> cases hp
  split at hq <;> cases hq
  rename_i h1 h2
  simp only [Bool.and_eq_true,beq_iff_eq] at h1 h2
  exact ne (by rw [h1.1,h2.1])

/-- The settled world: only maintenance collections touched the ledger. -/
structure Between (w m : World State) : Prop where
  moves : Collections w.ledger m.ledger
  supply : m.ledger.supply = w.ledger.supply
  account : m.ledger.account = w.ledger.account
  authz : m.authz = w.authz
  frame : m.fam = {w.fam with retail := m.fam.retail, rewards := m.fam.rewards}

theorem settled_between {c old new} {w m : World State} (h : Settled c old new w m) : Between w m := by
  obtain ⟨⟨n,hn,r,_,rfl⟩,_,_,_⟩ := h
  have hw := Retail.prepare_within c.retail w.fam.fees old new
  exact ⟨Window.prepare_moves _ _ _ _ _ _ _ hn,hw.supply_eq rfl rfl rfl hn,AccountFrame.accounts hw rfl hn,
    hw.authz_eq rfl hn,rfl⟩

theorem collections_supply {l m : Ledger} (h : Collections l m) : m.supply = l.supply := by
  induction h with
  | start => rfl
  | collect _ mv ih => exact (Ledger.move_ok mv).2.2.2.2.2.1.trans ih

/-- Ledger of the successor of a rekey, and where its pieces come from. -/
structure Moved (old new : AccountId) (w m v : World State) (parts : List Partition) : Prop where
  between : Between w m
  existed : w.ledger.account old = true
  fresh : w.ledger.account new = false
  ledger : v.ledger = afterRows old new parts (AccountRows.accounts m.ledger old new)
  unique : parts.Nodup
  exact : ∀ p, p ∈ parts ↔ p.key old ∈ w.fam.assetKeys ∧ (w.ledger.bal (p.key old)).isSome
  clear : ∀ p ∈ parts, w.ledger.bal (p.key new) = none
  stillClear : ∀ p ∈ parts, m.ledger.bal (p.key new) = none

theorem distinct {old new w m v parts} (h : Moved old new w m v parts) : old ≠ new := by
  rintro rfl
  have := h.fresh
  rw [h.existed] at this
  cases this

theorem rekey_moved {c old new home} {w v : World State} (h : Rekeyed c old new home w v)
    (nd : w.fam.assetKeys.Nodup) : ∃ m parts, Moved old new w m v parts := by
  obtain ⟨r,hp,m,hm,n,hn,t,_,rs,_,hv⟩ := h
  have bt := settled_between hm
  obtain ⟨assets,hnew,hold,_,_⟩ := scan_ok hp.scan
  have hnew' : w.ledger.account new = false := hnew
  have hold' : w.ledger.account old = true := hold
  have ne : old ≠ new := by rintro rfl; rw [hold'] at hnew'; cases hnew'
  have un : r.plan.assets.Nodup := by rw [assets]; exact held_nodup (s := (preflightView w).fam) nd _ _
  have still : ∀ p ∈ r.plan.assets, m.ledger.bal (p.key new) = none := fun p hp' =>
    (bt.moves.absent_destination (p.key new) hnew' (hp.clear p hp')).2
  have empty : ∀ p ∈ r.plan.assets,
      (sub indexLens (switched c r old new m)).ledger.bal (p.key new) = none := still
  obtain ⟨z,hz,hl⟩ := Window.indexed_result r.plan.assets old new ne r.plan.assets un _ empty
  rw [hz] at hn
  cases hn
  refine ⟨m,r.plan.assets,⟨bt,hold',hnew',?_,un,?_,hp.clear,still⟩⟩
  · rw [hv]
    exact hl
  · intro p
    rw [assets]
    exact Preflight.held_iff p

theorem moved_account {old new w m v parts} (h : Moved old new w m v parts) :
    v.ledger.account = put (put w.ledger.account old false) new true := by
  have keep : ∀ (ps : List Partition) (l : Ledger), (afterRows old new ps l).account = l.account := by
    intro ps
    induction ps with
    | nil => intro l; rfl
    | cons p ps ih =>
      intro l
      refine (ih _).trans ?_
      show (afterRow old new p l).account = _
      unfold afterRow
      split <;> rfl
  rw [h.ledger,keep]
  show put (put m.ledger.account old false) new true = _
  rw [h.between.account]

theorem moved_supply {old new w m v parts} (h : Moved old new w m v parts) :
    v.ledger.supply = w.ledger.supply := by
  have keep : ∀ (ps : List Partition) (l : Ledger), (afterRows old new ps l).supply = l.supply := by
    intro ps
    induction ps with
    | nil => intro l; rfl
    | cons p ps ih =>
      intro l
      refine (ih _).trans ?_
      show (afterRow old new p l).supply = _
      unfold afterRow
      split <;> rfl
  rw [h.ledger,keep]
  exact h.between.supply

/-- Every stored balance of the predecessor lands, exactly once and unchanged since the closing
settlement, at a key of the successor that held nothing before and nothing at the write. -/
theorem relocated {old new w m v parts} (h : Moved old new w m v parts)
    (complete : ∀ k, (w.ledger.bal k).isSome → k ∈ w.fam.assetKeys) (p : Partition)
    (held : (w.ledger.bal (p.key old)).isSome) :
    w.ledger.bal (p.key new) = none ∧ m.ledger.bal (p.key new) = none ∧
      v.ledger.bal (p.key old) = none ∧ v.ledger.bal (p.key new) = m.ledger.bal (p.key old) := by
  have mem : p ∈ parts := (h.exact p).2 ⟨complete _ held,held⟩
  refine ⟨h.clear p mem,h.stillClear p mem,?_⟩
  rw [h.ledger]
  exact afterRows_keys old new (distinct h) parts h.unique (AccountRows.accounts m.ledger old new)
    h.stillClear p mem

theorem afterRows_outside (old new : AccountId) (ps : List Partition) (l : Ledger) (k : AssetKey)
    (ho : k.account ≠ old) (hn : k.account ≠ new) : (afterRows old new ps l).bal k = l.bal k := by
  induction ps generalizing l with
  | nil => rfl
  | cons p ps ih =>
    refine (ih _).trans ?_
    show (afterRow old new p l).bal k = _
    unfold afterRow
    split
    · rfl
    · have a : k ≠ p.key old := fun e => ho (by rw [e]; rfl)
      have b : k ≠ p.key new := fun e => hn (by rw [e]; rfl)
      simp [Ledger.setBal,a,b]

/-- No third party's balance is touched by the relocation itself. -/
theorem others_kept {old new w m v parts} (h : Moved old new w m v parts) (k : AssetKey)
    (ho : k.account ≠ old) (hn : k.account ≠ new) : v.ledger.bal k = m.ledger.bal k := by
  rw [h.ledger]
  exact afterRows_outside old new parts (AccountRows.accounts m.ledger old new) k ho hn

end Iroha.Isi.Account.Rekey.Whole
