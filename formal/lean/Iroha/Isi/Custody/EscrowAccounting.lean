import Iroha.Isi.Custody.EscrowLifecycle

/-! A closed marketplace or conditional row accounts for its whole obligation.
The sums below are over the nonzero ledger legs, so omitting a zero court
award does not alter the amount accounted for. -/
namespace Iroha.Isi.Custody.Escrow

def legTotal (legs : Legs) : Nat := (legs.map Prod.snd).sum

def accounted (r n : Row) (legs : Legs) : Prop :=
  n.id = r.id ∧ n.definition = r.definition ∧ n.custody = r.custody ∧
    legTotal legs + n.remaining = r.remaining

theorem exit_accounted {x : Exit} {now a} {r n : Row} {legs} (hf : fundedRow r)
    (h : x.plan now a r = some (n,legs)) : accounted r n legs := by
  cases x with
  | release =>
    simp only [Exit.plan, guard_some, exists_const, Option.bind_eq_bind, Option.bind_eq_some_iff,
      Option.pure_def,Option.some.injEq,Prod.mk.injEq,beq_iff_eq] at h
    obtain ⟨hs,_,b,_,rfl,rfl⟩ := h
    simpa [accounted,closed,legTotal,fundedRow,hs,Status.live] using hf.symm
  | cancel =>
    simp only [Exit.plan, guard_some, exists_const, Option.bind_eq_bind, Option.bind_eq_some_iff,
      Option.pure_def,Option.some.injEq,Prod.mk.injEq,beq_iff_eq,Bool.or_eq_true] at h
    obtain ⟨hs,_,rfl,rfl⟩ := h
    rcases hs with hs|hs <;> simpa [accounted,closed,legTotal,fundedRow,hs,Status.live] using hf.symm
  | expire =>
    simp only [Exit.plan, guard_some, exists_const, Option.bind_eq_bind, Option.bind_eq_some_iff,
      Option.pure_def,Option.some.injEq,Prod.mk.injEq] at h
    obtain ⟨_,_,e,_,_,rfl,rfl⟩ := h
    simp [accounted,closed,legTotal]
  | resolve qb qs ev =>
    simp only [Exit.plan, guard_some, exists_const, Option.bind_eq_bind, Option.bind_eq_some_iff,
      Option.pure_def,Option.some.injEq,Prod.mk.injEq,beq_iff_eq] at h
    obtain ⟨hs,total,ht,he,b,_,rfl,rfl⟩ := h
    have sum := (checkedAdd_eq_some.mp ht).2
    have rem : r.remaining = r.amount := by simpa [fundedRow,hs,Status.live] using hf
    by_cases hb : qb = 0 <;> by_cases hq : qs = 0 <;> simp [accounted,closed,legTotal,hb,hq] <;> omega

theorem attest_accounted {r n out : Row} {o e a now legs}
    (h : attested r now e a o = some n) (hp : attestPlan n now = some (out,legs)) :
    accounted r out legs := by
  simp only [attested, guard_some, exists_const, Option.bind_eq_bind, Option.bind_eq_some_iff,
    Option.pure_def,Option.some.injEq] at h
  obtain ⟨_,_,seqNo,_,_,_,rfl⟩ := h
  unfold attestPlan at hp
  split at hp
  · simp only [Option.bind_eq_bind, Option.bind_eq_some_iff,Option.pure_def,Option.some.injEq,
      Prod.mk.injEq] at hp
    obtain ⟨b,_,rfl,rfl⟩ := hp
    simp [accounted,closed,evidenceAfter,legTotal]
  · cases hp
    simp [accounted,evidenceAfter,legTotal]

theorem exit_payout {w w' : World State} {x id a} (hi : coherent w.fam.tables.rows)
    (h : (exitExec x id a).run w = .ok ((),w')) :
    ∃ r n legs, w.fam.tables.rows id = some r ∧ w'.fam.tables.rows id = some n ∧
      Payments w.fam r legs w.ledger w'.ledger ∧ accounted r n legs := by
  obtain ⟨_,_,r,hr,⟨n,legs⟩,hp,l,hl,s,hw,rfl⟩ := exit_ok.mp h
  obtain ⟨hid,hf⟩ := hi _ _ hr
  have ha := exit_accounted hf hp
  exact ⟨r,n,legs,hr,by rw [written_rows hw]; simp [put,ha.1,hid],hl,ha⟩

theorem attest_payout {w w' : World State} {id e a} (hi : coherent w.fam.tables.rows)
    (h : (attest id e a).run w = .ok ((),w')) :
    ∃ r n legs, w.fam.tables.rows id = some r ∧ w'.fam.tables.rows id = some n ∧
      Payments w.fam r legs w.ledger w'.ledger ∧ accounted r n legs := by
  obtain ⟨_,r,hr,o,_,mid,hm,⟨n,legs⟩,hp,l,hl,s,hw,rfl⟩ := attest_ok.mp h
  have ha := attest_accounted hm hp
  exact ⟨r,n,legs,hr,by rw [written_rows hw]; simp [put,ha.1,(hi _ _ hr).1],hl,ha⟩

end Iroha.Isi.Custody.Escrow
