import Iroha.Isi.Custody.LockNativeFacts
import Iroha.Isi.Custody.LockReachable
import Iroha.Isi.Custody.EscrowNativeEffects

/-! Value, authority and finality of the composed lock programs. Supply preservation includes
every auxiliary maintenance charge. Terminal finality ranges across all eight entry points. -/
namespace Iroha.Isi.Custody.Locks.Native

theorem open_within (a i o) : (openLock a i o).Within Locks.openingEffects := by
  have hw (r : Escrow.Row) : (EscrowNative.fund r).Within Locks.openingEffects :=
    EscrowNative.funding_within r
  have ha (k : AccountId) : (NativeWorld.el (Escrow.ensureAccount k)).Within Locks.openingEffects :=
    NativeWorld.liftSync_within rfl _ (Escrow.ensure_within rfl _)
  unfold openLock publishOpen onNative
  effects [fun p => Prog.Within.lift nativeLens p,hw,ha]

theorem pay_within (p : Claim) : (pay p).Within Effects.transfers := by
  unfold pay onNative
  cases h : p.waterfall with
  | none => exact Prog.Within.lift nativeLens (EscrowNative.payment_within p.row p.party p.amount)
  | some z =>
    cases z
    effects [fun p => Prog.Within.lift nativeLens p,
      fun e => NativeWorld.liftSync_within (c := Effects.transfers) rfl NativeWorld.numericLens e,Batch.execute_within]

theorem mutate_within (a c id m) : (mutate a c id m).Within Effects.transfers := by
  have hw (r : Escrow.Row) : (NativeWorld.el (Escrow.write r)).Within Effects.transfers :=
    NativeWorld.liftSync_within rfl _ (Escrow.write_within rfl r none)
  unfold mutate onNative
  effects [pay_within,fun p => Prog.Within.lift nativeLens p,hw]

theorem open_supply {a i o w v} (run : (openLock a i o).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := (open_within ..).supply_eq rfl rfl rfl run

theorem mutate_supply {a c id m w v} (run : (mutate a c id m).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := (mutate_within ..).supply_eq rfl rfl rfl run

/-- Ordinary expiry accepts every signing identity when any signer can expire this exact record. -/
theorem expire_signer_independent (w : World State) (a b : AccountId) (id : Escrow.Id) :
    (mutate a .ordinary id .expire).run w = (mutate b .ordinary id .expire).run w := by
  rfl

def rows (w : World State) := w.fam.native.escrow.tables.rows

private theorem numeric_rows {m a s t q i w v} (h : EscrowNative.NumericRun m a s t q i w v) :
    v.fam.escrow.tables.rows = w.fam.escrow.tables.rows := by
  obtain ⟨_,_,rfl⟩ := h
  rfl

theorem paid_rows {p w v} (h : Paid p w v) : rows v = rows w := by
  unfold Paid at h
  cases hw : p.waterfall with
  | none =>
    rw [hw] at h
    obtain ⟨n,⟨_,_,hm⟩,rfl⟩ := h
    exact numeric_rows hm
  | some pair =>
    cases pair
    rw [hw] at h
    obtain ⟨_,_,_,_,_,rfl⟩ := h
    rfl

theorem open_rows {a i o w v} (h : (openLock a i o).run w = .ok ((),v)) :
    ∃ r, rows w i.id = none ∧ r.id = i.id ∧ r.remaining = r.amount ∧ rows v = Escrow.put (rows w) i.id (some r) := by
  obtain ⟨p,hp,n,⟨_,rfl⟩,k,⟨_,_,hn⟩,out,ho,rfl⟩ := open_ok.mp h
  obtain ⟨habs,hrow,_⟩ := prepareOpen_shape hp
  have hpre := numeric_rows hn
  have e : p.row.id = i.id := by simp [hrow,opening]
  refine ⟨p.row,habs,e,by simp [hrow,opening],?_⟩
  have store : out.escrow.tables.rows =
      Escrow.put k.fam.escrow.tables.rows p.row.id (some p.row) := recordOpening_rows ho
  change out.escrow.tables.rows = _
  rw [store,e,hpre]
  rfl

theorem mutate_rows {a c id m w v} (h : (mutate a c id m).run w = .ok ((),v)) :
    ∃ r next, rows w id = some r ∧ r.status = .locked ∧ next.id = r.id ∧ next.amount = r.amount ∧
      rows v = Escrow.put (rows w) r.id (some next) ∧ next.remaining + debit r m = r.remaining := by
  obtain ⟨p,hp,k,hk,n,hn,vn,⟨out,ho,rfl⟩,rfl⟩ := mutate_ok.mp h
  obtain ⟨_,_,hr,_,_,_,_,hs,_⟩ := claim_ok.mp hp
  obtain ⟨hi,ha,hb⟩ := successor_budget hn
  refine ⟨p.row,n,hr,hs,hi,ha,?_,hb⟩
  change out.tables.rows = _
  rw [Escrow.written_rows ho,hi]
  exact congrArg (fun t => Escrow.put t p.row.id (some n)) (paid_rows hk)

inductive Step : World State → World State → Prop
  | opening {a i o w v} : (openLock a i o).run w = .ok ((),v) → Step w v
  | mutation {a c id m w v} : (mutate a c id m).run w = .ok ((),v) → Step w v

inductive Reachable (w : World State) : World State → Prop
  | initial : Reachable w w
  | next {u v} : Reachable w u → Step u v → Reachable w v

/-- Every sequence preserves a terminal row when records began under their own canonical IDs.
The single-step freshness and identifier premises are exposed for mixed-family composition. -/
def Indexed (w : World State) := ∀ i r, rows w i = some r → r.id = i

theorem indexed_step {w v} (hi : Indexed w) (h : Step w v) : Indexed v := by
  cases h with
  | opening run =>
    obtain ⟨r,_,hr,_,hrows⟩ := open_rows run
    intro i s hs
    rw [hrows] at hs
    unfold Escrow.put at hs
    split at hs
    · grind
    · exact hi _ _ hs
  | mutation run =>
    obtain ⟨r,n,hr,_,hn,_,hrows,_⟩ := mutate_rows run
    intro i s hs
    rw [hrows] at hs
    unfold Escrow.put at hs
    split at hs
    · grind
    · exact hi _ _ hs

theorem terminal_step {w v i r} (idx : Indexed w) (hr : rows w i = some r)
    (ht : r.status ≠ .locked) (h : Step w v) : rows v i = some r := by
  cases h with
  | opening run =>
    obtain ⟨n,habs,_,_,hrows⟩ := open_rows run
    rw [hrows]
    unfold Escrow.put
    split <;> grind
  | mutation run =>
    obtain ⟨old,n,hold,locked,_,_,hrows,_⟩ := mutate_rows run
    rw [hrows]
    unfold Escrow.put
    have hid := idx _ _ hold
    split <;> grind

theorem reachable_final {w v i r} (idx : Indexed w) (hr : rows w i = some r)
    (ht : r.status ≠ .locked) (h : Reachable w v) : Indexed v ∧ rows v i = some r := by
  induction h with
  | initial => exact ⟨idx,hr⟩
  | next _ step ih => exact ⟨indexed_step ih.1 step,terminal_step ih.1 ih.2 ht step⟩

end Iroha.Isi.Custody.Locks.Native
