import Iroha.Isi.Amx.Global

/-! Decisions of the coordinator: `ExpireAmxV1`, `RelayAmxPreparedV1` and `RelayAmxHandoffV1`, and
the end-of-block deadline step. -/

namespace Iroha.Isi.Amx

/-- Record one decision of an undecided entry. -/
def decide' (f : GState) (tx : Nat) (o : Outcome) (height time : Nat) (yes : List (Nat × Nat)) :
    GState :=
  { f with
    entries := f.entries.map fun e => if e.begun.tx = tx then
      { e with yes := yes, decided := some (o, height, time) } else e
    written := f.written ++ [.decision ⟨tx, o⟩]
    captures := if f.captured then put f.captures tx none else f.captures }

def recordYes (f : GState) (tx : Nat) (yes : List (Nat × Nat)) : GState :=
  { f with entries := f.entries.map fun e => if e.begun.tx = tx then { e with yes := yes } else e }

/-! ## Expiry of one obligation -/

def expireGuards (ctx : GCtx) (f : GState) (e : Entry) : Guards :=
  [ (captureOk ctx f e, .policy),
    (e.decided.isNone, .policy),
    (e.begun.due ctx.height ctx.time, .policy) ]

def expire (ctx : GCtx) (tx : Nat) : Prog GState Unit := do
  let w ← view
  let e ← expect (w.fam.entry tx) .notFound
  checkAll (expireGuards ctx w.fam e)
  setFam (decide' w.fam tx .abort ctx.height ctx.time e.yes)

theorem expire_ok {ctx : GCtx} {tx : Nat} {w w' : World GState} {u : Unit} :
    (expire ctx tx).run w = .ok (u, w') ↔
      ∃ e, w.fam.entry tx = some e ∧ Passed (expireGuards ctx w.fam e) ∧
        w' = { w with fam := decide' w.fam tx .abort ctx.height ctx.time e.yes } := by
  simp only [expire, bind_ok_iff, view_ok_iff, expect_ok_iff, checkAll_ok, setFam_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, e, _, ⟨h, rfl⟩, _, _, ⟨hg, rfl⟩, rfl⟩
    exact ⟨e, h, hg, rfl⟩
  · rintro ⟨e, h, hg, rfl⟩
    exact ⟨w, w, ⟨rfl, rfl⟩, e, w, ⟨h, rfl⟩, (), w, ⟨hg, rfl⟩, rfl⟩

theorem expire_within (ctx : GCtx) (tx : Nat) : (expire ctx tx).Within Effects.tables :=
  .bind .view fun _ => .bind (.expect _ _) fun _ => .bind (checkAll_within _) fun _ => .setFam rfl _

/-- Only an undecided obligation that is due can be expired, and only to `Abort`. -/
theorem expire_due {ctx : GCtx} {tx : Nat} {w w' : World GState}
    (h : (expire ctx tx).run w = .ok ((), w')) :
    ∃ e, w.fam.entry tx = some e ∧ e.decided = none ∧ e.begun.due ctx.height ctx.time = true ∧
      w'.fam.written = w.fam.written ++ [.decision ⟨tx, .abort⟩] := by
  obtain ⟨e, he, hg, rfl⟩ := expire_ok.1 h
  simp only [expireGuards, passed_cons, Option.isNone_iff_eq_none] at hg
  exact ⟨e, he, hg.2.1, hg.2.2.1, rfl⟩

theorem expire_permissionless (ctx : GCtx) (tx : Nat) (w : World GState) {e : Entry}
    (he : w.fam.entry tx = some e) (hg : Passed (expireGuards ctx w.fam e)) :
    ∃ w', (expire ctx tx).run w = .ok ((), w') :=
  ⟨_, expire_ok.2 ⟨e, he, hg, rfl⟩⟩

isi "iroha.sumeragi.amx.expire.v1" where
  rust := ["crates/iroha_core/src/sumeragi/amx/mod.rs::impl Execute for ExpireAmxV1",
    "crates/iroha_core/src/sumeragi/amx/captured.rs::pub(super) fn expire_with",
    "crates/iroha_data_model/src/sumeragi_amx/state.rs::pub fn expire_one"]
  model := expire
  characterization := [expire_ok]
  effects := [expire_within]
  authority := [expire_permissionless]
  invariant := [expire_due]

/-! ## Votes -/

def withVote (e : Entry) (d h : Nat) : List (Nat × Nat) := e.yes ++ [(d, h)]

/-- The effect of a verified, not yet counted vote. -/
def counted (ctx : GCtx) (f : GState) (e : Entry) (p : Prepared) : GState :=
  match p.vote with
  | none => decide' f p.tx .abort ctx.height ctx.time e.yes
  | some h =>
    if (withVote e p.participant h).length < e.begun.participants.length ∨
        e.begun.due ctx.height ctx.time = true then recordYes f p.tx (withVote e p.participant h)
    else decide' f p.tx .commit ctx.height ctx.time (withVote e p.participant h)

def voteGuards (ctx : GCtx) (f : GState) (e : Entry) (x : RecordProof) (p : Prepared) : Guards :=
  [ (captureOk ctx f e, .policy),
    (e.begun.participants.contains p.participant, .policy),
    (e.yes.any (fun y => y.1 == p.participant) ||
      (f.tracker p.participant).any (fun t => t.verifyRecord ctx.crypto [] x), .verification) ]

/-- Proofs for unknown or decided transactions, and repeated votes, have no effect. -/
def relay (ctx : GCtx) (x : RecordProof) : Prog GState Unit := do
  let w ← view
  match (w.fam.entry x.record.tx).filter (fun e => e.decided.isNone) with
  | none => pure ()
  | some e =>
    match x.record with
    | .prepared p =>
      checkAll (voteGuards ctx w.fam e x p)
      if e.yes.any (fun y => y.1 == p.participant) then pure ()
      else setFam (counted ctx w.fam e p)
    | _ => fail .malformed

/-- The open entry a relay addresses. -/
def openEntry (f : GState) (tx : Nat) : Option Entry := (f.entry tx).filter fun e => e.decided.isNone

theorem relay_ok {ctx : GCtx} {x : RecordProof} {w w' : World GState} {u : Unit} :
    (relay ctx x).run w = .ok (u, w') ↔
      (openEntry w.fam x.record.tx = none ∧ w' = w) ∨
      ∃ e p, openEntry w.fam x.record.tx = some e ∧ x.record = .prepared p ∧
        Passed (voteGuards ctx w.fam e x p) ∧
        ((e.yes.any (fun y => y.1 == p.participant) = true ∧ w' = w) ∨
         (e.yes.any (fun y => y.1 == p.participant) = false ∧
            w' = { w with fam := counted ctx w.fam e p })) := by
  unfold relay
  rw [bind_ok_iff]
  simp only [view_ok_iff]
  change (∃ a m, (a = w ∧ m = w) ∧ _) ↔ _
  constructor
  · rintro ⟨w0, m0, ⟨e1, e2⟩, h⟩
    rw [e1, e2] at h
    cases he : openEntry w.fam x.record.tx with
    | none =>
      simp only [openEntry] at he
      rw [he] at h
      exact .inl ⟨rfl, (pure_ok_iff.1 h).2⟩
    | some e =>
      simp only [openEntry] at he
      rw [he] at h
      cases hr : x.record with
      | prepared p =>
        rw [hr] at h
        obtain ⟨_, _, a1, r1⟩ := bind_ok_iff.1 h
        obtain ⟨hg, rfl⟩ := checkAll_ok.1 a1
        refine .inr ⟨e, p, rfl, rfl, hg, ?_⟩
        rcases ite_ok_iff.1 r1 with ⟨hy, hp⟩ | ⟨hy, hp⟩
        · exact .inl ⟨hy, (pure_ok_iff.1 hp).2⟩
        · exact .inr ⟨Bool.eq_false_iff.2 hy, setFam_ok_iff.1 hp⟩
      | begun b => rw [hr] at h; exact (fail_ok_iff.1 h).elim
      | decision d => rw [hr] at h; exact (fail_ok_iff.1 h).elim
  · rintro (⟨he, rfl⟩ | ⟨e, p, he, hr, hg, hc⟩)
    · simp only [openEntry] at he
      exact ⟨w', w', ⟨rfl, rfl⟩, by rw [he]; exact pure_ok_iff.2 ⟨rfl, rfl⟩⟩
    · simp only [openEntry] at he
      refine ⟨w, w, ⟨rfl, rfl⟩, ?_⟩
      rw [he, hr]
      refine bind_ok_iff.2 ⟨(), w, checkAll_ok.2 ⟨hg, rfl⟩, ite_ok_iff.2 ?_⟩
      rcases hc with ⟨hy, rfl⟩ | ⟨hy, rfl⟩
      · exact .inl ⟨hy, pure_ok_iff.2 ⟨rfl, rfl⟩⟩
      · exact .inr ⟨by simp [hy], setFam_ok_iff.2 rfl⟩

theorem relay_within (ctx : GCtx) (x : RecordProof) : (relay ctx x).Within Effects.tables := by
  unfold relay
  refine .bind .view fun w => ?_
  split
  · exact .pure _
  · split
    · refine .bind (checkAll_within _) fun _ => ?_
      split
      · exact .pure _
      · exact .setFam rfl _
    · exact .fail _

/-- Every effective vote carries its participant's own certified `Prepared` record. -/
theorem relay_authority {ctx : GCtx} {x : RecordProof} {w w' : World GState}
    (h : (relay ctx x).run w = .ok ((), w')) : w' = w ∨
    ∃ e p t, openEntry w.fam x.record.tx = some e ∧ x.record = .prepared p ∧
      p.participant ∈ e.begun.participants ∧ w.fam.tracker p.participant = some t ∧
      t.verifyRecord ctx.crypto [] x = true ∧ w' = { w with fam := counted ctx w.fam e p } := by
  rcases relay_ok.1 h with ⟨_, h⟩ | ⟨e, p, he, hr, hg, ⟨_, h⟩ | ⟨hy, h⟩⟩
  · exact .inl h
  · exact .inl h
  · simp only [voteGuards, passed_cons, hy, Bool.false_or, Option.any_eq_true,
      List.contains_iff_mem] at hg
    obtain ⟨_, hm, ⟨t, ht, hv⟩, _⟩ := hg
    exact .inr ⟨e, p, t, he, hr, hm, ht, hv, h⟩

isi "iroha.sumeragi.amx.relay_prepared.v1" where
  rust := ["crates/iroha_core/src/sumeragi/amx/mod.rs::impl Execute for RelayAmxPreparedV1",
    "crates/iroha_core/src/sumeragi/amx/mod.rs::pub(crate) fn execute_relay_prepared_original",
    "crates/iroha_core/src/sumeragi/amx/captured.rs::pub(super) fn relay_with",
    "crates/iroha_data_model/src/sumeragi_amx/state.rs::pub fn relay_prepared"]
  model := relay
  characterization := [relay_ok]
  effects := [relay_within]
  authority := [relay_authority]

/-! ## Tracker handoff -/

/-- A verified boundary of the current epoch advances the tracker; a stale one changes nothing. -/
def handedOff (ctx : GCtx) (f : GState) (d : Nat) (t : Tracker) (b : Block) : Option GState :=
  if t.verify ctx.crypto [] b = true then
    if b.epoch ≠ t.current.number then
      if t.replaysBoundary ctx.crypto b then some f else none
    else (t.next ctx.crypto b).map fun n =>
      { f with dataspaces := f.dataspaces.map fun x => if x.1 = d then (d, t.advance n) else x }
  else none

/-- A stale participant certificate succeeds precisely for the original boundary replay. -/
theorem handedOff_stale_iff {ctx : GCtx} {f g : GState} {d : Nat} {t : Tracker} {b : Block}
    (old : b.epoch ≠ t.current.number) :
    handedOff ctx f d t b = some g ↔
      t.verify ctx.crypto [] b = true ∧ t.replaysBoundary ctx.crypto b = true ∧ f = g := by
  cases hv : t.verify ctx.crypto [] b <;> cases hr : t.replaysBoundary ctx.crypto b <;>
    simp [handedOff, old, hv, hr]

def handoffGuards (ctx : GCtx) (f : GState) (d : Nat) : Guards :=
  [(!f.captured || (f.entries.filter fun e => e.decided.isNone &&
    e.begun.participants.contains d).all (captureOk ctx f), .policy)]

def handoff (ctx : GCtx) (d : Nat) (b : Block) : Prog GState Unit := do
  let w ← view
  checkAll (handoffGuards ctx w.fam d)
  let t ← expect (w.fam.tracker d) .notFound
  let f ← expect (handedOff ctx w.fam d t b) .verification
  setFam f

theorem handoff_ok {ctx : GCtx} {d : Nat} {b : Block} {w w' : World GState} {u : Unit} :
    (handoff ctx d b).run w = .ok (u, w') ↔
      Passed (handoffGuards ctx w.fam d) ∧ ∃ t f, w.fam.tracker d = some t ∧
        handedOff ctx w.fam d t b = some f ∧ w' = { w with fam := f } := by
  simp only [handoff, bind_ok_iff, view_ok_iff, expect_ok_iff, checkAll_ok, setFam_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨hg, rfl⟩, t, _, ⟨ht, rfl⟩, f, _, ⟨hf, rfl⟩, rfl⟩
    exact ⟨hg, t, f, ht, hf, rfl⟩
  · rintro ⟨hg, t, f, ht, hf, rfl⟩
    exact ⟨w, w, ⟨rfl, rfl⟩, (), w, ⟨hg, rfl⟩, t, w, ⟨ht, rfl⟩, f, w, ⟨hf, rfl⟩, rfl⟩

theorem handoff_within (ctx : GCtx) (d : Nat) (b : Block) :
    (handoff ctx d b).Within Effects.tables :=
  .bind .view fun _ => .bind (checkAll_within _) fun _ => .bind (.expect _ _) fun _ =>
    .bind (.expect _ _) fun _ => .setFam rfl _

/-- A tracker moves by exactly one epoch, on a certificate of its own current committee. -/
theorem handoff_contiguous {ctx : GCtx} {d : Nat} {b : Block} {w w' : World GState}
    (h : (handoff ctx d b).run w = .ok ((), w')) : w' = w ∨
    ∃ (t : Tracker) (n : Epoch), w.fam.tracker d = some t ∧ t.verify ctx.crypto [] b = true ∧ b.height = t.current.last ∧
      n.number = t.current.number + 1 ∧ n.first = t.current.last + 1 ∧
      w'.fam.entries = w.fam.entries ∧ w'.fam.written = w.fam.written := by
  obtain ⟨_, t, f, ht, hf, rfl⟩ := handoff_ok.1 h
  unfold handedOff at hf
  split at hf
  · rename_i hv
    split at hf
    · split at hf
      · cases hf; exact .inl rfl
      · cases hf
    · simp only [Option.map_eq_some_iff] at hf
      obtain ⟨n, hn, rfl⟩ := hf
      unfold Tracker.next at hn
      simp only [Option.bind_eq_some_iff] at hn
      obtain ⟨m, _, hm⟩ := hn
      split at hm
      · rename_i hc
        simp only [Option.some.injEq] at hm
        subst hm
        exact .inr ⟨t, m, ht, hv, hc.1, hc.2.1, hc.2.2.1, rfl, rfl⟩
      · cases hm
  · cases hf

theorem handoff_permissionless (ctx : GCtx) (d : Nat) (b : Block) (w : World GState) {t : Tracker}
    {f : GState} (hg : Passed (handoffGuards ctx w.fam d)) (ht : w.fam.tracker d = some t)
    (hf : handedOff ctx w.fam d t b = some f) : ∃ w', (handoff ctx d b).run w = .ok ((), w') :=
  ⟨_, handoff_ok.2 ⟨hg, t, f, ht, hf, rfl⟩⟩

isi "iroha.sumeragi.amx.relay_handoff.v1" where
  rust := ["crates/iroha_core/src/sumeragi/amx/mod.rs::impl Execute for RelayAmxHandoffV1",
    "crates/iroha_data_model/src/sumeragi_amx/tracker.rs::pub fn verify_handoff",
    "crates/iroha_data_model/src/sumeragi_amx/tracker.rs::pub(super) fn apply_handoff_retaining_evicted",
    "crates/iroha_core/src/runtime/native_amx_capture.rs::fn guard_global_handoff_checked"]
  model := handoff
  characterization := [handoff_ok]
  effects := [handoff_within]
  authority := [handoff_permissionless]
  invariant := [handoff_contiguous]

/-! ## The end-of-block deadline step (not an instruction) -/

/-- `SumeragiAmxState::expire`: undecided due entries abort, and every due entry leaves. -/
def closeBlock (f : GState) (height time : Nat) : GState :=
  let due := f.entries.filter fun e => e.begun.due height time && e.decided.isNone
  { f with
    entries := f.entries.filter fun e => !e.begun.due height time
    written := f.written ++ due.map fun e => .decision ⟨e.begun.tx, .abort⟩
    captures := if f.captured then fun tx =>
      if due.any (fun e => e.begun.tx == tx) then none else f.captures tx else f.captures }

end Iroha.Isi.Amx
