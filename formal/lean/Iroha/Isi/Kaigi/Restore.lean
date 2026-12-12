import Iroha.Isi.Kaigi.Reachable

/-! Counterexamples. Every node start rebuilds the Kaigi indexes from the stored records
(`collect_kaigi_account_dependencies_from_domains`) and refuses the state when a retained route or a
retained health report is inconsistent. Three sequences of accepted instructions produce a state that
passes every admission check and that no node can load again. -/

namespace Iroha.Isi.Kaigi

/-- The routes and reports the restore routine demands. -/
structure Restorable (f : State) : Prop where
  routes : ∀ i r, f.calls i = some r → r.ended = false → ∀ m, r.manifest = some m →
    ∀ h ∈ m.hops, ∃ d k, f.relays d h.relay = some k ∧ k.key = h.key
  reports : ∀ d a x, f.feedback d a = some x → f.registered a = some d ∧
    ∃ r, f.calls x.call = some r ∧ r.createdAt ≤ x.at_ ∧ ∀ t, r.endedAt = some t → x.at_ ≤ t

namespace Restore

def host : AccountId := ⟨1⟩
def relay (n : Nat) : AccountId := ⟨10 + n⟩
def home : Nat := 5
def call : CallId := ⟨home, 0⟩
def route : Manifest := ⟨[⟨relay 1, 1, 1⟩, ⟨relay 2, 2, 1⟩, ⟨relay 3, 3, 1⟩], 100⟩

def pure_ : Pure := ⟨fun _ => 0, fun _ => 10, fun _ _ => 10, fun _ _ => 10, fun _ => true,
  fun _ _ _ _ => true, fun _ _ _ _ _ _ _ _ _ => true⟩

/-- Block time 200: the route expired at 100. -/
def ctx : Ctx := ⟨0, 9, 200, pure_, fun _ _ => true⟩

def record (m : Option Manifest) : Record :=
  ⟨call, host, none, none, false, m, none, 0, [], [], [], [], false, 0, none, 0, 0, 0, [], [], 0⟩

def lineage : Lineage := ⟨fun _ => true, fun a => [a], id, fun a => some (some a), fun _ => some home,
  fun _ => true⟩

def relayOf (a : AccountId) : Option Relay :=
  if a = relay 1 then some ⟨1, 1⟩ else if a = relay 2 then some ⟨2, 1⟩
  else if a = relay 3 then some ⟨3, 1⟩ else none

/-- An active call whose route names three registered relays, and one optional health report. -/
def fam (report : Option Feedback) : State where
  domains d := d == home
  calls i := if i = call then some (record (some route)) else none
  relays d a := if d = home then relayOf a else none
  feedback d a := if d = home ∧ a = relay 1 then report else none
  registry := [(relay 1, home), (relay 2, home), (relay 3, home)]
  allow _ := none
  deps a := if a = host then [.call call]
    else if a = relay 1 then [.registration home a, .call call] ++
      (if report.isSome then [.feedback home a] else [])
    else if a = relay 2 ∨ a = relay 3 then [.registration home a, .call call] else []
  lineage := lineage
  authVerifier := none
  usageVerifier := none
  proofs := []
  metadataLimit := 1000

def world (f : State) : World State :=
  ⟨⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => true⟩,
    ⟨fun _ => [], fun _ => [], fun _ => none⟩, f⟩

theorem route_restorable : ∀ h ∈ route.hops, ∃ d k,
    (if d = home then relayOf h.relay else none) = some k ∧ k.key = h.key := by
  intro h hm
  simp only [route, List.mem_cons, List.not_mem_nil, or_false] at hm
  rcases hm with rfl | rfl | rfl <;> exact ⟨home, _, rfl, rfl⟩

theorem start_restorable (x : Option Feedback)
    (hx : ∀ y, x = some y → y.call = call ∧ 0 ≤ y.at_) : Restorable (fam x) := by
  refine ⟨fun i r hr _ m hm h hh => ?_, fun d a y hy => ?_⟩
  · simp only [fam] at hr
    split at hr
    · simp only [Option.some.injEq] at hr
      subst hr
      simp only [record, Option.some.injEq] at hm
      subst hm
      exact route_restorable h hh
    · cases hr
  · simp only [fam] at hy
    split at hy
    · rename_i hc
      obtain ⟨rfl, rfl⟩ := hc
      obtain ⟨h1, h2⟩ := hx y hy
      refine ⟨by simp [State.registered, fam, relay, home], record (some route), ?_, h2, ?_⟩
      · simp [fam, h1]
      · intro t ht; cases ht
    · cases hy

/-! ## A relay of an expired route retires -/

def retired : State := unregisteredState (fam none) (relay 1) home

/-- The retirement is admitted because the route expired, the call stays active with the route, and
the restore routine demands a descriptor for every relay of an active call's route. -/
theorem retire_expired_route_counterexample :
    Restorable (fam none) ∧
    (unregisterRelay ctx (relay 1) (relay 1)).run (world (fam none)) = .ok ((), world retired) ∧
    ¬ Restorable retired := by
  refine ⟨start_restorable none (fun y h => by cases h), ?_, fun h => ?_⟩
  · refine unregisterRelay_ok.2 ⟨⟨rfl, rfl⟩, by decide, home, by decide, ?_, rfl⟩
    unfold Passed; decide
  · obtain ⟨d, k, hk, _⟩ := h.routes call (record (some route)) (by rfl) rfl route rfl
      ⟨relay 1, 1, 1⟩ (by simp [route])
    simp only [retired, unregisteredState, fam] at hk
    by_cases hd : d = home
    · subst hd; simp [put] at hk
    · simp [put, hd] at hk

/-! ## A call ends before its latest health report -/

def report : Feedback := ⟨call, host, 0, 150, 0⟩
def endArgs : EndArgs := ⟨call, some 50, ⟨none, none, none, none⟩⟩
def closed : State :=
  withRecord (fam (some report)) (record (some route)).dependents (endedRecord ctx (record (some route)) endArgs)

/-- The host chooses any end time after the creation; the retained report is then later than it. -/
theorem end_before_report_counterexample :
    Restorable (fam (some report)) ∧
    (endCall ctx host endArgs).run (world (fam (some report))) = .ok ((), world closed) ∧
    ¬ Restorable closed := by
  refine ⟨start_restorable _ (fun y h => by cases h; exact ⟨rfl, Nat.zero_le _⟩), ?_, fun h => ?_⟩
  · refine endCall_ok.2 ⟨record (some route), true, endEdit ctx (record (some route)) endArgs, ?_⟩
    refine ⟨rfl, by rfl, rfl, by decide, ?_, .inr (.inl rfl), .inr ⟨_, rfl, ?_, rfl⟩⟩
    · unfold endBody
      rw [if_pos (by decide)]
    · unfold Passed; decide
  · obtain ⟨_, r, hr, _, ht⟩ := h.reports home (relay 1) report (by rfl)
    have : r = endedRecord ctx (record (some route)) endArgs := by
      have e : closed.calls report.call = some (endedRecord ctx (record (some route)) endArgs) := by rfl
      rw [e] at hr; exact (Option.some.inj hr).symm
    subst this
    exact absurd (ht 50 rfl) (by decide)

/-! ## A report about a retired relay -/

def health : HealthArgs := ⟨call, relay 1, 0, 150, 0, 0⟩
def orphan : State := withFeedback retired home (relay 1) (feedbackOf host (record (some route)) health)

/-- The expired route still admits a report; it recreates feedback for a relay that is no longer
registered. Restore refuses it, and no instruction removes it unless the relay registers again. -/
theorem report_retired_relay_counterexample :
    (reportHealth ctx host health).run (world retired) = .ok ((), world orphan) ∧
    orphan.registered (relay 1) = none ∧ ¬ Restorable orphan := by
  refine ⟨?_, by decide, fun h => ?_⟩
  · refine reportHealth_ok.2 ⟨by decide, record (some route), true,
      ⟨none, false, fun f => withFeedback f home (relay 1) (feedbackOf host (record (some route)) health)⟩,
      ⟨rfl, by rfl, rfl, by decide, ?_, .inr (.inl rfl), .inl ⟨rfl, rfl⟩⟩⟩
    unfold healthBody
    rw [if_pos (by decide)]
    unfold reported
    rw [if_pos (show (world retired).fam.lineage.graphOk [health.relay] = true from rfl)]
    have hd : relayDomain (world retired).fam (world retired).ledger (relay 1) = some home := by decide
    simp only [health] at hd ⊢
    rw [hd]
    simp only [Option.bind_some]
    have hf : (world retired).fam.feedback home (relay 1) = none := by rfl
    rw [hf]
    dsimp only
    rw [if_pos (by decide)]
  · have := (h.reports home (relay 1) _ (by rfl)).1
    exact absurd this (by decide)

end Restore
end Iroha.Isi.Kaigi
