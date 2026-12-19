import Iroha.Isi.Custody.EscrowNativeFacts
import Iroha.Isi.Custody.EscrowLifecycle

/-! Effects, value conservation and submission authorities for the composed adapter.
Maintenance charges may introduce additional ledger movements. -/
namespace Iroha.Isi.Custody.EscrowNative
open Escrow
open NativeWorld (nl el)

theorem payment_within (r a q) : (pay r a q).Within Effects.transfers := by
  unfold pay nl
  effects [fun l => NativeWorld.liftSync_within (c := Effects.transfers) rfl l,
    EscrowNumeric.execute_within]

theorem legs_within (r : Row) (ls : Legs) : (legs r ls).Within Effects.transfers := by
  induction ls with
  | nil => exact Prog.Within.pure _
  | cons x xs ih => cases x; unfold legs; effects [payment_within,ih]

theorem finish_within (r n ls) : (finish r n ls).Within Effects.transfers := by
  unfold finish el
  effects [legs_within,fun l => NativeWorld.liftSync_within (c := Effects.transfers) rfl l,
    write_within rfl]

theorem funding_within (r : Row) : (fund r).Within openingEffects := by
  have allowed (m a src dst q i) : (EscrowNumeric.execute m a src dst q i).Within openingEffects :=
    Prog.Within.mono (c := Effects.transfers) (c' := openingEffects) (fun _ => rfl) (fun h => h)
      (by intro e; cases e <;> simp [Effects.transfers,openingEffects,Effects.allows])
      (EscrowNumeric.execute_within m a src dst q i)
  unfold fund nl
  effects [fun l => NativeWorld.liftSync_within (c := openingEffects) rfl l,allowed]

theorem fresh_within (m t a) : (fresh m t a).Within openingEffects := by
  unfold fresh el
  effects [funding_within,fun l => NativeWorld.liftSync_within (c := openingEffects) rfl l,
    ensure_within rfl,write_within rfl]

theorem exit_within (x id a) : (exitExec x id a).Within Effects.transfers := by
  unfold exitExec el
  effects [finish_within,fun l => NativeWorld.liftSync_within (c := Effects.transfers) rfl l,generic_within]

theorem attest_within (id e a) : (attest id e a).Within Effects.transfers := by
  unfold attest el
  effects [finish_within,fun l => NativeWorld.liftSync_within (c := Effects.transfers) rfl l,generic_within]

theorem fresh_conservation {m t a w v} (h : (fresh m t a).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := (fresh_within ..).supply_eq rfl rfl rfl h

theorem exit_conservation {x id a w v} (h : (exitExec x id a).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := (exit_within ..).supply_eq rfl rfl rfl h

theorem attest_conservation {id e a w v} (h : (attest id e a).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := (attest_within ..).supply_eq rfl rfl rfl h

theorem fresh_authority {m t a w v} (h : (fresh m t a).run w = .ok ((),v)) :
    w.ledger.account a = true ∧ ∃ p, prepareFresh (localView w) m t a = some p ∧ p.row.seller = a := by
  obtain ⟨p,hp,_⟩ := fresh_ok.mp h
  obtain ⟨_,_,hs,_,ha,_⟩ := prepare_shape hp
  exact ⟨ha,p,hp,hs⟩

theorem attest_authority {id e a w v} (h : (attest id e a).run w = .ok ((),v)) :
    ∃ r o, (localView w).fam.tables.rows id = some r ∧
      evidenceAdmitted r (localView w).fam.context.now e = some o ∧ o.who = a := by
  obtain ⟨_,r,hr,o,ho,n,hn,_⟩ := attest_ok.mp h
  refine ⟨r,o,hr,ho,?_⟩
  by_cases eq : o.who = a
  · exact eq
  · simp [attested,eq,guard,failure] at hn

theorem release_authority {id a w v} (h : (exitExec .release id a).run w = .ok ((),v)) :
    ∃ r, (localView w).fam.tables.rows id = some r ∧ r.seller = a := by
  obtain ⟨_,_,r,hr,out,ho,_⟩ := exit_ok.mp h
  refine ⟨r,hr,?_⟩
  simp only [Exit.plan, guard_some, exists_const, Option.bind_eq_bind,Option.bind_eq_some_iff] at ho
  exact beq_iff_eq.mp ho.2.1

theorem cancel_authority {id a w v} (h : (exitExec .cancel id a).run w = .ok ((),v)) :
    ∃ r, (localView w).fam.tables.rows id = some r ∧ r.seller = a := by
  obtain ⟨_,_,r,hr,out,ho,_⟩ := exit_ok.mp h
  refine ⟨r,hr,?_⟩
  simp only [Exit.plan, guard_some, exists_const, Option.bind_eq_bind,Option.bind_eq_some_iff] at ho
  exact beq_iff_eq.mp ho.2.1

theorem resolve_authority {id a qb qs e w v} (h : (exitExec (.resolve qb qs e) id a).run w = .ok ((),v)) :
    holdsNamed w.authz a "CanResolveEscrowDispute" = true := (exit_ok.mp h).2.1

/-- Replacing the submitter of a successful expiration preserves the complete witness and successor. -/
theorem expire_permissionless (a : AccountId) {id previous w v}
    (h : (exitExec .expire id previous).run w = .ok ((),v)) :
    (exitExec .expire id a).run w = .ok ((),v) := by
  simpa [exit_ok,Exit.prePermission,Exit.plan] using h

end Iroha.Isi.Custody.EscrowNative
