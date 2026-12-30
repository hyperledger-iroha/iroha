import Iroha.Isi.Nexus.EndorsementSubmit

/-! Records and committees are permanent, and the per-domain index lists exactly the recorded
bodies, in every reachable state. `env` is the rest of the node (heights, keys, domains and
configuration); `Register<Domain>` uses `submit`. -/

namespace Iroha.Isi.Nexus.Endorsement

structure Env (w w' : W) : Prop where
  committees : w'.fam.committees = w.fam.committees
  records : w'.fam.records = w.fam.records
  byDomain : w'.fam.byDomain = w.fam.byDomain

inductive Step (C : Crypto) (w w' : W) : Prop
  | register (a c) (h : (Register.exec a c).run w = .ok ((), w'))
  | policy (a d p) (h : (SetPolicy.exec a d p).run w = .ok ((), w'))
  | submit (d e) (h : (submit C d e).run w = .ok ((), w'))
  | env (h : Env w w')

inductive Reachable (C : Crypto) (start : W) : W → Prop
  | start : Reachable C start start
  | step {w w'} : Reachable C start w → Step C w w' → Reachable C start w'

structure Indexed (C : Crypto) (s : State) : Prop where
  key : ∀ h e n, s.records.get h = some (e, n) → h = C.bodyHash e.body
  listed : ∀ h e n, s.records.get h = some (e, n) →
    h ∈ (s.byDomain.get e.body.domain).getD []
  distinct : ∀ d, ((s.byDomain.get d).getD []).Nodup
  recorded : ∀ d h, h ∈ (s.byDomain.get d).getD [] →
    ∃ e n, s.records.get h = some (e, n) ∧ e.body.domain = d

theorem persist_index (C : Crypto) (s : State) (d : Nat) (e : Endorsement) (k : Nat) :
    ((s.persist C d e).byDomain.get k).getD [] =
      if d = k ∧ C.bodyHash e.body ∉ (s.byDomain.get k).getD [] then
        (s.byDomain.get k).getD [] ++ [C.bodyHash e.body]
      else (s.byDomain.get k).getD [] := by
  unfold State.persist
  by_cases hk : d = k
  · subst hk
    by_cases hm : C.bodyHash e.body ∈ (s.byDomain.get d).getD []
    · simp [hm]
    · simp [hm]
  · by_cases hm : C.bodyHash e.body ∈ (s.byDomain.get d).getD []
    · simp [hm, hk]
    · simp [hm, hk]

theorem persist_indexed {C : Crypto} {s : State} {d : Nat} {e : Endorsement} (hi : Indexed C s)
    (hd : e.body.domain = d) (hf : s.records.get (C.bodyHash e.body) = none) :
    Indexed C (s.persist C d e) := by
  have hrec : ∀ k, (s.persist C d e).records.get k =
      if C.bodyHash e.body = k then some (e, s.height) else s.records.get k := by
    intro k; simp [State.persist]
  have hfresh : ∀ k, C.bodyHash e.body ∉ (s.byDomain.get k).getD [] := by
    intro k hm
    obtain ⟨x, n, hx, _⟩ := hi.recorded k _ hm
    rw [hf] at hx; cases hx
  have hix : ∀ k, ((s.persist C d e).byDomain.get k).getD [] =
      if d = k then (s.byDomain.get k).getD [] ++ [C.bodyHash e.body]
      else (s.byDomain.get k).getD [] := by
    intro k; rw [persist_index]; simp [hfresh k]
  refine ⟨?_, ?_, ?_, ?_⟩
  · intro h x n hx
    rw [hrec] at hx
    split at hx
    · cases hx; symm; assumption
    · exact hi.key h x n hx
  · intro h x n hx
    rw [hrec] at hx
    rw [hix]
    split at hx
    · rename_i hh
      cases hx
      simp [hd, ← hh]
    · have := hi.listed h x n hx
      split <;> simp [this]
  · intro k
    rw [hix]
    split
    · rw [List.nodup_append]
      refine ⟨hi.distinct k, List.nodup_cons.2 ⟨by simp, List.nodup_nil⟩, ?_⟩
      intro a ha b hb he
      rw [List.mem_singleton.1 hb] at he
      exact hfresh k (he ▸ ha)
    · exact hi.distinct k
  · intro k h hm
    rw [hix] at hm
    rw [hrec]
    have old : h ∈ (s.byDomain.get k).getD [] → ∃ x n,
        (if C.bodyHash e.body = h then some (e, s.height) else s.records.get h) = some (x, n) ∧
        x.body.domain = k := by
      intro hm
      obtain ⟨x, n, hx, hk⟩ := hi.recorded k h hm
      have : C.bodyHash e.body ≠ h := fun he => by rw [he, hx] at hf; cases hf
      exact ⟨x, n, by simp [this, hx], hk⟩
    split at hm
    · rename_i hk
      rcases List.mem_append.1 hm with hm | hm
      · exact old hm
      · rw [List.mem_singleton.1 hm]
        exact ⟨e, s.height, by simp, hd.trans hk⟩
    · exact old hm

/-- Nothing recorded is ever changed or removed. -/
structure Keeps (w w' : W) : Prop where
  records : ∀ h r, w.fam.records.get h = some r → w'.fam.records.get h = some r
  committees : ∀ c r, w.fam.committees.get c = some r → w'.fam.committees.get c = some r

theorem Step.keeps {C : Crypto} {w w' : W} (hi : Indexed C w.fam) (h : Step C w w') :
    Indexed C w'.fam ∧ Keeps w w' := by
  cases h with
  | register a c h =>
    have hf := (Register.sound h).1
    obtain ⟨_, rfl⟩ := (Register.ok_iff ..).1 h
    refine ⟨⟨hi.key, hi.listed, hi.distinct, hi.recorded⟩, fun _ _ h => h, fun k r hk => ?_⟩
    have hne : c.id ≠ k := fun e => by rw [e, hk] at hf; cases hf
    simp [Register.after, hne, hk]
  | policy a d p h =>
    obtain ⟨_, rfl⟩ := (SetPolicy.ok_iff ..).1 h
    exact ⟨⟨hi.key, hi.listed, hi.distinct, hi.recorded⟩, fun _ _ h => h, fun _ _ h => h⟩
  | submit d e h =>
    obtain ⟨hid, p, _, (⟨_, ⟨c, ha⟩, rfl⟩ | ⟨_, rfl⟩)⟩ := submit_ok.1 h
    · have hd : e.body.domain = d := by simpa using hid.nth 0 rfl
      have hf : w.fam.records.get (C.bodyHash e.body) = none := by
        simpa using ha.quorum.nth 1 rfl
      refine ⟨persist_indexed hi hd hf, fun k r hk => ?_, fun _ _ h => h⟩
      have hne : C.bodyHash e.body ≠ k := fun x => by rw [x, hk] at hf; cases hf
      simp [State.persist, hne, hk]
    · exact ⟨hi, fun _ _ h => h, fun _ _ h => h⟩
  | env h =>
    refine ⟨⟨?_, ?_, ?_, ?_⟩, ?_, ?_⟩
    · rw [h.records]; exact hi.key
    · rw [h.records, h.byDomain]; exact hi.listed
    · rw [h.byDomain]; exact hi.distinct
    · rw [h.records, h.byDomain]; exact hi.recorded
    · rw [h.records]; exact fun _ _ h => h
    · rw [h.committees]; exact fun _ _ h => h

theorem Reachable.keeps {C : Crypto} {s w : W} (hi : Indexed C s.fam) (h : Reachable C s w) :
    Indexed C w.fam ∧ Keeps s w := by
  induction h with
  | start => exact ⟨hi, fun _ _ h => h, fun _ _ h => h⟩
  | step _ hs ih =>
    obtain ⟨hi', hk⟩ := ih
    obtain ⟨hi'', hk'⟩ := hs.keeps hi'
    exact ⟨hi'', fun h r e => hk'.records h r (hk.records h r e),
      fun c r e => hk'.committees c r (hk.committees c r e)⟩

theorem Register.keeps {C a c} {w w' : W} (hi : Indexed C w.fam)
    (h : (Register.exec a c).run w = .ok ((), w')) : Indexed C w'.fam ∧ Keeps w w' :=
  Step.keeps hi (.register a c h)

theorem SetPolicy.keeps {C a d p} {w w' : W} (hi : Indexed C w.fam)
    (h : (SetPolicy.exec a d p).run w = .ok ((), w')) : Indexed C w'.fam ∧ Keeps w w' :=
  Step.keeps hi (.policy a d p h)

theorem Submit.keeps {C a e} {w w' : W} (hi : Indexed C w.fam)
    (h : (Submit.exec C a e).run w = .ok ((), w')) : Indexed C w'.fam ∧ Keeps w w' :=
  Step.keeps hi (.submit _ e h)

isi "nexus::RegisterDomainCommittee" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for endorsement::RegisterDomainCommittee", "crates/iroha_data_model/src/nexus/endorsement.rs::pub fn is_valid(&self) -> bool", "crates/iroha_data_model/src/consensus.rs::pub fn is_live_at("]
  model := Register.exec
  characterization := [Register.ok_iff]
  effects := [Register.within]
  authority := [Register.authority]
  invariant := [Register.keeps]
  property := [Register.sound]

isi "nexus::SetDomainEndorsementPolicy" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for endorsement::SetDomainEndorsementPolicy"]
  model := SetPolicy.exec
  characterization := [SetPolicy.ok_iff]
  effects := [SetPolicy.within]
  authority := [SetPolicy.authority]
  invariant := [SetPolicy.keeps]
  property := [SetPolicy.sound]

isi "nexus::SubmitDomainEndorsement" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for endorsement::SubmitDomainEndorsement", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn verify_domain_endorsement_payload(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn count_endorsement_approvals(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_endorsement_scope(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn persist_endorsement_record("]
  model := Submit.exec
  characterization := [Submit.ok_iff]
  effects := [Submit.within]
  authority := [Submit.permissionless]
  invariant := [Submit.quorum, Submit.no_replay, Submit.keeps]
  property := [Submit.front_run_counterexample]

end Iroha.Isi.Nexus.Endorsement
