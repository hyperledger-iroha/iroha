import Iroha.Isi.Amx.Types

/-! Coordinator state of the global root, `RegisterAmxDataspaceV1` and `BeginAmxV1`. Sorted vectors
are lists; lookups are by key. The native completion capture (runtime/native_amx_capture.rs) is one
table keyed by transaction; definition selection itself is opaque. -/

namespace Iroha.Isi.Amx

structure Entry where
  begun : Begin
  begunAt : Nat
  begunTime : Nat
  cadence : Nat
  yes : List (Nat × Nat)
  decided : Option (Outcome × Nat × Nat)
  deriving DecidableEq, Repr

/-- A retained completion graph: digest of the immutable opening and the captured closure. -/
structure Capture where
  opening : Nat
  closure : Nat
  deriving DecidableEq, Repr

structure GState where
  dataspaces : List (Nat × Tracker)
  entries : List Entry
  /-- The native capture service is selected. -/
  captured : Bool
  captures : Nat → Option Capture
  /-- The closure a new global obligation would capture, when it can be captured. -/
  closureFor : Option Nat
  /-- The captured closure still executes under the running selection. -/
  closureLive : Nat → Bool
  /-- Two closures select the same execution context. -/
  sameContext : Nat → Nat → Bool
  /-- `sumeragi.block_cadence_ms`. -/
  cadence : Nat
  /-- Ordinary AMX writes of this root, in order. -/
  written : List Record

structure GCtx where
  crypto : Crypto
  genesis : Bool
  height : Nat
  time : Nat
  /-- Digest of an opening: the immutable entry fields and the participants' root identities. -/
  opening : Begin → Nat → Nat → Nat → List (Option (Nat × Bool)) → Nat

def GState.entry (f : GState) (tx : Nat) : Option Entry := f.entries.find? fun e => e.begun.tx == tx
def GState.tracker (f : GState) (d : Nat) : Option Tracker :=
  (f.dataspaces.find? fun x => x.1 == d).map (·.2)

def openingOf (ctx : GCtx) (f : GState) (e : Entry) : Nat :=
  ctx.opening e.begun e.begunAt e.begunTime e.cadence
    (e.begun.participants.map fun d => (f.tracker d).map fun t => (t.inst, t.global))

/-- `guard`/`prepare_completion` for an undecided obligation. -/
def captureOk (ctx : GCtx) (f : GState) (e : Entry) : Bool :=
  !f.captured || (e.begun.participants.all (fun d => (f.tracker d).isSome) &&
    (f.captures e.begun.tx).any fun c => c.opening == openingOf ctx f e && f.closureLive c.closure)

/-! ## Register a participant data space -/

def registerGuards (ctx : GCtx) (w : World GState) (who : AccountId) (d : Nat) (t : Tracker) :
    Guards :=
  [ (ctx.genesis || w.authz.holds who ⟨"CanSetParameters", []⟩, .unauthorized),
    (t.valid ctx.crypto && !t.global && t.previous.isNone, .policy),
    ((w.fam.tracker d).isNone, .alreadyExists),
    (decide (w.fam.dataspaces.length < maxDataspaces), .policy) ]

def newTracker (inst : Nat) (anchor : Epoch) : Tracker := ⟨inst, false, anchor, none⟩

/-- `anchor` is the canonical, bounded decoding of the instruction's anchor bytes. -/
def registerDataspace (ctx : GCtx) (who : AccountId) (d inst : Nat) (anchor : Option Epoch) :
    Prog GState Unit := do
  let w ← view
  require (ctx.genesis || w.authz.holds who ⟨"CanSetParameters", []⟩) .unauthorized
  let a ← expect anchor .malformed
  checkAll (registerGuards ctx w who d (newTracker inst a))
  setFam { w.fam with dataspaces := w.fam.dataspaces ++ [(d, newTracker inst a)] }

theorem registerDataspace_ok {ctx : GCtx} {who : AccountId} {d inst : Nat} {anchor : Option Epoch}
    {w w' : World GState} {u : Unit} :
    (registerDataspace ctx who d inst anchor).run w = .ok (u, w') ↔
      ∃ a, anchor = some a ∧ Passed (registerGuards ctx w who d (newTracker inst a)) ∧
        w' = { w with
          fam := { w.fam with dataspaces := w.fam.dataspaces ++ [(d, newTracker inst a)] } } := by
  simp only [registerDataspace, bind_ok_iff, view_ok_iff, require_ok_iff, expect_ok_iff,
    checkAll_ok, setFam_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨_, rfl⟩, a, _, ⟨h2, rfl⟩, _, _, ⟨h3, rfl⟩, rfl⟩
    exact ⟨a, h2, h3, rfl⟩
  · rintro ⟨a, h2, h3, rfl⟩
    have h1 := (passed_cons.1 h3).1
    exact ⟨w, w, ⟨rfl, rfl⟩, (), w, ⟨h1, rfl⟩, a, w, ⟨h2, rfl⟩, (), w, ⟨h3, rfl⟩, rfl⟩

theorem registerDataspace_within (ctx : GCtx) (who : AccountId) (d inst : Nat)
    (anchor : Option Epoch) : (registerDataspace ctx who d inst anchor).Within Effects.tables :=
  .bind .view fun _ => .bind (.require _ _) fun _ => .bind (.expect _ _) fun _ =>
    .bind (checkAll_within _) fun _ => .setFam rfl _

theorem registerDataspace_authority {ctx : GCtx} {who : AccountId} {d inst : Nat}
    {anchor : Option Epoch} {w w' : World GState}
    (h : (registerDataspace ctx who d inst anchor).run w = .ok ((), w')) :
    ctx.genesis = true ∨ w.authz.holds who ⟨"CanSetParameters", []⟩ = true := by
  obtain ⟨a, _, hg, _⟩ := registerDataspace_ok.1 h
  simp only [registerGuards, passed_cons, Bool.or_eq_true] at hg
  exact hg.1

/-- A participant's committee tracker can be installed once. -/
theorem registerDataspace_once {ctx ctx' : GCtx} {who who' : AccountId} {d inst inst' : Nat}
    {anchor anchor' : Option Epoch} {w w' w₂ : World GState}
    (h : (registerDataspace ctx who d inst anchor).run w = .ok ((), w')) :
    (registerDataspace ctx' who' d inst' anchor').run w' ≠ .ok ((), w₂) := by
  intro h₂
  obtain ⟨a, _, _, rfl⟩ := registerDataspace_ok.1 h
  obtain ⟨b, _, hg, _⟩ := registerDataspace_ok.1 h₂
  simp only [registerGuards, passed_cons, Option.isNone_iff_eq_none] at hg
  have := hg.2.2.1
  simp [GState.tracker] at this

isi "iroha.sumeragi.amx.register_dataspace.v1" where
  rust := ["crates/iroha_core/src/sumeragi/amx/mod.rs::impl Execute for RegisterAmxDataspaceV1",
    "crates/iroha_core/src/sumeragi/amx/mod.rs::fn has_permission",
    "crates/iroha_data_model/src/sumeragi_amx/state.rs::pub fn register_dataspace"]
  model := registerDataspace
  characterization := [registerDataspace_ok]
  effects := [registerDataspace_within]
  authority := [registerDataspace_authority]
  invariant := [registerDataspace_once]

/-! ## Begin -/

/-- `amx_max_time_window_ms`. -/
def timeWindow (cadence : Nat) : Option Nat :=
  if cadence ≠ 0 ∧ (maxWindow + 1) * cadence ≤ u64Max then some ((maxWindow + 1) * cadence) else none

def newEntry (ctx : GCtx) (f : GState) (t : Transaction) : Entry :=
  ⟨t.begun ctx.crypto, ctx.height, ctx.time, f.cadence, [], none⟩

/-- Live obligations sharing a participant tracker with the new one. -/
def cohort (f : GState) (t : Transaction) : List Entry :=
  f.entries.filter fun e => e.decided.isNone &&
    e.begun.participants.any fun d => t.participants.contains d

def beginCaptureOk (ctx : GCtx) (f : GState) (t : Transaction) : Bool :=
  !f.captured || (t.participants.all (fun d => (f.tracker d).isSome) &&
    (f.captures (ctx.crypto.txId t)).isNone &&
    f.closureFor.any fun c => f.closureLive c && (cohort f t).all fun e =>
      captureOk ctx { f with closureLive := fun _ => true } e &&
      (f.captures e.begun.tx).any fun k => f.sameContext k.closure c)

def beginGuards (ctx : GCtx) (f : GState) (t : Transaction) : Guards :=
  [ (t.valid, .malformed),
    (beginCaptureOk ctx f t, .policy),
    ((timeWindow f.cadence).any (fun win => decide (ctx.time < t.expires ∧ t.expires - ctx.time ≤ win)),
      .policy),
    (decide (ctx.height < t.deadline ∧ t.deadline - ctx.height ≤ maxWindow), .policy),
    (t.participants.all (fun d => (f.tracker d).isSome), .notFound),
    ((f.entry (ctx.crypto.txId t)).isNone, .alreadyExists),
    (decide (f.entries.length < maxPending), .policy) ]

def begunState (ctx : GCtx) (f : GState) (t : Transaction) : GState :=
  { f with
    entries := f.entries ++ [newEntry ctx f t]
    written := f.written ++ [.begun (t.begun ctx.crypto)]
    captures := if f.captured then put f.captures (ctx.crypto.txId t)
      (f.closureFor.map fun c => ⟨openingOf ctx f (newEntry ctx f t), c⟩) else f.captures }

def begin (ctx : GCtx) (t : Transaction) : Prog GState Unit := do
  let w ← view
  checkAll (beginGuards ctx w.fam t)
  setFam (begunState ctx w.fam t)

theorem begin_ok {ctx : GCtx} {t : Transaction} {w w' : World GState} {u : Unit} :
    (begin ctx t).run w = .ok (u, w') ↔
      Passed (beginGuards ctx w.fam t) ∧ w' = { w with fam := begunState ctx w.fam t } := by
  isi_ok [begin, checkAll_ok]

theorem begin_within (ctx : GCtx) (t : Transaction) : (begin ctx t).Within Effects.tables :=
  .bind .view fun _ => .bind (checkAll_within _) fun _ => .setFam rfl _

/-- What an admitted begin guarantees. -/
structure Admitted (ctx : GCtx) (f : GState) (t : Transaction) : Prop where
  valid : t.valid = true
  timely : (t.begun ctx.crypto).due ctx.height ctx.time = false
  registered : ∀ d ∈ t.participants, (f.tracker d).isSome = true
  fresh : f.entry (ctx.crypto.txId t) = none
  bounded : f.entries.length < maxPending

theorem begin_admitted {ctx : GCtx} {t : Transaction} {w w' : World GState}
    (h : (begin ctx t).run w = .ok ((), w')) : Admitted ctx w.fam t := by
  obtain ⟨hg, _⟩ := begin_ok.1 h
  simp only [beginGuards, passed_cons, decide_eq_true_eq, Option.isNone_iff_eq_none,
    List.all_eq_true, Option.any_eq_true] at hg
  obtain ⟨h1, _, ⟨win, _, h3, _⟩, ⟨h4, _⟩, h5, h6, h7, _⟩ := hg
  refine ⟨h1, ?_, h5, h6, h7⟩
  simp only [Transaction.begun, Begin.due, Bool.or_eq_false_iff, decide_eq_false_iff_not]
  exact ⟨by omega, by omega⟩

/-- Anybody may open a transaction; it commits nobody. -/
theorem begin_permissionless (ctx : GCtx) (t : Transaction) (w : World GState)
    (h : Passed (beginGuards ctx w.fam t)) : ∃ w', (begin ctx t).run w = .ok ((), w') :=
  ⟨_, begin_ok.2 ⟨h, rfl⟩⟩

/-- A transaction cannot be begun twice while it is tracked. -/
theorem begin_once {ctx ctx' : GCtx} {t : Transaction} {w w' w₂ : World GState}
    (hc : ctx'.crypto = ctx.crypto) (h : (begin ctx t).run w = .ok ((), w')) :
    (begin ctx' t).run w' ≠ .ok ((), w₂) := by
  intro h₂
  have hf := (begin_admitted h₂).fresh
  obtain ⟨_, rfl⟩ := begin_ok.1 h
  rw [hc] at hf
  simp [GState.entry, begunState, List.find?_eq_none] at hf
  exact hf.2 rfl

isi "iroha.sumeragi.amx.begin.v1" where
  rust := ["crates/iroha_core/src/sumeragi/amx/mod.rs::impl Execute for BeginAmxV1",
    "crates/iroha_core/src/sumeragi/amx/captured.rs::pub(super) fn begin_with",
    "crates/iroha_data_model/src/sumeragi_amx/state.rs::pub fn begin",
    "crates/iroha_core/src/runtime/native_amx_capture.rs::fn prepare_begin_checked"]
  model := begin
  characterization := [begin_ok]
  effects := [begin_within]
  authority := [begin_permissionless]
  invariant := [begin_once]

end Iroha.Isi.Amx
