import Iroha.Isi.Kaigi.RelayRegistry

/-! `ReportKaigiRelayHealth`. Only a currently usable registered route admits health reports. -/

namespace Iroha.Isi.Kaigi

structure HealthArgs where
  id : CallId
  relay : AccountId
  status : Nat
  at_ : Nat
  notes : Nat
  notesLength : Nat
  deriving DecidableEq

def feedbackOf (who : AccountId) (r : Record) (a : HealthArgs) : Feedback :=
  ⟨r.id, who, a.status, a.at_, a.notes⟩

def withFeedback (f : State) (d : Nat) (relay : AccountId) (x : Feedback) : State :=
  { f with
    feedback := put f.feedback d (put (f.feedback d) relay (some x))
    deps := replaceDeps f.deps (.feedback d relay) (if (f.feedback d relay).isSome then [relay] else [])
      [relay] }

/-- `store_relay_feedback` in the relay's home domain. -/
def feedbackStorable (ctx : Ctx) (f : State) (d : Nat) (relay : AccountId) (x : Feedback) : Bool :=
  decide (ctx.pure_.feedbackSize relay x ≤ f.metadataLimit) &&
  depsConsistent f (.feedback d relay) (if (f.feedback d relay).isSome then [relay] else []) [relay]

/-- The report against the latest stored feedback: newer reports replace it, an identical one has no
effect, everything else is refused. -/
def reported (ctx : Ctx) (f : State) (l : Ledger) (a : HealthArgs) (x : Feedback) : Option Edit :=
  if f.lineage.graphOk [a.relay] = true then
    (relayDomain f l a.relay).bind fun d =>
      match f.feedback d a.relay with
      | some old =>
        if a.at_ < old.at_ then none
        else if a.at_ = old.at_ then (if x = old then some ⟨none, false, id⟩ else none)
        else if feedbackStorable ctx f d a.relay x = true then
          some ⟨none, false, fun f => withFeedback f d a.relay x⟩ else none
      | none => if feedbackStorable ctx f d a.relay x = true then
          some ⟨none, false, fun f => withFeedback f d a.relay x⟩ else none
  else none

def healthBody (ctx : Ctx) (who : AccountId) (a : HealthArgs) : Body := fun f l r =>
  if sharesFresh f.lineage l who r.host = some true ∧ r.ended = false ∧
      (r.manifest.any fun m => manifestLive ctx f l m && m.hops.any fun h => h.relay == a.relay) = true ∧
      r.createdAt ≤ a.at_ ∧ a.at_ ≤ ctx.now then
    reported ctx f l a (feedbackOf who r a) else none

def reportHealth (ctx : Ctx) (who : AccountId) (a : HealthArgs) : Prog State Unit := do
  require (decide (a.notesLength ≤ 512)) .malformed
  edit ctx a.id who false (healthBody ctx who a)

theorem reportHealth_ok {ctx : Ctx} {who : AccountId} {a : HealthArgs} {w w' : World State} {u : Unit} :
    (reportHealth ctx who a).run w = .ok (u, w') ↔
      a.notesLength ≤ 512 ∧
      ∃ r s e, Edited ctx a.id who false (healthBody ctx who a) w w' r s e := by
  simp only [reportHealth, bind_ok_iff, require_ok_iff, edit_ok, decide_eq_true_eq]
  constructor
  · rintro ⟨_, _, ⟨h1, rfl⟩, h2⟩; exact ⟨h1, h2⟩
  · rintro ⟨h1, h2⟩; exact ⟨(), w, ⟨h1, rfl⟩, h2⟩

theorem reportHealth_within (ctx : Ctx) (who : AccountId) (a : HealthArgs) :
    (reportHealth ctx who a).Within Effects.tables :=
  .bind (.require _ _) fun _ => edit_within ..

theorem healthBody_cases {ctx : Ctx} {who : AccountId} {a : HealthArgs} {f : State} {l : Ledger}
    {r : Record} {e : Edit} (h : healthBody ctx who a f l r = some e) :
    sharesFresh f.lineage l who r.host = some true ∧ r.ended = false ∧
      (∃ m, r.manifest = some m ∧ manifestLive ctx f l m = true ∧ ∃ x ∈ m.hops, x.relay = a.relay) ∧ r.createdAt ≤ a.at_ ∧
      a.at_ ≤ ctx.now ∧ e.record = none ∧ ∃ d, relayDomain f l a.relay = some d ∧
        (e.effect = id ∨ e.effect = fun f => withFeedback f d a.relay (feedbackOf who r a)) := by
  unfold healthBody at h
  split at h
  · rename_i hc
    obtain ⟨h1, h2, h3, h4, h5⟩ := hc
    simp only [Option.any_eq_true, Bool.and_eq_true, List.any_eq_true, beq_iff_eq] at h3
    unfold reported at h
    split at h
    · simp only [Option.bind_eq_some_iff] at h
      obtain ⟨d, hd, h⟩ := h
      have key : e.record = none ∧
          (e.effect = id ∨ e.effect = fun f => withFeedback f d a.relay (feedbackOf who r a)) := by
        split at h
        · split at h
          · cases h
          · split at h
            · split at h
              · cases h; exact ⟨rfl, .inl rfl⟩
              · cases h
            · split at h
              · cases h; exact ⟨rfl, .inr rfl⟩
              · cases h
        · split at h
          · cases h; exact ⟨rfl, .inr rfl⟩
          · cases h
      exact ⟨h1, h2, h3, h4, h5, key.1, d, hd, key.2⟩
    · cases h
  · cases h

/-- Only the host's active lineage reports, about a relay of its active call's manifest, within the
life of the call; the call record itself never changes. -/
theorem reportHealth_authority {ctx : Ctx} {who : AccountId} {a : HealthArgs} {w w' : World State}
    (h : (reportHealth ctx who a).run w = .ok ((), w')) :
    ∃ r, stored ctx w.fam a.id = some r ∧ r.ended = false ∧
      sharesFresh w.fam.lineage w.ledger who r.host = some true ∧ r.createdAt ≤ a.at_ ∧
      a.at_ ≤ ctx.now ∧ (∃ m, r.manifest = some m ∧ manifestLive ctx w.fam w.ledger m = true ∧ ∃ x ∈ m.hops, x.relay = a.relay) ∧
      w'.fam.calls = w.fam.calls := by
  obtain ⟨_, r, s, e, h⟩ := reportHealth_ok.1 h
  obtain ⟨h1, h2, h3, h4, h5, h6, d, _, h7⟩ := healthBody_cases h.action
  refine ⟨r, h.record, h2, h1, h4, h5, h3, ?_⟩
  rcases h.result with ⟨_, rfl⟩ | ⟨_, h0, _⟩
  · rcases h7 with h7 | h7 <;> simp [h7, withFeedback]
  · rw [h6] at h0; cases h0

isi "iroha.instruction.v1::kaigi::ReportKaigiRelayHealth" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kaigi.rs::impl Execute for ReportKaigiRelayHealth",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn check_relay_health_notes",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn store_relay_health",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn store_relay_feedback",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn load_relay_feedback"]
  model := reportHealth
  characterization := [reportHealth_ok]
  effects := [reportHealth_within]
  authority := [reportHealth_authority]

end Iroha.Isi.Kaigi
