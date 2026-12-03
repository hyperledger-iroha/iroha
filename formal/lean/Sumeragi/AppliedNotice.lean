/-! Consumption of the node's BlockApplied event at the live Core. The abstract
header and parameter identities designate complete Rust values. Hashing the
header and validating a ready height configuration are backend interfaces. -/
namespace Sumeragi.AppliedNotice

structure EpochId where
  number : UInt64
  context : Nat
  deriving DecidableEq, Repr

structure Epoch where
  id : EpochId
  layout : Nat
  generation : Nat
  first : UInt64
  last : UInt64
  leaderSeed : Nat
  deriving DecidableEq, Repr

structure Config where
  epoch : Epoch
  committee : List Nat
  params : Nat
  deriving DecidableEq, Repr

inductive Slot where
  | ready (c : Config)
  | pending (boundary : UInt64) (predecessor : EpochId)
  deriving DecidableEq, Repr

inductive Update where
  | continuation (afterNext : Slot)
  | boundary (next afterNext : Config)
  deriving DecidableEq, Repr

abbrev Window := UInt64 → Option Slot

def ahead (h : UInt64) (n : Nat) : Option UInt64 :=
  if h.toNat + n < 2^64 then some (.ofNat (h.toNat + n)) else none

def Epoch.contains (e : Epoch) (h : UInt64) : Bool :=
  e.first ≤ h && h ≤ e.last && e.first < e.last

def Config.authority (a b : Config) := a.epoch == b.epoch && a.committee == b.committee

def Config.follows (a b : Config) :=
  ahead b.epoch.id.number 1 == some a.epoch.id.number && ahead b.epoch.last 1 == some a.epoch.first &&
  a.epoch.contains a.epoch.first && a.epoch.id.context != b.epoch.id.context && a.epoch.layout == b.epoch.layout &&
  (a.epoch.generation != b.epoch.generation || a.committee == b.committee)

def planned (current : Config) (slots : Window) (h next later : UInt64) : Update → Option (List (UInt64 × Slot))
  | .continuation slot => do
    guard (h != current.epoch.last)
    guard ((match slot with
      | .ready c => current.epoch.contains later && c.authority current
      | .pending boundary predecessor =>
        ahead current.epoch.last 1 == some later && boundary == current.epoch.last && predecessor == current.epoch.id) : Bool)
    return [(later,slot)]
  | .boundary new laterCfg => do
    guard (h == current.epoch.last && new.follows current && new.epoch.contains next &&
      laterCfg.authority new && laterCfg.epoch.contains later && slots next == some (.pending h current.epoch.id))
    return [(next,.ready new),(later,.ready laterCfg)]

def admissible (valid : Config → Bool) (slots : Window) (headerHeight : UInt64) (update : UInt64 × Slot) :=
  let slot := update.2
  (match slot with | .ready c => valid c | .pending .. => true) &&
    match slots update.1,slot with
    | none,_ => true
    | some (.pending boundary _),.ready _ => boundary == headerHeight
    | some old,_ => old == slot

private def proposed (slots : Window) (h : UInt64) (epoch : EpochId) (out : Update) := do
  let some (.ready current) := slots h | none
  guard (epoch == current.epoch.id && current.epoch.contains h)
  let next ← ahead h 1
  let later ← ahead h 2
  planned current slots h next later out

def updates (valid : Config → Bool) (slots : Window) (h headerHeight : UInt64) (epoch : EpochId) (out : Update) :=
  (proposed slots h epoch out).filter (fun xs => xs.all (admissible valid slots headerHeight))

/-- The entire validated write set is installed before the old window is pruned. -/
def install (tip : UInt64) (slots : Window) (xs : List (UInt64 × Slot)) : Window :=
  let changed := xs.foldl (fun (w : Window) kv i => if i = kv.1 then some kv.2 else w i) slots
  fun i => if tip.toNat - 1 ≤ i.toNat then changed i else none

structure Tip where
  height : UInt64
  hash : Nat
  previous : Option Nat
  deriving DecidableEq, Repr

structure State where
  applied : UInt64
  tip : Tip
  slots : Window

structure Event where
  height : UInt64
  blockHash : Nat
  header : Nat
  config : Update

structure Headers where
  height : Nat → UInt64
  hash : Nat → Nat
  epoch : Nat → EpochId

/-- Rust's checked_sub(1) at the lower height boundary. -/
def previousHeight (h : UInt64) : Option UInt64 := if h = 0 then none else some (h - 1)

theorem previousHeight_iff {h prev : UInt64} :
    previousHeight h = some prev ↔ prev.toNat + 1 = h.toNat := by
  by_cases zero : h = 0
  · simp [previousHeight, zero]
  · have nz : h.toNat ≠ 0 := fun eq => zero ((UInt64.toNat_inj (a := h) (b := 0)).mp eq)
    have one : (1 : UInt64) ≤ h := UInt64.le_iff_toNat_le.mpr (show 1 ≤ h.toNat by omega)
    simp only [previousHeight, zero, if_false, Option.some.injEq, ← UInt64.toNat_inj,
      UInt64.toNat_sub_of_le h 1 one]
    change h.toNat - 1 = prev.toNat ↔ prev.toNat + 1 = h.toNat
    omega

def committed (t : Tip) (e : Event) : Bool :=
  if e.height == t.height then e.blockHash == t.hash
  else previousHeight t.height == some e.height && t.previous == some e.blockHash

def authenticated (s : State) (header : Headers) (e : Event) : Bool :=
  ahead s.applied 1 == some e.height && header.height e.header == e.height &&
    header.hash e.header == e.blockHash && committed s.tip e

/-- Observe the applied watermark and configuration writes inside on_block_applied,
before the later anchoring, height entry and execution callbacks. A rejection is
DriverAnomaly. The old watermark and window are retained. -/
def consume (header : Headers) (valid : Config → Bool) (s : State) (e : Event) :
    Option (List (UInt64 × Slot)) :=
  if authenticated s header e then
    updates valid s.slots e.height (header.height e.header) (header.epoch e.header) e.config
  else none

def publish (s : State) (e : Event) (res : Option (List (UInt64 × Slot))) : State :=
  match res with
  | none => s
  | some xs => {s with applied := e.height, slots := install s.tip.height s.slots xs}

/-- Exact success guard with unbounded arithmetic in the statement. In
particular, checked_add cannot wrap an applied watermark back to zero. -/
theorem accepted {header valid s e xs} :
    consume header valid s e = some xs ↔
      e.height.toNat = s.applied.toNat + 1 ∧ header.height e.header = e.height ∧
      header.hash e.header = e.blockHash ∧ committed s.tip e = true ∧
      updates valid s.slots e.height (header.height e.header) (header.epoch e.header) e.config = some xs := by
  have next : ahead s.applied 1 = some e.height ↔ e.height.toNat = s.applied.toNat + 1 := by
    unfold ahead
    split
    · rename_i fits
      rw [Option.some.injEq, ← UInt64.toNat_inj, UInt64.toNat_ofNat', Nat.mod_eq_of_lt fits, eq_comm]
    · rename_i bound
      have lt : e.height.toNat < 2^64 := e.height.toNat_lt_size
      constructor
      · intro impossible; cases impossible
      · intro eq; exact False.elim (bound (eq ▸ lt))
  unfold consume
  split <;> rename_i test <;> simp [authenticated, next, and_assoc] at test ⊢ <;> grind

theorem committed_iff (t : Tip) (e : Event) : committed t e = true ↔
    (e.height = t.height ∧ e.blockHash = t.hash) ∨
    (e.height.toNat + 1 = t.height.toNat ∧ t.previous = some e.blockHash) := by
  by_cases h : e.height = t.height <;> simp [committed, h, previousHeight_iff]

theorem atomic {valid slots h hh epoch out xs} (ok : updates valid slots h hh epoch out = some xs) :
    ∀ kv ∈ xs, admissible valid slots hh kv = true := by
  cases found : proposed slots h epoch out with
  | none => simp [updates, found] at ok
  | some ys =>
    by_cases h : ys.all (admissible valid slots hh) = true
    · have eq : ys = xs := by simpa [updates,found,Option.filter,h] using ok
      exact eq ▸ List.all_eq_true.mp h
    · simp [updates,found,Option.filter,h] at ok

theorem rejected {hd valid s e} (no : consume hd valid s e = none) :
    publish s e (consume hd valid s e) = s := by rw [no]; rfl

theorem advanced {hd valid s e xs} (ok : consume hd valid s e = some xs) :
    (publish s e (consume hd valid s e)).applied.toNat = s.applied.toNat + 1 ∧
    (publish s e (consume hd valid s e)).slots = install s.tip.height s.slots xs := by
  rw [ok]
  exact ⟨(accepted.mp ok).1,rfl⟩

private def current : Config :=
  ⟨⟨⟨0, 17⟩, 16, 9, 1, 5, 27⟩, [0,1,2,3], 1⟩

private def successor : Config :=
  { current with epoch := { current.epoch with id := ⟨1, 18⟩, first := 6, last := 10 } }

private def atBoundary : Window := fun h =>
  if h == 5 then some (.ready current) else if h == 6 then some (.pending 5 current.epoch.id) else none

-- Validate both ready slots before publishing either. An ordinary update may
-- change lagged parameters while the epoch and ordered committee stay fixed.
example : updates (fun _ => true) atBoundary 5 5 current.epoch.id (.boundary successor successor) =
    some [(6,.ready successor),(7,.ready successor)] := by decide
example : updates (·.params == 1) atBoundary 5 5 current.epoch.id
    (.boundary successor {successor with params := 2}) = none := by decide
example : updates (fun _ => true) (fun _ => some (.ready current)) 1 1 current.epoch.id
    (.continuation (.ready {current with committee := [3,2,1,0]})) = none := by decide
example : ahead (UInt64.ofNat (2^64-2)) 2 = none := by decide

def rustRules : List (String × String) := [
  ("noticeAccept", "let committed = if a == self.tip.height {
    bh == self.tip.block_hash
    } else if Some(a) == self.tip.height.checked_sub(1) {
    self.tip.prev.is_some_and(|(prev, _)| prev == bh)
    } else {
    false
    };
    let valid = Some(a) == self.applied.checked_add(1)
    && header.height == a
    && header.hash(&*self.crypto) == bh
    && committed;
    #[cfg(sumeragi_mutation = \"MR-block-applied\")]
    let valid = true;
    if !valid {
    return self.halt(HaltReason::DriverAnomaly);
    }
    let Some(updates) = self.applied_config_updates(a, &header, config) else {
    return self.halt(HaltReason::DriverAnomaly);
    };
    self.applied = a;
    for (height, slot) in updates {
    self.configs.insert(height, slot);
    }
    "),
  ("noticePrune", "let floor = self.tip.height.saturating_sub(1);
    self.configs.retain(|h, _| *h >= floor);"),
  ("noticeUpdates", "fn applied_config_updates(
    &self,
    height: u64,
    header: &BlockHeader,
    outcome: AppliedConfig,
    ) -> Option<Vec<(u64, ConfigSlot)>> {
    let current = self.config(height)?;
    if header.epoch != current.epoch.id || !current.epoch.contains(height) {
    return None;
    }
    let next_height = height.checked_add(1)?;
    let later_height = height.checked_add(2)?;
    let updates = match outcome {
    AppliedConfig::Continuation { after_next } => {
    if height == current.epoch.last_height {
    return None;
    }
    let valid = match &after_next {
    ConfigSlot::Ready(next) => {
    current.epoch.contains(later_height) && next.same_authority(current)
    }
    ConfigSlot::PendingBoundary {
    boundary_height,
    predecessor,
    } => {
    current.epoch.last_height.checked_add(1) == Some(later_height)
    && *boundary_height == current.epoch.last_height
    && *predecessor == current.epoch.id
    }
    };
    if !valid && !cfg!(sumeragi_mutation = \"MS44\") {
    return None;
    }
    vec![(later_height, after_next)]
    }
    AppliedConfig::Boundary { next, after_next } => {
    if height != current.epoch.last_height
    || !next.follows(current)
    || !next.epoch.contains(next_height)
    || !after_next.same_authority(&next)
    || !after_next.epoch.contains(later_height)
    || !matches!(self.configs.get(&next_height),
    Some(ConfigSlot::PendingBoundary { boundary_height, predecessor })
    if *boundary_height == height && *predecessor == current.epoch.id)
    {
    return None;
    }
    vec![
    (next_height, ConfigSlot::Ready(next)),
    (later_height, ConfigSlot::Ready(after_next)),
    ]
    }
    };
    for (height, slot) in &updates {
    if let ConfigSlot::Ready(config) = slot
    && crate::pacemaker::validate_height(config, u64::MAX).is_err()
    {
    return None;
    }
    if let Some(existing) = self.configs.get(height) {
    match (existing, slot) {
    (
    ConfigSlot::PendingBoundary {
    boundary_height, ..
    },
    ConfigSlot::Ready(_),
    ) if *boundary_height == header.height => {}
    _ if existing == slot => {}
    _ => return None,
    }
    }
    }
    Some(updates)
    }"),
  ("noticeContains", "pub fn contains(&self, height: u64) -> bool {
    self.first_height <= height
    && height <= self.last_height
    && self.first_height < self.last_height
    }"),
  ("noticeEpochFollows", "pub fn follows(&self, previous: &Self) -> bool {
    previous.id.epoch.checked_add(1) == Some(self.id.epoch)
    && previous.last_height.checked_add(1) == Some(self.first_height)
    && self.contains(self.first_height)
    && self.id.context != previous.id.context
    && self.da_layout == previous.da_layout
    }"),
  ("noticeConfigFollows", "pub fn follows(&self, previous: &Self) -> bool {
    self.epoch.follows(&previous.epoch)
    && (self.epoch.authority_generation != previous.epoch.authority_generation
    || self.committee == previous.committee)
    }"),
  ("noticeAuthority", "pub fn same_authority(&self, other: &Self) -> bool {
    self.epoch == other.epoch && self.committee == other.committee
    }"),
  ("noticeDispatch", "Event::BlockApplied { height, block_hash, header, config, } => self.on_block_applied(height, block_hash, *header, config),"),
  ("commitDeliverHead", "Action::CommitBlock { block, commit_qc } => self.exec.commit(block, commit_qc),"),
  ("commitCollectEvent", "self.local.push_back(event);"),
  ("commitBodyResume", "self.flush_pending_apply();")]

end Sumeragi.AppliedNotice
