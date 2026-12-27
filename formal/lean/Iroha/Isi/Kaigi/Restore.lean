import Iroha.Isi.Kaigi.Reachable

/-! Correspondence between the guards that write Kaigi state and the time-dependent
route and feedback conditions checked during restoration. Each projection uses its
own ledger time. The Rust tests additionally exercise snapshot decoding and undo.
A report is checked against the call that metadata or the typed tables hold. Under a root that selects
`iroha.kaigi.sessions.v1` a report may outlive a typed call that was pruned; that rule is not modelled here. -/

namespace Iroha.Isi.Kaigi.Restore

/-- Only unexpired routes of active calls require live descriptors. -/
def routeRestorable (now : Nat) (f : State) (m : Manifest) : Prop :=
  now < m.expiry → ∀ h ∈ m.hops, ∃ d k,
    f.registered h.relay = some d ∧ f.relays d h.relay = some k ∧
    k.key = h.key ∧ m.expiry ≤ k.leaseExpiry

/-- An expired route is history, including after retirement or rotation. -/
theorem expired_route_restorable {now : Nat} {m : Manifest} (h : m.expiry ≤ now) (f : State) :
    routeRestorable now f m := fun live => False.elim (Nat.not_lt_of_le h live)

/-- A manifest cannot extend the operator's one-hour lease. -/
theorem admitted_hop {ctx : Ctx} {f : State} {l : Ledger} {m : Manifest}
    (live : manifestLive ctx f l m = true) {h : Hop} (mem : h ∈ m.hops) :
    ∃ d k, f.registered h.relay = some d ∧ f.relays d h.relay = some k ∧
      k.key = h.key ∧ m.expiry ≤ k.leaseExpiry ∧ k.leaseExpiry ≤ ctx.now + relayLeaseMs := by
  simp only [manifestLive, Bool.and_eq_true, List.all_eq_true] at live
  have ok := live.2 h mem
  simp only [hopOk, Option.any_eq_true, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq] at ok
  obtain ⟨d, _, ⟨_, hd⟩, k, hk, ⟨_, key⟩, _, covered, bound⟩ := ok
  exact ⟨d, k, hd, hk, key, covered, bound⟩

theorem admitted_route_restorable {ctx : Ctx} {f : State} {l : Ledger} {m : Manifest}
    (live : manifestLive ctx f l m = true) : routeRestorable ctx.now f m := by
  intro _ h mem
  obtain ⟨d, k, hd, hk, key, covered, _⟩ := admitted_hop live mem
  exact ⟨d, k, hd, hk, key, covered⟩

/-- A report always names a registered relay on a route live at execution time,
even if the observation itself was made earlier. -/
theorem report_has_live_relay {ctx : Ctx} {who : AccountId} {a : HealthArgs} {w w' : World State}
    (ok : (reportHealth ctx who a).run w = .ok ((), w')) :
    ∃ d k, w.fam.registered a.relay = some d ∧ w.fam.relays d a.relay = some k ∧
      ctx.now < k.leaseExpiry := by
  obtain ⟨_, _, _, _, _, _, ⟨m, _, live, h, mem, heq⟩, _⟩ := reportHealth_authority ok
  obtain ⟨d, k, hd, hk, _, covered, _⟩ := admitted_hop live mem
  rw [heq] at hd hk
  exact ⟨d, k, hd, hk, Nat.lt_of_lt_of_le (setManifest_expiry live) covered⟩

theorem retired_relay_cannot_be_reported {ctx : Ctx} {who : AccountId} {a : HealthArgs}
    {w w' : World State} (retired : w.fam.registered a.relay = none) :
    (reportHealth ctx who a).run w ≠ .ok ((), w') := by
  intro ok
  obtain ⟨_, _, registered, _⟩ := report_has_live_relay ok
  rw [retired] at registered
  cases registered

/-- Reports are observed within the fixed call lifetime even when no record
update is made (a repeated observation still passes through the edit guard). -/
theorem report_time_bounds {ctx : Ctx} {who : AccountId} {a : HealthArgs} {w w' : World State}
    (ok : (reportHealth ctx who a).run w = .ok ((), w')) :
    ∃ r, stored ctx w.fam a.id = some r ∧ r.createdAt ≤ a.at_ ∧
      a.at_ ≤ ctx.now ∧ a.at_ < callExpiry r := by
  obtain ⟨_, r, _, e, h⟩ := reportHealth_ok.1 ok
  obtain ⟨_, _, _, first, last, noChange, _⟩ := healthBody_cases h.action
  have live := h.allowed.2
  simp [noChange] at live
  exact ⟨r, h.record, first, last, Nat.lt_of_le_of_lt last live⟩

/-- A previously admitted report was observed at or before its block time
and before the fixed deadline. Neither host end nor permissionless expiry
can place the finalized end before it. -/
theorem end_covers_report {ctx : Ctx} {who : AccountId} {a : EndArgs} {w w' : World State}
    (ok : (endCall ctx who a).run w = .ok ((), w')) {r : Record}
    (storedCall : w.fam.calls a.id = some r) {reported : Nat}
    (ordered : reported ≤ ctx.now) (within : reported < callExpiry r) :
    ∃ s t, w'.fam.calls a.id = some s ∧ s.endedAt = some t ∧ reported ≤ t := by
  obtain ⟨old, hr, _, _, result⟩ := endCall_authority ok
  obtain ⟨hc, hid, _⟩ := stored_eq hr
  rw [storedCall] at hc
  cases hc
  rw [hid] at result
  exact ⟨_, _, result, rfl, Nat.le_min.mpr ⟨ordered, Nat.le_of_lt within⟩⟩

end Iroha.Isi.Kaigi.Restore
