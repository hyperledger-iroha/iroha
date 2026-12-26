import Iroha.Isi.Account.RekeyMaintenance
import Iroha.Isi.Account.RekeyRetail
import Iroha.Isi.Account.RekeyIndexes

/-! The preflight remains effective across the intervening retail collections in the
conserved-movement domain of ControlsSettle. The final theorem uses the indexed row loop
and permits account registration to have intervened before that loop. It does not require
the old balance to have survived the collection. -/
namespace Iroha.Isi.Account.Rekey.Window
open Iroha.Isi.Asset.Maintenance

theorem trans {a b c : Ledger} (h : Collections a b) (i : Collections b c) : Collections a c := by
  induction i with
  | start => exact h
  | collect _ mv ih => exact .collect ih mv

def Moves (p : Prog σ α) : Prop := ∀ w z a, p.run w = .ok (a,z) → Collections w.ledger z.ledger

private theorem bind {p : Prog σ α} {f : α → Prog σ β} (hp : Moves p) (hf : ∀ a, Moves (f a)) :
    Moves (p >>= f) := by
  intro w z b hb
  obtain ⟨a,m,h₁,h₂⟩ := bind_ok_iff.1 hb
  exact trans (hp w m a h₁) (hf a m z b h₂)

private theorem dataOnly {p : Prog σ α} (hp : p.Within Effects.tables) : Moves p := by
  induction p with
  | ret a => intro w z b ok; cases ok; exact .start
  | fail e => intro w z a ok; cases ok
  | view k ih => intro w z a ok; exact ih w (hp w) w z a ok
  | setFam s k ih => intro w z a ok; exact ih hp.2 {w with fam := s} z a ok
  | setAuthz a k ih => cases hp.1
  | ledger e k ih => cases e <;> cases hp.1

private theorem one (s t : AssetKey) (q : Nat) : Moves (Iroha.move (σ := σ) s t q) := by
  intro w z a h
  obtain ⟨l,hm,rfl⟩ := move_ok_iff.1 h
  exact .collect .start hm

private theorem lift {p : Prog σ α} (L : Lens τ σ) (h : Moves p) : Moves (p.lift L) := by
  intro w z a ok
  rw [Prog.run_lift] at ok
  cases hs : p.run ⟨w.ledger,w.authz,L.get w.fam⟩ with
  | error e => simp [hs] at ok
  | ok v =>
    obtain ⟨b,m⟩ := v
    simp only [hs,Except.ok.injEq,Prod.mk.injEq] at ok
    obtain ⟨rfl,rfl⟩ := ok
    exact h _ _ _ hs

private theorem simpleWrite (s r) : Moves (Reopen.write s r) := by
  apply dataOnly
  unfold Reopen.write
  effects [Iroha.Isi.Account.Alias.readResult_within]

macro "collection_steps" : tactic => `(tactic|
  repeat' first
    | assumption
    | apply bind
    | exact dataOnly (Prog.Within.view)
    | exact dataOnly (Prog.Within.require _ _)
    | exact dataOnly (Prog.Within.expect _ _)
    | exact dataOnly (Prog.Within.pure _)
    | exact dataOnly (Prog.Within.setFam rfl _)
    | exact dataOnly (Prog.Within.modifyFam rfl _)
    | exact dataOnly (Iroha.Isi.Asset.readResult_within _ _)
    | exact dataOnly (Iroha.Isi.Account.Alias.readResult_within _ _)
    | apply one
    | apply simpleWrite
    | split
    | intro x)

private theorem collect_is_moves (k p r b) : Moves (collect k p r b) := by
  unfold collect
  collection_steps

private theorem receipts_are_moves (k ps b rs) : Moves (applyReceipts k ps b rs) := by
  induction rs generalizing b with
  | nil => exact dataOnly (Prog.Within.pure _)
  | cons r rs ih =>
    unfold applyReceipts
    repeat' first
      | exact ih _
      | apply collect_is_moves
      | apply bind
      | exact dataOnly (Prog.Within.view)
      | exact dataOnly (Prog.Within.expect _ _)
      | exact dataOnly (Prog.Within.pure _)
      | exact dataOnly (Prog.Within.setFam rfl _)
      | exact dataOnly (Iroha.Isi.Asset.readResult_within _ _)
      | split
      | intro x

private theorem settle_moves (s ps k) : Moves (Reopen.settleKnown s ps k) := by
  unfold Reopen.settleKnown
  repeat' first
    | exact simpleWrite _ _
    | exact receipts_are_moves _ _ _ _
    | apply bind
    | exact dataOnly (Prog.Within.view)
    | exact dataOnly (Prog.Within.pure _)
    | exact dataOnly (Prog.Within.setFam rfl _)
    | exact dataOnly (Iroha.Isi.Account.Alias.readResult_within _ _)
    | exact dataOnly (Prog.Within.require _ _)
    | split
    | intro x

theorem prepare_moves (c p old new) : Moves (Retail.prepare c p old new) := by
  unfold Retail.prepare
  repeat' first
    | exact lift _ (settle_moves _ _ _)
    | apply bind
    | exact dataOnly (Prog.Within.view)
    | exact dataOnly (Prog.Within.pure _)
    | exact dataOnly (Iroha.Isi.Account.Alias.readResult_within _ _)
    | split
    | intro x

/-- The metadata/index writes do not alter the ledger projection of the raw asset move loop. -/
theorem indexed_result (parts : List Partition) (old new : AccountId) (hne : old ≠ new)
    (snapshot : List Partition) (un : snapshot.Nodup) (w : World Indexes.State)
    (empty : ∀ p ∈ snapshot, w.ledger.bal (p.key new) = none) :
    ∃ z, (Indexes.rows parts old new snapshot).run w = .ok ((),z) ∧
      z.ledger = afterRows old new snapshot w.ledger := by
  induction snapshot generalizing w with
  | nil => exact ⟨w,rfl,rfl⟩
  | cons p ps ih =>
    obtain ⟨absent,un'⟩ := List.nodup_cons.mp un
    let m := {w with ledger := afterRow old new p w.ledger, fam := Indexes.after parts old new p w.ledger w.fam}
    have next : ∀ t ∈ ps, m.ledger.bal (t.key new) = none := by
      intro t ht
      have neq : t ≠ p := fun e => absent (e ▸ ht)
      exact (afterRow_other old new neq w.ledger new).trans (empty t (List.mem_cons_of_mem _ ht))
    obtain ⟨z,done,eq⟩ := ih un' m next
    refine ⟨z,?_,eq⟩
    simp only [Indexes.rows,List.map_cons,seq,run_bind',Indexes.row_run parts old new hne p w
      (empty p List.mem_cons_self)]
    exact done

theorem across_retail_and_account_rows (codec policy old new) (hne : old ≠ new)
    (before prepared : World Retail.State) (atLoop : World Indexes.State)
    (snapshot : Snapshot before.ledger old) (parts : List Partition)
    (preflight : (checkDestinations new snapshot.rows).run before = .ok ((),before))
    (absent : before.ledger.account new = false)
    (maintenance : (Retail.prepare codec policy old new).run before = .ok ((),prepared))
    (tableWrites : atLoop.ledger.bal = prepared.ledger.bal) :
    ∃ z, (Indexes.rows parts old new snapshot.rows).run atLoop = .ok ((),z) ∧
      ∀ (p : Partition), (before.ledger.bal (p.key old)).isSome →
        z.ledger.bal (p.key old) = none ∧ z.ledger.bal (p.key new) = prepared.ledger.bal (p.key old) := by
  obtain ⟨clear,_⟩ := (checkDestinations_ok ..).1 preflight
  have moves := prepare_moves codec policy old new before prepared () maintenance
  have stillEmpty : ∀ p ∈ snapshot.rows, atLoop.ledger.bal (p.key new) = none := by
    intro p hp
    rw [tableWrites]
    exact (moves.absent_destination _ absent (clear p hp)).2
  obtain ⟨z,run,ledgerResult⟩ := indexed_result parts old new hne _ snapshot.unique atLoop stillEmpty
  refine ⟨z,run,?_⟩
  intro p hp
  rw [ledgerResult,← tableWrites]
  exact afterRows_keys old new hne _ snapshot.unique _ stillEmpty p ((snapshot.exact p).2 hp)

end Iroha.Isi.Account.Rekey.Window
