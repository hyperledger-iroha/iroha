import Sumeragi.Signer

/-! Per-key, per-height projection of Core::sign_timeout, up to timeout_insert.
The safety record is present. Inputs describe the current view and the live high
PrepareQC and the load attestation at selection (after any advance_to). The
signing and recipient outcomes are independent. Persist denotes emission of a
record snapshot to the driver. The load is the bitmap's bytes; the cfg-gated
MLA7 sampling is a mutation and outside this projection. -/
namespace Sumeragi.DriverTimeoutReservation

abbrev View := Fin (2^64)

/-- Keep the entire carried PrepareQC, including the difference between a prior
reservation carrying no QC and the absence of any prior reservation, and the
signed load attestation (§2.1). -/
structure Reservation (α : Type) where
  view : View
  carried : Option α
  load : List UInt8
  deriving DecidableEq, Repr

structure State (α : Type) where
  record : Option (Reservation α)
  fence : Option View
  mine : Option View

def Aligned (s : State α) := s.fence = s.record.map Reservation.view

structure Input (α : Type) where
  current : View
  wanted : View
  liveQC : Option α
  liveLoad : List UInt8
  signer : Bool
  succeeds : Bool
  recipients : Bool

private inductive Comparison where | less | equal | unequal | greater
private def Comparison.eval : Comparison → View → View → Bool
  | .less, x, y => decide (x < y)
  | .equal, x, y => x == y
  | .unequal, x, y => x != y
  | .greater, x, y => decide (x > y)
private def Comparison.rust : Comparison → String
  | .less => "<"
  | .equal => "=="
  | .unequal => "!="
  | .greater => ">"

private def beforeCurrent := Comparison.less
private def sameReservation := Comparison.equal
private def missingMine := Comparison.unequal
private def aboveFence := Comparison.greater
private def atFence := Comparison.equal

def reserved (s : State α) (w : View) :=
  s.record.filter (fun t => sameReservation.eval t.view w)

def retry (s : State α) (w : View) :=
  (reserved s w).isSome && s.mine.all (fun t => missingMine.eval t w)

def permitted (s : State α) (i : Input α) : Bool :=
  i.signer && !(beforeCurrent.eval i.wanted i.current ||
    s.fence.any (fun t => aboveFence.eval t i.wanted || (atFence.eval t i.wanted && !retry s i.wanted)))

private inductive Choice where | retainedFirst | liveFirst
private def Choice.eval (source : Choice) (old : Option (Reservation α)) (live : Option α)
    (liveLoad : List UInt8) : Option α × List UInt8 :=
  match source, old with
  | .retainedFirst, some r => (r.carried, r.load)
  | _, _ => (live, liveLoad)
private def Choice.rust : Choice → String
  | .retainedFirst => "reserved.map_or_else(|| (self.high_pqc.clone(), self.current_load()), |t| {
      let load = if cfg!(sumeragi_mutation = \"MLA6\") { self.current_load() } else { t.load };
      (t.high_pqc, load) },)"
  | .liveFirst => "(self.high_pqc.clone(), self.current_load())"
private def source := Choice.retainedFirst

def chosen (s : State α) (i : Input α) : Reservation α :=
  let (carried, load) := source.eval (reserved s i.wanted) i.liveQC i.liveLoad
  ⟨i.wanted, carried, load⟩

inductive Output (α : Type) where
  | persist (r : Reservation α)
  | sign (r : Reservation α)
  | broadcast (r : Reservation α)
  deriving DecidableEq, Repr

private inductive Stage where | persist | sign | broadcast

private def stages := [Stage.persist, .sign, .broadcast]

private def Stage.observe (r : Reservation α) (signed recipients : Bool) : Stage → List (Output α)
  | .persist => [.persist r]
  | .sign => [.sign r]
  | .broadcast => if signed && recipients then [.broadcast r] else []

private def Stage.rust : Stage → String
  | .persist => "self.persist();"
  | .sign => "let Some(timeout) = self.build_timeout(me, w, carried, load) else { return; };
      self.mine.timeout = Some(timeout.clone());"
  | .broadcast => "let to = self.members_except_me();
      self.broadcast(to, WireMessage::Timeout(Box::new(timeout.clone())));"

def emissions (r : Reservation α) (signed recipients : Bool) : List (Output α) :=
  stages.flatMap (Stage.observe r signed recipients)

def attempt (s : State α) (i : Input α) : State α × List (Output α) :=
  if permitted s i then
    let r := chosen s i
    (⟨some r, some i.wanted, if i.succeeds then some i.wanted else s.mine⟩, emissions r i.succeeds i.recipients)
  else (s, [])

def signTimeoutRust := "pub(super) fn sign_timeout(&mut self, w: u64) {
  let Some(me) = self.signer() else { return; };
  let reserved = self.safety.as_ref().and_then(|r| r.timeout.as_ref())
    .filter(|timeout| timeout.view " ++ sameReservation.rust ++ " w).cloned();
  let retry = reserved.is_some() && self.mine.timeout.as_ref().is_none_or(|t| t.view " ++ missingMine.rust ++ " w);
  if w " ++ beforeCurrent.rust ++ " self.view || self.timeout_view.is_some_and(|t| t " ++ aboveFence.rust ++
  " w || (t " ++ atFence.rust ++ " w && !retry)) { return; }
  if w > self.view { self.advance_to(w, false); }
  #[cfg(sumeragi_mutation = \"ML25\")] if self.proposal.is_some() { self.pm.failed_with_proposal = true; }
  self.timeout_view = Some(w);
  #[cfg(sumeragi_mutation = \"MLA7\")] if self.work && w == self.view { self.attest_load(); }
  let (carried, load) = " ++ source.rust ++ ";
  let carried = carried.filter(|_| !cfg!(sumeragi_mutation = \"MS8\"));
  #[cfg(not(sumeragi_mutation = \"MS26\"))] if let Some(record) = self.safety.as_mut() {
    record.timeout = Some(RecordedTimeout { view: w, high_pqc: carried.clone(), load: load.clone(), }); }
  " ++ String.intercalate " " (stages.map Stage.rust) ++ " self.timeout_insert(timeout); }"

/-- The first denied signing attempt retains its reservation for a retry. -/
theorem refusedSigner (s : State α) (i : Input α) (ok : permitted s i = true) (fails : i.succeeds = false) :
    (attempt s i).1.record = some (chosen s i) ∧
    (attempt s i).2 = [.persist (chosen s i), .sign (chosen s i)] := by
  simp [attempt, ok, emissions, stages, Stage.observe, fails]

/-- Even a newer live lock or a changed live load cannot replace the entire QC or
the signed load of an exact-view retry. -/
theorem sameViewRetry {s : State α} {i : Input α} {old : Reservation α}
    (recorded : s.record = some old) (same : old.view = i.wanted) :
    chosen s i = old := by
  cases old with
  | mk view qc load =>
    simp only at same
    subst view
    simp [chosen, source, Choice.eval, reserved, recorded, sameReservation, Comparison.eval, Option.filter]

/-- At the recorded view the normal guard reopens exactly while the voter has
a signer, has not advanced beyond the request and lacks this cached vote. -/
theorem retryPermitted {s : State α} {i : Input α} {old : Reservation α} (aligned : Aligned s)
    (recorded : s.record = some old) (same : old.view = i.wanted) :
    permitted s i = true ↔ i.signer = true ∧ i.current ≤ i.wanted ∧ s.mine ≠ some i.wanted := by
  have f : s.fence = some i.wanted := by simpa [Aligned, recorded, same] using aligned
  cases hm : s.mine <;>
    simp [permitted, retry, reserved, Option.filter, recorded, f, same, hm, sameReservation,
      missingMine, atFence, aboveFence, beforeCurrent, Comparison.eval]

def Compatible (a b : Reservation α) := a.view < b.view ∨ a = b

theorem Compatible.trans {a b c : Reservation α} (ab : Compatible a b) (bc : Compatible b c) :
    Compatible a c := by
  rcases ab with hab | rfl <;> rcases bc with hbc | rfl
  · exact Or.inl (Nat.lt_trans hab hbc)
  · exact Or.inl hab
  · exact Or.inl hbc
  · exact Or.inr rfl

theorem allowedAdvance {s : State α} {i : Input α} (aligned : Aligned s) (ok : permitted s i = true)
    {old : Reservation α} (recorded : s.record = some old) : Compatible old (chosen s i) := by
  have f : s.fence = some old.view := by simp [Aligned] at aligned; simpa [recorded] using aligned
  have gate := ok
  simp [permitted, f, aboveFence, atFence, beforeCurrent, Comparison.eval] at gate
  rcases Nat.lt_or_ge old.view.val i.wanted.val with lt | ge
  · exact Or.inl lt
  · have same : old.view = i.wanted := Fin.ext (by omega)
    exact Or.inr (sameViewRetry recorded same).symm

/-- Every broadcast in this projected call follows persistence of its own
exact reservation and a successful signing request for the same value. -/
theorem broadcast_reserved {s : State α} {i : Input α} {r : Reservation α}
    (emitted : .broadcast r ∈ (attempt s i).2) :
    (attempt s i).1.record = some r ∧ (attempt s i).2 = [.persist r, .sign r, .broadcast r] ∧
      i.succeeds = true ∧ i.recipients = true := by
  by_cases ok : permitted s i = true
  · cases hs : i.succeeds <;> cases hr : i.recipients <;>
      simp_all [attempt, emissions, stages, Stage.observe]
  · simp [attempt, ok] at emitted

private def snapshots : List (Output α) → List (Reservation α) :=
  List.filterMap (fun | .persist r => some r | _ => none)

private theorem emittedSnapshot (r : Reservation α) (a b) :
    snapshots (emissions r a b) = [r] := by cases a <;> cases b <;> rfl

/-- Sequence of record snapshots emitted by this path before driver supersession.
Other actions may precede the reservation in advance_to or follow timeout_insert. -/
def records (s : State α) : List (Input α) → List (Reservation α)
  | [] => []
  | i :: rest => snapshots (attempt s i).2 ++ records (attempt s i).1 rest

/-- The whole sequence of persisted projections never retreats. At a repeated
view every byte of the carried QC (or absence of QC) is preserved. -/
theorem reservedOrder (s : State α) (is : List (Input α)) (aligned : Aligned s) :
    (records s is).Pairwise Compatible ∧
    ∀ old, s.record = some old → ∀ next ∈ records s is, Compatible old next := by
  induction is generalizing s with
  | nil => simp [records]
  | cons i rest ih =>
    by_cases ok : permitted s i = true
    · let next : State α := ⟨some (chosen s i), some i.wanted, if i.succeeds then some i.wanted else s.mine⟩
      have alignedNext : Aligned next := rfl
      have consStep : records s (i :: rest) = chosen s i :: records next rest := by
        simp [records, attempt, ok, emittedSnapshot, next]
      rw [consStep]
      obtain ⟨ordered, after⟩ := ih next alignedNext
      have all := after (chosen s i) rfl
      refine ⟨List.pairwise_cons.mpr ⟨all, ordered⟩, ?_⟩
      intro old held r mem
      have first := allowedAdvance aligned ok held
      rcases List.mem_cons.mp mem with rfl | later
      · exact first
      · exact first.trans (all _ later)
    · simpa [records, attempt, ok, snapshots] using ih s aligned

/-- An intact restart begins a new sequence with the original timeout floor.
This statement does not reconstruct an older or lost record. -/
def restored (old : Option (Reservation α)) (mine : Option View) : State α :=
  ⟨old, old.map Reservation.view, mine⟩

theorem restoredOrder (old : Option (Reservation α)) (mine : Option View) (is : List (Input α)) :
    (records (restored old mine) is).Pairwise Compatible :=
  (reservedOrder (restored old mine) is rfl).1

/-- Every later emitted record includes at least the original timeout floor.
An arbitrary sequence of signing refusals and changes in the live lock is allowed. -/
theorem Compatible.fence {old next : Reservation α} (h : Compatible old next) :
    Signer.rank (some old.view.val) ≤ Signer.rank (some next.view.val) ∧
      (old.view = next.view → next.carried = old.carried) := by
  rcases h with later | rfl
  · change old.view.val + 1 ≤ next.view.val + 1 ∧ _
    change old.view.val < next.view.val at later
    exact ⟨by omega, fun h => (Nat.lt_irrefl _ (h ▸ later)).elim⟩
  · exact ⟨Nat.le_refl _, fun _ => rfl⟩

/-- Equivocation (§6.7) is excluded across retries and restarts: a later record
at the same view carries the same signed load. -/
theorem Compatible.load {old next : Reservation α} (h : Compatible old next) :
    old.view = next.view → next.load = old.load := by
  rcases h with later | rfl
  · intro same
    change old.view.val < next.view.val at later
    exact (Nat.lt_irrefl _ (same ▸ later)).elim
  · exact fun _ => rfl

theorem coversFence {s : State α} (is : List (Input α)) (aligned : Aligned s)
    {old next} (recorded : s.record = some old) (emitted : next ∈ records s is) :
    Signer.rank (some old.view.val) ≤ Signer.rank (some next.view.val) ∧
      (old.view = next.view → next.carried = old.carried) :=
  ((reservedOrder s is aligned).2 old recorded next emitted).fence

/-- Project same-key, same-height calls. A persist for another field, such as a
new lock, also sends a full snapshot. An intact restart reloads the current
record and may succeed or fail at rebuilding its cached timeout signature. -/
inductive CheckpointEvent (α : Type) where
  | sign (i : Input α)
  | persist
  | restart (rebuilt : Bool)

private def checkpointStep (s : State α) : CheckpointEvent α → State α × List (Reservation α)
  | .sign i => let (next, out) := attempt s i; (next, snapshots out)
  | .persist => (s, s.record.toList)
  | .restart rebuilt =>
    (restored s.record (if rebuilt then s.record.map Reservation.view else none), [])

def checkpoints (s : State α) : List (CheckpointEvent α) → List (Reservation α)
  | [] => []
  | e :: rest => (checkpointStep s e).2 ++ checkpoints (checkpointStep s e).1 rest

/-- Every intervening full record emitted after a reservation retains either
that exact timeout or a strictly higher view. The interval may include regular
safety-record writes and same-record restarts as well as timeout attempts. -/
theorem checkpointOrder {s : State α} (events : List (CheckpointEvent α)) (aligned : Aligned s)
    {old : Reservation α} (recorded : s.record = some old) :
    ∀ next ∈ checkpoints s events, Compatible old next := by
  induction events generalizing s old with
  | nil => simp [checkpoints]
  | cons e rest ih =>
    intro r m
    rcases List.mem_append.mp m with first | later
    · cases e with
      | sign i =>
        by_cases ok : permitted s i = true
        · obtain rfl : r = chosen s i := by simpa [checkpointStep, attempt, ok, emittedSnapshot] using first
          exact allowedAdvance aligned ok recorded
        · simp [checkpointStep, attempt, ok, snapshots] at first
      | persist =>
        obtain rfl : r = old := by simpa [checkpointStep, recorded] using first
        exact Or.inr rfl
      | restart => simp [checkpointStep] at first
    · cases e with
      | sign i =>
        by_cases ok : permitted s i = true
        · have step := allowedAdvance aligned ok recorded
          exact step.trans (ih (s := (checkpointStep s (.sign i)).1)
            (by simp [checkpointStep, attempt, ok, Aligned, chosen])
            (by simp [checkpointStep, attempt, ok]) r later)
        · exact ih aligned recorded r (by simpa [checkpointStep, attempt, ok] using later)
      | persist => exact ih aligned recorded r later
      | restart rebuilt =>
        exact ih (s := (checkpointStep s (.restart rebuilt)).1) rfl recorded r later

theorem checkpointFence {s : State α} (events : List (CheckpointEvent α)) (aligned : Aligned s)
    {old next} (recorded : s.record = some old) (emitted : next ∈ checkpoints s events) :
    Signer.rank (some old.view.val) ≤ Signer.rank (some next.view.val) ∧
      (old.view = next.view → next.carried = old.carried) :=
  (checkpointOrder events aligned recorded next emitted).fence

/-- The ordinary full-snapshot persistence path copies volatile lock and TC
fields before cloning the record, preserving its timeout reservation. -/
def persistRust := "fn persist(&mut self) {
  if let Some(record) = self.safety.as_mut() {
    #[cfg(not(sumeragi_mutation = \"MS25\"))] record.lock.clone_from(&self.high_pqc);
    #[cfg(not(sumeragi_mutation = \"ML9\"))] record.high_tc.clone_from(&self.high_tc);
    self.out.push(Action::PersistSafety(Box::new(record.clone()))); } }"

/-- Instance and epoch identities are opaque. Height is a Rust u64. -/
structure Domain (Instance Epoch : Type) where
  instanceId : Instance
  epoch : Epoch
  height : View
  deriving DecidableEq

/-- Arguments to the timeout signing preimage. Encoding and cryptography are
interfaces of this projection. The full QC is carried on the wire. -/
structure SignFields (Instance Epoch : Type) where
  domain : Domain Instance Epoch
  view : View
  highView : Option View
  load : List UInt8
  deriving DecidableEq

structure Vote (Instance Epoch QC Sig : Type) where
  domain : Domain Instance Epoch
  reservation : Reservation QC
  index : Nat
  signature : Sig
  deriving DecidableEq

private inductive Carried where | copy | omit
private def Carried.value : Carried → Option α → Option α
  | .copy, value => value
  | .omit, _ => none
private def Carried.signRust : Carried → String
  | .copy => "high_pqc.as_ref().map(|qc| qc.view)"
  | .omit => "None"
private def Carried.wireRust : Carried → String
  | .copy => "high_pqc,"
  | .omit => "high_pqc: None,"
private def signCarried := Carried.copy
private def wireCarried := Carried.copy

def signFields (domain : Domain ι ε) (qcView : α → View) (r : Reservation α) : SignFields ι ε :=
  ⟨domain, r.view, (signCarried.value r.carried).map qcView, r.load⟩

def buildTimeout (domain : Domain ι ε) (slot index : Nat) (qcView : α → View) (r : Reservation α)
    (sign : Nat → SignFields ι ε → Option σ) : Option (Vote ι ε α σ) :=
  (sign slot (signFields domain qcView r)).map fun sig =>
    ⟨domain, ⟨r.view, wireCarried.value r.carried, r.load⟩, index, sig⟩

def buildTimeoutRust := "pub(super) fn build_timeout(
    &mut self, me: super::Me, w: u64, high_pqc: Option<crate::message::Qc>, load: crate::types::Bitmap,
  ) -> Option<TimeoutVote> {
    let hq = " ++ signCarried.signRust ++ ";
    let msg = preimage::tmo_preimage(&self.instance, &self.cfg.epoch.id, self.height, w, hq, &load,);
    let sig = self.sign(me.slot, crate::api::SigningKind::Timeout, self.height, w, &msg,)?;
    Some(TimeoutVote { instance: self.instance, epoch: self.cfg.epoch.id, height: self.height,
      view: w, " ++ wireCarried.wireRust ++ " signer: me.index, sig, load, }) }"

/-- The same signing outcome drives the reducer branch and supplies the wire
signature. A broadcast witnesses a successful call over its domain, view and
QC view; the returned vote carries the complete persisted reservation. -/
theorem signedBroadcast {domain : Domain ι ε} {slot index : Nat} {qcView : α → View}
    {sign : Nat → SignFields ι ε → Option σ} {s : State α} {i : Input α} {r : Reservation α}
    (outcome : i.succeeds = (buildTimeout domain slot index qcView (chosen s i) sign).isSome)
    (emitted : .broadcast r ∈ (attempt s i).2) :
    ∃ sig, (attempt s i).1.record = some r ∧
      sign slot ⟨domain, r.view, r.carried.map qcView, r.load⟩ = some sig ∧
      buildTimeout domain slot index qcView (chosen s i) sign = some ⟨domain, r, index, sig⟩ := by
  obtain ⟨stored, _, hs, _⟩ := broadcast_reserved emitted
  have hr : chosen s i = r := by
    by_cases ok : permitted s i = true
    · simpa [attempt, ok] using stored
    · simp [attempt, ok] at emitted
  subst r
  cases h : sign slot (signFields domain qcView (chosen s i)) with
  | none => simp [buildTimeout, h, hs] at outcome
  | some sig =>
    exact ⟨sig, stored, h, by simp [buildTimeout, h, wireCarried, Carried.value]⟩

/-- Instantiate the reducer's signing outcome with this backend on the actual
reservation selected before its call. -/
def withSigner (domain : Domain ι ε) (slot index : Nat) (qcView : α → View)
    (sign : Nat → SignFields ι ε → Option σ) (s : State α) (i : Input α) : Input α :=
  {i with succeeds := (buildTimeout domain slot index qcView (chosen s i) sign).isSome}

theorem instantiatedBroadcast {domain : Domain ι ε} {slot index : Nat} {qcView : α → View}
    {sign : Nat → SignFields ι ε → Option σ} {s : State α} {i : Input α} {r : Reservation α}
    (emitted : .broadcast r ∈ (attempt s (withSigner domain slot index qcView sign s i)).2) :
    ∃ sig, (attempt s (withSigner domain slot index qcView sign s i)).1.record = some r ∧
      sign slot ⟨domain, r.view, r.carried.map qcView, r.load⟩ = some sig ∧
      buildTimeout domain slot index qcView (chosen s i) sign = some ⟨domain, r, index, sig⟩ :=
  signedBroadcast (i := withSigner domain slot index qcView sign s i) rfl emitted

/-- The successful validation and signer-selection path of restore_round,
at the assignments that install the safety record and cached timeout. -/
def recoverTimeout (domain : Domain ι ε) (slot index : Nat) (qcView : α → View)
    (sign : Nat → SignFields ι ε → Option σ) (record : Option (Reservation α)) :
    State α × Option (Vote ι ε α σ) :=
  let vote := record.bind fun t => buildTimeout domain slot index qcView t sign
  (restored record (vote.map fun t => t.reservation.view), vote)

/-- Specialize the abstract restart event to the admitted record and the
actual backend outcome, including a failed attempt to re-sign it. -/
theorem recoveredCheckpoint (domain : Domain ι ε) (slot index : Nat) (qcView : α → View)
    (sign : Nat → SignFields ι ε → Option σ) (s : State α) :
    let result := recoverTimeout domain slot index qcView sign s.record
    result.1 = (checkpointStep s (.restart result.2.isSome)).1 := by
  cases h : s.record with
  | none => simp [recoverTimeout, checkpointStep, h]
  | some r =>
    cases hs : sign slot (signFields domain qcView r) <;>
      simp [recoverTimeout, checkpointStep, h, buildTimeout, hs]

theorem recoveredSignature {domain : Domain ι ε} {slot index : Nat} {qcView : α → View}
    {sign : Nat → SignFields ι ε → Option σ} {record : Option (Reservation α)} {v}
    (cached : (recoverTimeout domain slot index qcView sign record).2 = some v) :
    record = some v.reservation ∧ v.domain = domain ∧ v.index = index ∧
      sign slot ⟨domain, v.reservation.view, v.reservation.carried.map qcView, v.reservation.load⟩ =
        some v.signature := by
  cases hr : record with
  | none => simp [recoverTimeout, hr] at cached
  | some r =>
    cases hs : sign slot (signFields domain qcView r) with
    | none => simp [recoverTimeout, hr, buildTimeout, hs] at cached
    | some sig =>
      simp [recoverTimeout, hr, buildTimeout, hs, wireCarried, Carried.value] at cached
      subst v
      exact ⟨rfl, rfl, rfl, hs⟩

def restoreRules := [
  ("restoreTimeoutFence", "self.timeout_view = record.timeout_view();"),
  ("rebuildTimeout", "let timeout = record.timeout.clone().and_then(|t| self.build_timeout(me, t.view, t.high_pqc, t.load));"),
  ("installTimeout", "self.safety = Some(record); self.mine.timeout.clone_from(&timeout);")]

/-- Run requests in order, retaining their ordered persistence, signing and
broadcast observations. -/
def attempts (s : State α) : List (Input α) → State α × List (Output α)
  | [] => (s, [])
  | i :: rest =>
    let (next, out) := attempt s i
    let (last, more) := attempts next rest
    (last, out ++ more)

/-- The requester stays at the reserved view or catches up to it; its live QC
may change between attempts. -/
def AtRetry (r : Reservation α) (i : Input α) : Prop :=
  i.wanted = r.view ∧ i.current ≤ i.wanted ∧ i.signer = true

/-- A finite run of signer refusals retains the retry opportunity. On the
first success the reducer broadcasts the exact original timeout to its
nonempty recipient set and caches the vote. -/
theorem retryAfterRefusals {s : State α} {old : Reservation α} (aligned : Aligned s)
    (recorded : s.record = some old) (absent : s.mine ≠ some old.view)
    (failures : List (Input α)) (fail : ∀ i ∈ failures, AtRetry old i ∧ i.succeeds = false)
    (last : Input α) (eligible : AtRetry old last) (signed : last.succeeds = true)
    (send : last.recipients = true) :
    let result := attempts s (failures ++ [last])
    result.2 = failures.flatMap (fun _ => [.persist old, .sign old]) ++
        [.persist old, .sign old, .broadcast old] ∧
      result.1.record = some old ∧ result.1.mine = some old.view := by
  have openGuard (i : Input α) (h : AtRetry old i) : permitted s i = true :=
    (retryPermitted aligned recorded h.1.symm).mpr ⟨h.2.2, h.2.1, h.1 ▸ absent⟩
  have fence : s.fence = some old.view := by simpa [Aligned, recorded] using aligned
  have unchanged (i : Input α) (h : AtRetry old i) (no : i.succeeds = false) :
      attempt s i = (s, [.persist old, .sign old]) := by
    have pick := sameViewRetry recorded h.1.symm
    simp only [attempt, openGuard i h, if_true, pick, no, Bool.false_eq_true, if_false]
    have state : (State.mk (some old) (some i.wanted) s.mine) = s := by
      rw [h.1, ← recorded, ← fence]
    simp [state, emissions, stages, Stage.observe]
  induction failures with
  | nil =>
    have pick := sameViewRetry recorded eligible.1.symm
    simp [attempts, attempt, openGuard last eligible, pick, signed, send, emissions, stages,
      Stage.observe, eligible.1]
  | cons i rest ih =>
    obtain ⟨ready, no⟩ := fail i (List.mem_cons_self ..)
    have tail := ih fun x hx => fail x (List.mem_cons_of_mem i hx)
    simpa [attempts, unchanged i ready no, List.append_assoc] using tail

/-- An exact retry of a recorded timeout carrying no QC cannot acquire the
current live QC or the current live load; the equal fence stays closed when the
vote is already cached. -/
example : let emptyVote : Reservation Nat := ⟨3, none, [0]⟩
    let i : Input Nat := ⟨3, 3, some 19, [1], true, true, true⟩
    let s := restored (some emptyVote) none
    (attempt s i).2 = [.persist emptyVote, .sign emptyVote, .broadcast emptyVote] ∧
    (attempt (restored (some emptyVote) (some 3)) i).2 = [] := by decide

/-- A voter at the requested view may start a fresh signing reservation whenever
every previous timeout fence lies strictly below that view. -/
theorem freshPermitted {s : State α} {i : Input α} (same : i.wanted = i.current)
    (signer : i.signer = true) (fresh : ∀ old ∈ s.fence, old < i.wanted) :
    permitted s i = true := by
  cases h : s.fence with
  | none => simp [permitted, h, same, signer, beforeCurrent, Comparison.eval]
  | some old =>
    have lt := fresh old (by simp [h])
    have ne := Fin.ne_of_lt lt
    simp [permitted, h, same, signer, beforeCurrent, aboveFence, atFence, Comparison.eval,
      same ▸ Fin.le_of_lt lt, same ▸ ne]

theorem successfulOutput {s : State α} {i : Input α} (ok : permitted s i = true)
    (signed : i.succeeds = true) (send : i.recipients = true) :
    let r := chosen s i
    (attempt s i).2 = [.persist r, .sign r, .broadcast r] := by
  simp [attempt, ok, signed, send, emissions, stages, Stage.observe]

end Sumeragi.DriverTimeoutReservation
