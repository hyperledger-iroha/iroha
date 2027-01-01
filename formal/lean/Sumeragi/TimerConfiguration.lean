import Sumeragi.TimeoutTableRefinement

/-! The three timer fields assigned by Pacemaker::new and set_t_max_eff.
The source gate checks both complete methods. Adapted starting levels are
separate inputs to the compiled level arithmetic. -/
namespace Sumeragi.TimerConfiguration

abbrev Millis := Fin (2^64)

structure Fields where
  base : Millis
  cap : Nat
  levelCap : Nat
  deriving DecidableEq

private def exponent : Nat := 40

private inductive Clamp where | minimum | maximum

private def Clamp.apply : Clamp → Nat → Nat → Nat
  | .minimum => min
  | .maximum => max

private def Clamp.rust : Clamp → String
  | .minimum => "min"
  | .maximum => "max"

private def clamp := Clamp.minimum
private def effective (raw : Millis) := clamp.apply raw.val (2^exponent)

def maxTimeoutRust := "pub const MAX_VIEW_TIMEOUT: Millis = 1 << " ++ toString exponent ++ ";"

private def clampRust := "let t_max_eff = t_max_eff." ++ clamp.rust ++ "(MAX_VIEW_TIMEOUT);"

private inductive Source where | base | capped

private def Source.read (base cap : Nat) : Source → Nat
  | .base => base
  | .capped => cap

private def Source.rust (baseName : String) : Source → String
  | .base => baseName
  | .capped => "t_max_eff"

private def baseArg := Source.base
private def capArg := Source.capped

private def count (base cap : Nat) :=
  TimeoutTableRefinement.levelCap (baseArg.read base cap) (capArg.read base cap)

private def countRust (baseName : String) :=
  "level_cap(" ++ baseArg.rust baseName ++ ", " ++ capArg.rust baseName ++ ")"

private def assign (base raw : Millis) : Option Fields := do
  let cap := effective raw
  let level ← count base.val cap
  return ⟨base, cap, level⟩

def construct (localBase raw : Millis) := assign localBase raw

def update (old : Fields) (raw : Millis) := assign old.base raw

/-- The checked production constructor initializes the timeout pair and caches its level. -/
def initializeRust :=
  "pub fn new(local: &LocalParams, t_max_eff: Millis) -> Self { " ++ clampRust ++
  " Self { t_base: local.t_base, t_max_eff, level_cap: " ++ countRust "local.t_base" ++ ",
    start_cap: local.start_cap, decay_after: local.decay_after, start_level: 0,
    fast_streak: 0, last_exec_ms: None, latency_ewma: None, qc_lat_ewma: QC_LATENCY_INITIAL,
    build_started: None, leader_turns: [None; 3], floor: None,
    #[cfg(sumeragi_mutation = \"ML25\")] failed_with_proposal: false, } }"

/-- The setter uses the retained base to refresh the cache for this cap. -/
def updateRust :=
  "pub fn set_t_max_eff(&mut self, t_max_eff: Millis) { " ++ clampRust ++
  " self.t_max_eff = t_max_eff; self.level_cap = " ++ countRust "self.t_base" ++ "; }"

/-- The clock for this base and most recently supplied raw cap, including zero. -/
def timer (base raw : Millis) (positive : 0 < base.val) : Pacemaker.Timer where
  base := base.val
  cap := min raw.val (2^40)
  basePositive := positive
  baseFits := base.isLt
  capFits := Nat.min_le_right ..

private def fields (base : Millis) (t : Pacemaker.Timer) : Fields := ⟨base, t.cap, t.levelCap⟩

private theorem assigned (base raw : Millis) (positive : 0 < base.val) :
    assign base raw = some (fields base (timer base raw positive)) := by
  let t := timer base raw positive
  have exactCount := TimeoutTableRefinement.levelCap_exact t
  change (TimeoutTableRefinement.levelCap t.base t.cap >>= fun n =>
    some (Fields.mk base t.cap n)) = some (Fields.mk base t.cap t.levelCap)
  rw [exactCount]
  rfl

theorem initialize_exact (base raw : Millis) (positive : 0 < base.val) :
    construct base raw = some ⟨base, min raw.val (2^40), (timer base raw positive).levelCap⟩ :=
  assigned base raw positive

theorem update_exact (old : Fields) (raw : Millis) (positive : 0 < old.base.val) :
    update old raw = some ⟨old.base, min raw.val (2^40), (timer old.base raw positive).levelCap⟩ :=
  assigned old.base raw positive

/-- Projections reachable by construction and arbitrarily many cap updates.
Other steps may preserve the three fields while changing the adapted start level. -/
inductive Reached (base : Millis) : Millis → Fields → Prop
  | initial {raw f} (ok : construct base raw = some f) : Reached base raw f
  | reset {prior old raw f} (before : Reached base prior old) (ok : update old raw = some f) :
      Reached base raw f

theorem cache_exact {base raw : Millis} {f : Fields} (positive : 0 < base.val)
    (path : Reached base raw f) :
    f.base = base ∧ f.cap = min raw.val (2^40) ∧ f.levelCap = (timer base raw positive).levelCap := by
  induction path with
  | initial ok =>
    rw [initialize_exact _ _ positive] at ok
    cases ok
    exact ⟨rfl, rfl, rfl⟩
  | reset before ok ih =>
    obtain ⟨eqBase, _, _⟩ := ih
    rw [update_exact _ _ (eqBase.symm ▸ positive)] at ok
    cases ok
    subst base
    exact ⟨rfl, rfl, rfl⟩

/-- Use the actual cached count as input to the compiled level computation. -/
def duration (f : Fields) (start view : Nat) : Option Nat := do
  let level ← ArithmeticPrograms.pm_level.eval [start, f.levelCap, view]
  TimeoutTableRefinement.viewTimeout f.base.val f.cap level

theorem duration_exact {base raw : Millis} {f : Fields} (positive : 0 < base.val)
    (path : Reached base raw f) (start view : Nat) (startFits : start < 2^32) (viewFits : view < 2^64) :
    duration f start view =
      some ((timer base raw positive).timeoutAt (min (timer base raw positive).levelCap (start + view))) := by
  obtain ⟨hb, hc, hn⟩ := cache_exact positive path
  let t := timer base raw positive
  have levelFits : t.levelCap < 2^32 := by have := Pacemaker.levelCapBound t; omega
  simp only [duration, hb, hc, hn]
  change ((ArithmeticPrograms.pm_level.eval [start, t.levelCap, view]) >>= fun level =>
    TimeoutTableRefinement.viewTimeout t.base t.cap level) = _
  rw [PacemakerRefinement.level_exact startFits levelFits viewFits]
  exact TimeoutTableRefinement.viewTimeout_exact t _ (Nat.lt_of_le_of_lt (Nat.min_le_left ..) levelFits)

end Sumeragi.TimerConfiguration
