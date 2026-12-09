import Iroha.Isi.Finance.RwaTypes

/-! Single-lot instructions. Holdings live in the lot table. Frozen status can be overridden by
a configured controller on owner-or-controller paths. A control replacement requires either
authority even on a frozen lot. -/
namespace Iroha.Isi.Finance.Rwa

inductive Local where
  | freeze (frozen : Bool)
  | hold (q : Quantity)
  | release (q : Quantity)
  | redeem (q : Quantity)
  | controls (c : Controls)
  | setField (k v : String)
  | removeField (k : String)

def Local.before (op : Local) (s : Tables) : Guards :=
  match op with
  | .hold q | .release q | .redeem q => [(decide (0 < q.val),.policy)]
  | .setField _ v => [(s.fits v,.policy)]
  | _ => []

def Local.guards (op : Local) (z : Authz) (a : AccountId) (r : Lot) : Guards :=
  let ctrl := (controller z a r, Err.unauthorized)
  let owner := (authorized z a r, Err.unauthorized)
  let notFrozen := (thawed z a r, Err.policy)
  match op with
  | .freeze _ => [(r.controls.freeze,.policy),ctrl]
  | .hold q => [(r.controls.hold,.policy),ctrl,(r.spec.admits q,.spec),
      (representable (r.held + q),.arithmetic),(subOK r.quantity (r.held+q),.arithmetic)]
  | .release q => [(r.controls.hold,.policy),ctrl,(r.spec.admits q,.spec),(subOK r.held q,.arithmetic)]
  | .redeem q => [owner,notFrozen,(r.controls.redeem,.policy),(r.spec.admits q,.spec)] ++
      availability r q ++ [(subOK r.quantity q,.arithmetic)]
  | .controls _ => [owner]
  | .setField .. => [owner,notFrozen]
  | .removeField k => [owner,notFrozen,((r.metadata.lookup k).isSome,.notFound)]

def Local.after (op : Local) (s : Tables) (id : Id) (r : Lot) : Tables :=
  match op with
  | .freeze b => s.freeze id r b
  | .hold q => s.write id {r with held := r.held + q}
  | .release q => s.write id {r with held := r.held - q}
  | .redeem q => s.write id {r with quantity := r.quantity - q}
  | .controls c => s.write id {r with controls := c}
  | .setField k v => s.write id {r with metadata :=
      ((k,v)::(r.metadata.filter (·.1 != k))).mergeSort (fun x y => decide (x.1 ≤ y.1))}
  | .removeField k => s.write id {r with metadata := r.metadata.filter (·.1 != k)}

def Local.exec (op : Local) (a : AccountId) (id : Id) : Prog Tables Unit := do
  let w ← view
  checks (op.before w.fam)
  let r ← expect (w.fam.rows id) .notFound
  checks (op.guards w.authz a r)
  setFam (op.after w.fam id r)

theorem Local.ok (op : Local) (a id) (w w' : World Tables) :
    (op.exec a id).run w = .ok ((),w') ↔ Passed (op.before w.fam) ∧
      ∃ r, w.fam.rows id = some r ∧ Passed (op.guards w.authz a r) ∧
        w' = {w with fam := op.after w.fam id r} := by isi_ok [Local.exec, checks_ok]

theorem Local.within (op : Local) (a id) : (op.exec a id).Within Effects.tables := by
  unfold Local.exec; effects [checks_within]

def Local.authorityGuard (op : Local) (z : Authz) (a : AccountId) (r : Lot) : Bool :=
  match op with
  | .freeze _ | .hold _ | .release _ => controller z a r
  | _ => authorized z a r

theorem Local.authority (op : Local) (a id) {w w' : World Tables}
    (h : (op.exec a id).run w = .ok ((),w')) :
    ∃ r, w.fam.rows id = some r ∧ op.authorityGuard w.authz a r = true := by
  obtain ⟨_,r,hr,g,_⟩ := (op.ok _ _ _ _).1 h
  refine ⟨r,hr,g (_, .unauthorized) ?_⟩
  cases op <;> simp [Local.guards]

theorem Local.covered (op : Local) (a id) {w w' : World Tables}
    (h : (op.exec a id).run w = .ok ((),w')) (hc : HeldCovered w.fam) : HeldCovered w'.fam := by
  obtain ⟨_,r,hr,g,rfl⟩ := (op.ok _ _ _ _).1 h
  have prior := hc id r hr
  cases op with
  | freeze b => exact hc.freeze id r hr b
  | hold q =>
    apply hc.write
    have hyp := g (subOK r.quantity (r.held+q),.arithmetic) (by simp [Local.guards])
    simp only [subOK, Bool.and_eq_true, decide_eq_true_eq] at hyp
    exact hyp.1
  | redeem q =>
    apply hc.write
    have hyp := g (decide (q.val ≤ r.quantity-r.held),.policy) (by simp [Local.guards, availability])
    have := of_decide_eq_true hyp
    change r.held ≤ r.quantity-q.val
    omega
  | release q => exact hc.write _ _ (Nat.le_trans (Nat.sub_le _ _) prior)
  | controls c => exact hc.write _ _ prior
  | setField k v => exact hc.write _ _ prior
  | removeField k => exact hc.write _ _ prior

theorem Local.redeem_exact (a id q) {w w' : World Tables}
    (h : ((Local.redeem q).exec a id).run w = .ok ((),w')) :
    ∃ r r', w.fam.rows id = some r ∧ w'.fam.rows id = some r' ∧
      r'.quantity + q.val = r.quantity ∧ r'.held = r.held ∧ thawed w.authz a r = true := by
  obtain ⟨_,r,hr,g,rfl⟩ := ((Local.redeem q).ok _ _ _ _).1 h
  have b := g (subOK r.quantity q,.arithmetic) (by simp [Local.guards])
  simp only [subOK, Bool.and_eq_true, decide_eq_true_eq] at b
  have l : q.val ≤ r.quantity := b.1
  exact ⟨r,{r with quantity := r.quantity-q.val},hr,by simp [Local.after, Tables.write,put], Nat.sub_add_cancel l,rfl,
    g (thawed w.authz a r, .policy) (by simp [Local.guards])⟩

end Iroha.Isi.Finance.Rwa
