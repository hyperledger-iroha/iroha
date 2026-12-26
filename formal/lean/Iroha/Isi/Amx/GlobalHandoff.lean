import Iroha.Isi.Amx.Settle

/-! `RelayGlobalAmxHandoffV1`: the participant's tracker of the coordinator advances one epoch and
keeps every evicted epoch context that an unresolved `Yes` may still need. -/

namespace Iroha.Isi.Amx
variable {A : Type}

/-- The participant after the boundary block. Contexts still needed are appended, then pruned with
the entries the new verified height makes unreachable. -/
def advancedParticipant (p : Participant) (n : Epoch) (height : Nat) : Participant :=
  let kept := match p.tracker.previous with
    | some e => if p.needs e then p.contexts ++ [e] else p.contexts
    | none => p.contexts
  ({ p with tracker := p.tracker.advance n, contexts := kept } : Participant).observe height

def handedOffGlobal (ctx : PCtx A) (f : PState A) (p : Participant) (b : Block) : Option (PState A) :=
  if p.tracker.verify ctx.crypto [] b = true then
    if b.epoch ≠ p.tracker.current.number then
      if p.tracker.replaysBoundary ctx.crypto b then some f else none
    else (p.tracker.next ctx.crypto b).bind fun n =>
      if ctx.graphOk (advancedParticipant p n b.height) = true then
        some { f with participant := some (advancedParticipant p n b.height) }
      else none
  else none

/-- The participant accepts only an exact replay of the installed Global boundary. -/
theorem handedOffGlobal_stale_iff {ctx : PCtx A} {f g : PState A} {p : Participant} {b : Block}
    (old : b.epoch ≠ p.tracker.current.number) :
    handedOffGlobal ctx f p b = some g ↔ p.tracker.verify ctx.crypto [] b = true ∧
      p.tracker.replaysBoundary ctx.crypto b = true ∧ f = g := by
  cases hv : p.tracker.verify ctx.crypto [] b <;> cases hr : p.tracker.replaysBoundary ctx.crypto b <;>
    simp [handedOffGlobal, old, hv, hr]

def globalHandoff (ctx : PCtx A) (d : Nat) (b : Block) : Prog (PState A) Unit := do
  let w ← view
  require (cohortOk ctx w.fam) .policy
  let p ← expect (original ctx w.fam d) .policy
  let f ← expect (handedOffGlobal ctx w.fam p b) .verification
  setFam f

theorem globalHandoff_ok {ctx : PCtx A} {d : Nat} {b : Block} {w w' : World (PState A)} {u : Unit} :
    (globalHandoff ctx d b).run w = .ok (u, w') ↔
      cohortOk ctx w.fam = true ∧ ∃ p f, original ctx w.fam d = some p ∧
        handedOffGlobal ctx w.fam p b = some f ∧ w' = { w with fam := f } := by
  simp only [globalHandoff, bind_ok_iff, view_ok_iff, expect_ok_iff, require_ok_iff, setFam_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨h1, rfl⟩, p, _, ⟨h2, rfl⟩, f, _, ⟨h3, rfl⟩, rfl⟩
    exact ⟨h1, p, f, h2, h3, rfl⟩
  · rintro ⟨h1, p, f, h2, h3, rfl⟩
    exact ⟨w, w, ⟨rfl, rfl⟩, (), w, ⟨h1, rfl⟩, p, w, ⟨h2, rfl⟩, f, w, ⟨h3, rfl⟩, rfl⟩

theorem globalHandoff_within (ctx : PCtx A) (d : Nat) (b : Block) :
    (globalHandoff ctx d b).Within Effects.tables :=
  .bind .view fun _ => .bind (.require _ _) fun _ => .bind (.expect _ _) fun _ =>
    .bind (.expect _ _) fun _ => .setFam rfl _

/-- Effective handoffs are contiguous and certified by the current coordinator committee. -/
theorem handedOffGlobal_cases {ctx : PCtx A} {f g : PState A} {p : Participant} {b : Block}
    (h : handedOffGlobal ctx f p b = some g) : g = f ∨
    ∃ n, p.tracker.verify ctx.crypto [] b = true ∧ b.height = p.tracker.current.last ∧
      n.number = p.tracker.current.number + 1 ∧
      g = { f with participant := some (advancedParticipant p n b.height) } := by
  unfold handedOffGlobal at h
  split at h
  · rename_i hv
    split at h
    · split at h
      · cases h; exact .inl rfl
      · cases h
    · simp only [Option.bind_eq_some_iff] at h
      obtain ⟨n, hn, h⟩ := h
      split at h
      · cases h
        unfold Tracker.next at hn
        simp only [Option.bind_eq_some_iff] at hn
        obtain ⟨m, _, hm⟩ := hn
        split at hm
        · rename_i hc
          simp only [Option.some.injEq] at hm
          subst hm
          exact .inr ⟨m, hv, hc.1, hc.2.1, rfl⟩
        · cases hm
      · cases h
  · cases h

/-- Observation preserves unresolved Yes entries and logical history. Native publication
reclaims closed escrow rows whose prepared entries are no longer present. -/
theorem observe_keeps (p : Participant) (h : Nat) :
    (p.observe h).escrows = p.escrows ∧ (p.observe h).custody = p.custody ∧
    (p.observe h).dataspace = p.dataspace ∧ (p.observe h).parent = p.parent ∧
    (p.observe h).tracker = p.tracker ∧
    (∀ e ∈ (p.observe h).prepared, e ∈ p.prepared) ∧
    (∀ e ∈ p.prepared, e.open = true → e ∈ (p.observe h).prepared) := by
  refine ⟨rfl, rfl, rfl, rfl, rfl, fun e he => ?_, fun e he ho => ?_⟩
  · simp only [Participant.observe, List.mem_filter] at he; exact he.1
  · simp only [Participant.observe, List.mem_filter, ho, Bool.or_true, and_true]; exact he

/-- A handoff neither moves value nor closes an obligation: every open `Yes` survives. -/
theorem globalHandoff_keeps {ctx : PCtx A} {d : Nat} {b : Block} {w w' : World (PState A)}
    (h : (globalHandoff ctx d b).run w = .ok ((), w')) :
    w'.ledger = w.ledger ∧ ∃ p q, original ctx w.fam d = some p ∧ w'.fam.participant = some q ∧
      q.escrows = p.escrows ∧ ∀ e ∈ p.prepared, e.open = true → e ∈ q.prepared := by
  obtain ⟨_, p, f, hp, hf, rfl⟩ := globalHandoff_ok.1 h
  refine ⟨rfl, p, ?_⟩
  have hpart : w.fam.participant = some p := by
    unfold original at hp
    exact (Option.filter_eq_some_iff.1 hp).1
  rcases handedOffGlobal_cases hf with rfl | ⟨n, _, _, _, rfl⟩
  · exact ⟨p, hp, hpart, rfl, fun e he _ => he⟩
  · refine ⟨_, hp, rfl, ?_, fun e he ho => ?_⟩
    · exact (observe_keeps _ _).1
    · exact (observe_keeps _ _).2.2.2.2.2.2 e he ho

theorem globalHandoff_permissionless (ctx : PCtx A) (d : Nat) (b : Block) (w : World (PState A))
    {p : Participant} {f : PState A} (hc : cohortOk ctx w.fam = true)
    (hp : original ctx w.fam d = some p) (hf : handedOffGlobal ctx w.fam p b = some f) :
    ∃ w', (globalHandoff ctx d b).run w = .ok ((), w') :=
  ⟨_, globalHandoff_ok.2 ⟨hc, p, f, hp, hf, rfl⟩⟩

isi "iroha.sumeragi.amx.relay_global_handoff.v1" where
  rust := ["crates/iroha_core/src/sumeragi/amx/native.rs::impl Execute for RelayGlobalAmxHandoffV1",
    "crates/iroha_data_model/src/sumeragi_amx/tracker.rs::pub fn verify_handoff",
    "crates/iroha_core/src/runtime/native_amx_capture.rs::fn guard_participant_cohort_checked"]
  model := globalHandoff
  characterization := [globalHandoff_ok]
  effects := [globalHandoff_within]
  authority := [globalHandoff_permissionless]
  invariant := [globalHandoff_keeps]

end Iroha.Isi.Amx
