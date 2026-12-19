import Iroha.Isi.Account.AliasEnsure
import Iroha.Isi.Account.AliasAsset
import Iroha.Isi.Account.AliasConsistency

/-! Any ordering of the six alias instructions on a common ledger can only subtract
supply through a recorded fee burn. The result holds for arbitrary embeddings of each
family's tables, including shared projections used by recovery and contract instructions. -/
namespace Iroha.Isi.Account.Alias.Family

inductive Call (Γ : Type) : (Prog Γ Unit) → Prop
  | ensure (l : Lens Γ Ensure.State) : Call Γ ((Ensure.exec a i c g).lift l)
  | renew (l : Lens Γ Rent.State) : Call Γ ((Rent.exec a t old term g).lift l)
  | configure (l : Lens Γ Leases) : Call Γ ((Configure.exec a t rev c).lift l)
  | rebind (l : Lens Γ Bindings) : Call Γ ((Rebind.exec a t old next).lift l)
  | primary (l : Lens Γ Bindings) : Call Γ ((Primary.exec a subject old next).lift l)
  | asset (l : Lens Γ Asset.State) : Call Γ ((Asset.exec a d n expiry).lift l)

theorem tables {p : Prog Γ Unit} (h : p.Within Effects.tables) : p.Within Rent.moveEffects := by
  apply Prog.Within.mono (c := Effects.tables) (fun _ => rfl) (by decide) _ h
  intro e; cases e <;> simp [Effects.tables,Effects.allows]

theorem within {p : Prog Γ Unit} (h : Call Γ p) : p.Within Rent.moveEffects := by
  cases h with
  | ensure l => exact Prog.Within.lift l (Ensure.within _ _ _ _)
  | renew l => exact Prog.Within.lift l (Rent.within _ _ _ _ _)
  | configure l => exact Prog.Within.lift l (tables (Configure.within _ _ _ _))
  | rebind l => exact Prog.Within.lift l (tables (Rebind.within _ _ _ _))
  | primary l => exact Prog.Within.lift l (tables (Primary.within _ _ _ _))
  | asset l => exact Prog.Within.lift l (tables (Asset.exec_within _ _ _ _))

/-- Successful instructions accumulate their actual ledger events. A reverted transaction
adds no ledger events and leaves the current world intact. -/
inductive Reach (initial : World Γ) : World Γ → List LedgerEvent → Prop
  | start : Reach initial initial []
  | step {w v log p} : Reach initial w log → Call Γ p → p.run w = .ok ((),v) →
      Reach initial v (log ++ p.trace w)

theorem accounted {initial v : World Γ} {log : List LedgerEvent} (h : Reach initial v log)
    (d : AssetDefId) : v.ledger.supply d + burnedBy d log = initial.ledger.supply d := by
  induction h with
  | start => simp [burnedBy]
  | step ih call run prev =>
    have step := Rent.accountSupply (within call) run d
    simp only [burnedBy,List.map_append,List.sum_append] at *
    omega

end Iroha.Isi.Account.Alias.Family
