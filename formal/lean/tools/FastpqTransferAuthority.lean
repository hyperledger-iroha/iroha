import Iroha.Isi.Asset.NumericTransfer

/-! Permissions on a successful standalone ambient transfer in the ISI model.
From `formal/lean`, run `lake build Iroha` and then
`lake env lean tools/FastpqTransferAuthority.lean`.

For a non-genesis signed transfer outside a contract, the Initial executor
checks the submitted key before the handler resolves any balance scope.
The initial and hinted lookups read the pre-admission world. The receiver
hook may create the destination or charge a fee. The final permission is
proved in that hook's successor, on the exact source of the plan passed to
the transcript and balance writes. The model treats lookups as pure and
recomputes keys that Rust can reuse during read-only phases. -/

namespace Fastpq.Security.TransferAuthority
open Iroha Iroha.Isi.Asset Iroha.Isi.Asset.Numeric

private theorem bind_ok {r : Except Err α} {f : α → Except Err β} {x : β} :
    (r >>= f) = .ok x ↔ ∃ y, r = .ok y ∧ f y = .ok x := by
  cases r <;> simp [Bind.bind,Except.bind]

private theorem passed {b : Bool} {u : Unit} (ok : check b .unauthorized = .ok u) :
    b = true := by
  cases b <;> simp [check] at ok ⊢

theorem submitted {w a s key} (owner : transferOwner w a s = .ok key) :
    sourceAuthority w a s = true :=
  ((transferOwner_ok ..).mp owner).2.1

/-- Admission requires permission on both resolutions, even when scopes differ. -/
theorem before {w a s q cs} (pre : preAdmission w a s q true = .ok cs) :
    ∃ initial hint routed,
      Routing.resolve w.fam.routing w.ledger s = .ok initial ∧
      sourceAuthority w a initial = true ∧
      Routing.sourceHint w.fam.routing w.ledger s = .ok hint ∧
      Routing.resolve w.fam.routing w.ledger s hint = .ok routed ∧
      sourceAuthority w a routed = true := by
  simp only [preAdmission, if_true, bind_ok] at pre
  obtain ⟨_,_,_,_,_,_,initial,r,_,first,hint,h,routed,t,_,_,_,second,_⟩ := pre
  exact ⟨initial,hint,routed,r,passed first,h,t,passed second⟩

theorem refused {w a s q hint routed}
    (route : Routing.sourceHint w.fam.routing w.ledger s = .ok hint)
    (selected : Routing.resolve w.fam.routing w.ledger s hint = .ok routed)
    (denied : sourceAuthority w a routed = false) :
    ∀ cs, preAdmission w a s q true ≠ .ok cs := by
  intro cs ok
  obtain ⟨_,h,k,_,_,h₁,h₂,authorized⟩ := before ok
  cases Except.ok.inj (route.symm.trans h₁)
  cases Except.ok.inj (selected.symm.trans h₂)
  simp [denied] at authorized

/-- All four checks belong to one execution, with no assumption that
admission preserves the routing state or the actor's grants. -/
theorem executed {a s t q w v} (ok : (Transfer.exec a s t q).run w = .ok ((),v)) :
    let dst := AssetKey.mk t s.definition .global
    ∃ initial hint routed p admitted prepared call,
      sourceAuthority w a s = true ∧
      Routing.resolve w.fam.routing w.ledger s = .ok initial ∧
      sourceAuthority w a initial = true ∧
      Routing.sourceHint w.fam.routing w.ledger s = .ok hint ∧
      Routing.resolve w.fam.routing w.ledger s hint = .ok routed ∧
      sourceAuthority w a routed = true ∧
      (ordinaryReceive a dst q).run w = .ok ((),admitted) ∧
      Prepared a s dst q true (ordinaryReceive a dst q) .payment none w p prepared ∧
      checkMovement admitted s dst q = .ok (p.source,p.destination) ∧
      sourceAuthority admitted a p.source = true ∧
      lookup prepared.fam.callHash .policy = .ok call ∧
      Transcript.Wrapped transcriptLens maintenanceLens a call [p.toTranscript]
        (applyPlan p false) prepared () v := by
  obtain ⟨_,p,prepared,call,owner,plan,hash,applied⟩ := (Transfer.ok ..).mp ok
  have saved := plan
  obtain ⟨_,m,⟨src,dst⟩,_,pre,received,read,_,_,finished⟩ := plan
  obtain ⟨initial,hint,routed,r,first,h,t,second⟩ := before pre
  obtain ⟨keys,allowed⟩ := (routedMovement_ok ..).mp read
  obtain ⟨hs,ht,_⟩ := prepared_endpoints finished
  refine ⟨initial,hint,routed,p,m,prepared,call,submitted owner,r,first,h,t,second,received,
    saved,?_,?_,hash,applied⟩
  · rw [hs,ht]
    exact keys
  · rw [hs]
    exact allowed rfl

theorem routed {w s t q k} (ok : checkMovement w s t q = .ok k) :
    ∃ hint, Routing.sourceHint w.fam.routing w.ledger s = .ok hint ∧
      Routing.resolve w.fam.routing w.ledger s hint = .ok k.1 := by
  simp only [checkMovement,bind_ok] at ok
  obtain ⟨⟨u,v⟩,selected,body⟩ := ok
  simp only [Pure.pure,Except.pure,Except.ok.injEq] at body
  repeat' obtain ⟨_,_,body⟩ := body
  simp only [Routing.transferKeys,bind_ok,Pure.pure,Except.pure,Except.ok.injEq] at selected
  obtain ⟨_,_,h,hh,_,sr,_,_,_,_,pair⟩ := selected
  cases pair
  exact ⟨h,hh,sr⟩

private theorem fee_frame {a t fee w m}
    (ok : Admission.feeResult (charge a t) fee w m) : m.authz = w.authz := by
  cases fee with
  | none => change m = w at ok; exact congrArg World.authz ok
  | some f => exact (charge_within chargeClass rfl rfl rfl a t f).authz_eq rfl ok

/-- The fee cannot edit grants. Any new recipient role is granted to a previously
unregistered account and so cannot give a registered signer a new permission. -/
private theorem registered {a dst q w m k}
    (present : w.ledger.account a = true)
    (received : (ordinaryReceive a dst q).run w = .ok ((),m))
    (allowed : sourceAuthority m a k = true) : sourceAuthority w a k = true := by
  unfold ordinaryReceive admit at received
  rw [Admission.exec_ok_iff] at received
  split at received
  · exact received ▸ allowed
  · rename_i absent
    have other : a ≠ dst.account := by
      rintro rfl
      exact absent present
    obtain ⟨p,n,_,fee,_,rfl⟩ := received
    have frame := fee_frame fee
    cases role : p.role <;>
      simp only [sourceAuthority,Admission.successor,Admission.grant,replace,other,
        frame,present,role,Option.elim,↓reduceIte,Bool.or_eq_true,Bool.and_eq_true] at allowed ⊢ <;>
      exact allowed.imp_left (Or.imp_right fun d => ⟨True.intro,d.2⟩)

/-- A successful standalone plan authorizes the exact physical source in the
input world. The executor permits an unregistered actor only as source owner. -/
theorem preworld {a s t q w key p m}
    (owner : transferOwner w a s = .ok key)
    (plan : Prepared a s (AssetKey.mk t s.definition .global) q true
      (ordinaryReceive a (AssetKey.mk t s.definition .global) q) .payment none w p m) :
    sourceAuthority w a p.source = true := by
  obtain ⟨_,n,⟨u,v⟩,_,_,received,read,_,_,finished⟩ := plan
  obtain ⟨keys,auth⟩ := (routedMovement_ok ..).mp read
  rw [(prepared_endpoints finished).1]
  by_cases same : a = s.account
  · obtain ⟨_,_,sr⟩ := routed keys
    have eq : u.account = s.account := (Routing.resolve_preserves_identity sr).1
    simp [sourceAuthority,same,eq]
  · have present := ((transferOwner_ok ..).mp owner).1.resolve_left same
    exact registered present received (auth rfl)

#print axioms submitted
#print axioms routed
#print axioms preworld
#print axioms before
#print axioms refused
#print axioms executed

end Fastpq.Security.TransferAuthority
