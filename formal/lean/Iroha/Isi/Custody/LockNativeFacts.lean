import Iroha.Isi.Custody.LockNative
import Iroha.Isi.Custody.EscrowNativeFacts

/-! Characterizations and authority of native lock execution on the composed numeric state.
Success names both the intermediate overlay after each charge and the final index/record state. -/
namespace Iroha.Isi.Custody.Locks.Native

theorem on_ok {p : Prog NativeWorld.State α} {w v : World State} {a} :
    (onNative p).run w = .ok (a,v) ↔ ∃ n, p.run (nw w) = .ok (a,n) ∧ v = pack w n :=
  Joined.lift_ok

def Published (w v : World State) (p : OpeningPlan) : Prop :=
  ∃ s, recordOpening (localTables w.fam) p = some s ∧
    v = {w with fam := {w.fam with native := NativeWorld.sync {w.fam.native with escrow := s.escrow}}}

theorem publish_ok {w v : World State} {p u} : (publishOpen p).run w = .ok (u,v) ↔ Published w v p := by
  isi_ok [publishOpen,Published]

def Opened (a : AccountId) (i : OpenArgs) (o : Option ControlledOpen) (w v : World State) : Prop :=
  ∃ p, prepareOpen (lw w) a i o = some p ∧
    ∃ n, EscrowNative.Ensured p.row.custody (nw w) n ∧
    ∃ k, EscrowNative.Funded p.row (nw (pack w n)) k ∧ Published (pack (pack w n) k) v p

theorem open_ok {a i o w v} : (openLock a i o).run w = .ok ((),v) ↔ Opened a i o w v := by
  isi_ok [openLock,Opened,on_ok,EscrowNative.ensured_ok,EscrowNative.fund_ok,publish_ok]
  grind

def Paid (p : Claim) (w v : World State) : Prop :=
  match p.waterfall with
  | none => ∃ n, EscrowNative.Paid p.row p.party p.amount (nw w) n ∧ v = pack w n
  | some (f,pins) => ∃ es i, waterfallPlan w p f pins = some (es,i) ∧
      ∃ n, Batch.Success f.subject i es (Joined.sub NativeWorld.numericLens (NativeWorld.synced (nw w))) n ∧
        v = pack w (NativeWorld.synced (Joined.merge NativeWorld.numericLens (NativeWorld.synced (nw w)) n))

theorem pay_ok {p w v} {u : Unit} : (pay p).run w = .ok (u,v) ↔ Paid p w v := by
  cases u
  cases h : p.waterfall with
  | none => simp only [pay,h,on_ok,EscrowNative.pay_ok,Paid]
  | some x =>
    cases x
    isi_ok [pay,h,on_ok,NativeWorld.nl,NativeWorld.liftSync_ok,Batch.execute_ok,Paid,Prod.exists]
    grind

def Mutated (a : AccountId) (c : Corridor) (id : Escrow.Id) (m : Mode) (w v : World State) : Prop :=
  ∃ p, claim (localTables w.fam) w.ledger a c id m = some p ∧
    ∃ k, Paid p w k ∧ ∃ r, successor p.row (lw w).fam.escrow.context.now m = some r ∧
      ∃ n, EscrowNative.Published r none (nw k) n ∧ v = pack k n

theorem mutate_ok {a c id m w v} :
    (mutate a c id m).run w = .ok ((),v) ↔ Mutated a c id m w v := by
  isi_ok [mutate,Mutated,pay_ok,on_ok,EscrowNative.publish_ok]

theorem claim_ok {s l a c id m p} : claim s l a c id m = some p ↔
    controller c s l a id m = some p.waterfall ∧ positiveInput m = true ∧
      s.escrow.tables.rows id = some p.row ∧ p.row.kind = .lock ∧
        s.orderMarker id = none ∧ s.channelMarker id = none ∧ s.pinned id = false ∧
        p.row.status = .locked ∧
        mayMutate p.row c a m = true ∧ destination l s.escrow.context.now p.row m = some p.party ∧
        p.amount = debit p.row m := by
  cases p
  simp only [claim,Option.bind_eq_bind,Option.bind_eq_some_iff,Option.pure_def,Option.some.injEq,
    Claim.mk.injEq,beq_iff_eq,Option.isNone_iff_eq_none]
  simp [guard,pure,failure]
  grind

theorem open_authority {a i o w v} (h : (openLock a i o).run w = .ok ((),v)) :
    ∃ p, prepareOpen (lw w) a i o = some p ∧ p.row.seller = source a o ∧
      ∀ x, o = some x → (∃ f, authenticate (lw w).fam.contract w.ledger a x.terms = some f ∧ f.subject = a) ∧
        canDebit w.ledger w.authz a x.source i.definition = true := by
  obtain ⟨p,hp,_⟩ := open_ok.mp h
  obtain ⟨_,he,ho⟩ := prepareOpen_shape hp
  refine ⟨p,hp,by simp [he,opening],?_⟩
  intro x hx
  obtain ⟨b,hb⟩ := ho x hx
  exact open_grant hb

theorem mutate_authority {a c id m w v} (h : (mutate a c id m).run w = .ok ((),v)) :
    ∃ p : Claim, (lw w).fam.escrow.tables.rows id = some p.row ∧ p.row.status = .locked ∧
      mayMutate p.row c a m = true ∧ ∀ pins, c = .controlled pins →
        ∃ t f, existing (lw w).fam id = some t ∧ authenticate (lw w).fam.contract w.ledger a t = some f ∧
          f.subject = a ∧ f.address = t.controller := by
  obtain ⟨p,hp,_⟩ := mutate_ok.mp h
  obtain ⟨hr,_,ht,_,_,_,_,hs,ha,_⟩ := claim_ok.mp hp
  refine ⟨p,ht,hs,ha,?_⟩
  rintro pins rfl
  exact controller_authority hr

theorem terminal {a c id m w v r} (h : (lw w).fam.escrow.tables.rows id = some r)
    (ht : r.status ≠ .locked) : (mutate a c id m).run w ≠ .ok ((),v) := by
  intro run
  obtain ⟨p,hr,hs,_⟩ := mutate_authority run
  rw [h] at hr
  exact ht ((Option.some.inj hr) ▸ hs)

end Iroha.Isi.Custody.Locks.Native
