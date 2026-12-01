import Iroha.Isi.Custody.VpnReachable

/-! Custody solvency of every reachable VPN state in the movement projection. It is stated per
lease: the hash-derived custody identity of a lease is injective in the lease id, no signer is a
custody identity, and lease movements use global buckets. The complete numeric adapter adds
maintenance collections, which can debit only enrolled wallets. -/
namespace Iroha.Isi.Custody.Vpn

abbrev Derive := Nat → Nat → AssetDefId → AccountId

/-- The fixed derivation and routing of the network, on one instruction's context. -/
structure Sound (cust : Derive) (ctx : Context) : Prop where
  derive : ctx.crypto.custody = cust
  global : ∀ d s t i j, ctx.kernel.route d s t = some (i,j) → i = .global ∧ j = .global

def key (r : Record) : AssetKey := ⟨r.custody,r.asset,.global⟩

/-- Rows sit at their own id with a derived custody identity, and active ones are funded. -/
def Solvent (cust : Derive) (w : World State) : Prop :=
  ∀ id r, w.fam.leases id = some r → r.lease = id ∧ (∃ n, r.custody = cust n r.lease r.asset) ∧
    (r.status = .active → r.fee ≤ w.ledger.amount (key r))

theorem resolved {ctx p l x m} (h : resolve ctx p l x = .ok m) (good : Sound cust ctx) :
    m = (⟨x.src,x.asset,.global⟩,⟨x.dst,x.asset,.global⟩,x.amount) := by
  simp only [resolve] at h
  cases h1 : check (x.amount != 0) Err.policy with
  | error e => rw [h1] at h; cases h
  | ok u =>
    rw [h1] at h
    cases h2 : ctx.kernel.route x.asset x.src x.dst with
    | none => rw [h2] at h; cases h
    | some ij =>
      obtain ⟨i,j⟩ := ij
      obtain ⟨rfl,rfl⟩ := good.global _ _ _ _ _ h2
      rw [h2] at h
      simp only [lookup,Bind.bind,Except.bind] at h
      split at h
      · cases h
      · split at h
        · cases h
        · cases h; rfl

theorem resolved_all {ctx p l xs ms} (h : List.mapM (resolve ctx p l) xs = .ok ms) (good : Sound cust ctx) :
    ms = xs.map fun x => (⟨x.src,x.asset,.global⟩,⟨x.dst,x.asset,.global⟩,x.amount) := by
  induction xs generalizing ms with
  | nil => cases h; rfl
  | cons x xs ih =>
    rw [List.mapM_cons] at h
    cases hx : resolve ctx p l x with
    | error e => rw [hx] at h; cases h
    | ok m =>
      rw [hx] at h
      cases hr : List.mapM (resolve ctx p l) xs with
      | error e => rw [hr] at h; cases h
      | ok rest =>
        rw [hr] at h
        cases h
        rw [resolved hx good,ih hr]
        rfl

/-- A list of movements never reduces a bucket that is not one of its sources. -/
theorem replay_floor {xs : List Move} {l m : Ledger} (h : replay (xs.map event) l = .ok m) (k : AssetKey)
    (out : ∀ x ∈ xs, x.1 ≠ k) : l.amount k ≤ m.amount k := by
  induction xs generalizing l with
  | nil => cases h; exact Nat.le_refl _
  | cons x xs ih =>
    obtain ⟨n,hn,rest⟩ := replay_cons_ok (show replay (event x :: xs.map event) l = .ok m from h)
    refine Nat.le_trans ?_ (ih rest (fun y hy => out y (List.mem_cons_of_mem _ hy)))
    obtain ⟨_,_,_,_,_,_,_,_,ham⟩ := Ledger.move_ok (show l.move x.1 x.2.1 x.2.2 = .ok n from hn)
    have ne : k ≠ x.1 := fun e => out x List.mem_cons_self e.symm
    rw [ham k,if_neg ne]
    split
    · exact Nat.le_refl _
    · split
      · rename_i e
        subst e
        exact Nat.le_add_right _ _
      · exact Nat.le_refl _

theorem batch_floor {ctx p lease a xs w l} (h : BatchResult ctx p lease a xs w l) (good : Sound cust ctx)
    (k : AssetKey) (out : ∀ x ∈ xs, (⟨x.src,x.asset,.global⟩ : AssetKey) ≠ k) :
    w.ledger.amount k ≤ l.amount k := by
  obtain ⟨_,ms,hm,hr⟩ := h
  refine replay_floor hr k (fun m hm' => ?_)
  rw [resolved_all hm good] at hm'
  obtain ⟨x,hx,rfl⟩ := List.mem_map.1 hm'
  exact out x hx

theorem other_key {cust : Derive} (inj : ∀ n l d n' l' d', cust n l d = cust n' l' d' → l = l')
    {r s : Record} (hr : ∃ n, r.custody = cust n r.lease r.asset) (hs : ∃ n, s.custody = cust n s.lease s.asset)
    (ne : r.lease ≠ s.lease) : key r ≠ key s := by
  obtain ⟨n,hn⟩ := hr
  obtain ⟨m,hm⟩ := hs
  intro e
  have : r.custody = s.custody := congrArg AssetKey.account e
  rw [hn,hm] at this
  exact ne (inj _ _ _ _ _ _ this)

/-- Closing a lease with movements out of its own bucket keeps every other lease funded. -/
theorem close_solvent {cust : Derive} (inj : ∀ n l d n' l' d', cust n l d = cust n' l' d' → l = l')
    {w : World State} {l : Ledger} {r row : Record} (inv : Solvent cust w) (hr : w.fam.leases r.lease = some r)
    (same : row.lease = r.lease ∧ row.custody = r.custody ∧ row.asset = r.asset ∧ row.status ≠ .active)
    (floor : ∀ k, k ≠ key r → w.ledger.amount k ≤ l.amount k) :
    Solvent cust ⟨l,w.authz,write w.fam row⟩ := by
  intro id s hs
  obtain ⟨_,hd,_⟩ := inv _ _ hr
  have hs' : put w.fam.leases row.lease (some row) id = some s := by rw [← write_leases]; exact hs
  unfold put at hs'
  split at hs'
  · rename_i e
    cases hs'
    refine ⟨e.symm,?_,fun act => absurd act same.2.2.2⟩
    obtain ⟨n,hn⟩ := hd
    exact ⟨n,by rw [same.2.1,same.1,same.2.2.1]; exact hn⟩
  · rename_i e
    obtain ⟨hid,hd',hf⟩ := inv id s hs'
    refine ⟨hid,hd',fun act => Nat.le_trans (hf act) (floor _ ?_)⟩
    exact other_key inj hd' hd (by rw [hid]; intro c; exact e (by rw [same.1]; exact c))

abbrev Injective (cust : Derive) := ∀ n l d n' l' d', cust n l d = cust n' l' d' → l = l'

theorem refunded_solvent {cust ctx a r w w'} (inj : Injective cust) (good : Sound cust ctx)
    (inv : Solvent cust w) (hr : w.fam.leases r.lease = some r) (h : Refunded ctx a r w w') :
    Solvent cust w' := by
  obtain ⟨_,_,l,hb,_,rfl⟩ := h
  refine close_solvent inj inv hr ⟨rfl,rfl,rfl,by simp [refundRecord]⟩ (fun k hk => ?_)
  refine batch_floor hb good k (fun x hx => ?_)
  rw [List.mem_singleton.1 hx]
  exact Ne.symm hk

theorem cleaned_solvent {cust ctx a which w w'} (inj : Injective cust) (good : Sound cust ctx)
    (inv : Solvent cust w) (h : Cleaned ctx a which w w') : Solvent cust w' := by
  unfold Cleaned at h
  split at h
  · rename_i id _
    obtain ⟨old,ho,hr⟩ := h
    have e := (inv _ _ ho).1
    exact refunded_solvent inj good inv (by rw [e]; exact ho) hr
  · rw [h]; exact inv

theorem settled_solvent {cust ctx a lease p v w w'} (inj : Injective cust) (good : Sound cust ctx)
    (inv : Solvent cust w) (h : Settled ctx a lease p v w w') : Solvent cust w' := by
  obtain ⟨r,hr,_,_,_,_,_,e,t,_,_,l,hb,_,rfl⟩ := h
  have hid := (inv _ _ hr).1
  have hr' : w.fam.leases r.lease = some r := by rw [hid]; exact hr
  refine close_solvent (r := r) inj inv hr' ⟨rfl,rfl,rfl,by simp [settleRecord]⟩ (fun k hk => ?_)
  refine batch_floor hb good k (fun x hx => ?_)
  have : x.src = r.custody ∧ x.asset = r.asset := by
    simp only [payouts,List.mem_append] at hx
    rcases hx with hx | hx <;> split at hx <;> first | (cases hx; done) | (rw [List.mem_singleton.1 hx]; exact ⟨rfl,rfl⟩)
  rw [this.1,this.2]
  exact Ne.symm hk

theorem funded_solvent {cust ctx a q w w'} (good : Sound cust ctx)
    (signer : ∀ n l d, cust n l d ≠ a) (inv : Solvent cust w) (h : Funded ctx a q w w') :
    Solvent cust w' := by
  obtain ⟨_,_,tx,_,_,l,hb,_,rfl⟩ := h
  rw [good.derive] at hb ⊢
  have amt : ∀ k, (withCustody (cust q.network q.lease q.asset) w).ledger.amount k = w.ledger.amount k := by
    intro k
    unfold withCustody
    split <;> rfl
  have fam : (withCustody (cust q.network q.lease q.asset) w).fam = w.fam := withCustody_fam _ _
  have floor : ∀ k : AssetKey, k.account ≠ a → w.ledger.amount k ≤ l.amount k := by
    intro k hk
    rw [← amt k]
    refine batch_floor hb good k (fun x hx e => hk ?_)
    rw [List.mem_singleton.1 hx] at e
    rw [← e]
  intro id s hs
  have hs' : put w.fam.leases q.lease (some (openRecord q (cust q.network q.lease q.asset) tx ctx.now)) id = some s := by
    have : (write (withCustody (cust q.network q.lease q.asset) w).fam
      (openRecord q (cust q.network q.lease q.asset) tx ctx.now)).leases id = some s := hs
    rw [write_leases,fam] at this
    exact this
  unfold put at hs'
  split at hs'
  · rename_i e
    cases hs'
    refine ⟨e.symm,⟨q.network,rfl⟩,fun _ => ?_⟩
    obtain ⟨_,ms,hm,hr⟩ := hb
    have all := resolved_all hm good
    simp only [List.map_cons,List.map_nil] at all
    subst all
    obtain ⟨n,hn,rest⟩ := replay_cons_ok hr
    cases rest
    obtain ⟨_,_,_,_,_,_,_,_,ham⟩ := Ledger.move_ok (show (withCustody (cust q.network q.lease q.asset) w).ledger.move
      ⟨a,q.asset,.global⟩ ⟨cust q.network q.lease q.asset,q.asset,.global⟩ q.tariff.fee = .ok l from hn)
    have ne : (⟨a,q.asset,.global⟩ : AssetKey) ≠ ⟨cust q.network q.lease q.asset,q.asset,.global⟩ := fun e' =>
      signer q.network q.lease q.asset (congrArg AssetKey.account e').symm
    show q.tariff.fee ≤ l.amount ⟨cust q.network q.lease q.asset,q.asset,.global⟩
    rw [ham,if_neg ne,if_neg (Ne.symm ne),if_pos rfl]
    exact Nat.le_add_left _ _
  · obtain ⟨hid,hd,hf⟩ := inv id s hs'
    refine ⟨hid,hd,fun act => Nat.le_trans (hf act) (floor _ ?_)⟩
    obtain ⟨n,hn⟩ := hd
    show s.custody ≠ a
    rw [hn]
    exact signer _ _ _

/-- Instructions under the network's fixed derivation, signed by accounts outside it. -/
inductive SoundStep (cust : Derive) : World State → World State → Prop where
  | opening (good : Sound cust ctx) (signer : ∀ n l d, cust n l d ≠ a)
      (h : (openLease ctx a q).run w = .ok ((),v)) : SoundStep cust w v
  | settling (good : Sound cust ctx) (h : (settle ctx a lease p voucher).run w = .ok ((),v)) : SoundStep cust w v
  | refunding (good : Sound cust ctx) (h : (refund ctx a lease).run w = .ok ((),v)) : SoundStep cust w v

inductive SoundReach (cust : Derive) (w : World State) : World State → Prop where
  | refl : SoundReach cust w w
  | next : SoundReach cust w v → SoundStep cust v t → SoundReach cust w t

/-- Every active lease stays fully funded in its own custody bucket: openings add the quoted fee,
settlements and refunds draw only on the bucket of the lease they close. -/
theorem reachable_solvent {cust : Derive} {w v : World State} (inj : Injective cust)
    (inv : Solvent cust w) (h : SoundReach cust w v) : Solvent cust v := by
  induction h with
  | refl => exact inv
  | next _ s ih =>
    cases s with
    | opening good signer ho =>
      obtain ⟨_,_,_,_,_,_,_,hc,hc',hf⟩ := (open_ok ..).1 ho
      exact funded_solvent good signer (cleaned_solvent inj good (cleaned_solvent inj good ih hc) hc') hf
    | settling good hs => exact settled_solvent inj good ih ((settle_ok ..).1 hs)
    | refunding good hr =>
      obtain ⟨r,hr',h⟩ := (refund_ok ..).1 hr
      have e := (ih _ _ hr').1
      exact refunded_solvent inj good ih (by rw [e]; exact hr') h

theorem solvent_from_empty {cust : Derive} {w v : World State} (inj : Injective cust)
    (empty : ∀ id, w.fam.leases id = none) (h : SoundReach cust w v) {id r}
    (row : v.fam.leases id = some r) (active : r.status = .active) : r.fee ≤ v.ledger.amount (key r) :=
  (reachable_solvent inj (fun i s hs => by rw [empty] at hs; cases hs) h id r row).2.2 active

end Iroha.Isi.Custody.Vpn
