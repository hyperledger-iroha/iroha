import Sumeragi.TipWindow

/-! The suffix of a successful BlockApplied callback. Anchoring runs first
when requested and changes only keys and probe state. Entry records the
late, non-awaiting round immediately before take_restore. Recovery may then
halt or restore a later view. Proposal and execution callbacks are calls,
with no assumption about their eventual outcomes. -/
namespace Sumeragi.HeightResume
open AppliedNotice AppliedWindow
open TipWindow (sat sat_nat)

inductive Action where
  | wait
  | idle
  | maybeExecute
  | enter (height view : UInt64) (config : Config)
  deriving DecidableEq, Repr

structure Result where
  anchor : Bool
  action : Action
  deriving DecidableEq, Repr

/-- Both config lookups see the same slots. Pending and absent slots keep
the node awaiting. The predecessor comparison uses saturating subtraction. -/
def enter (applied genesis target : UInt64) : Option Slot → Action
  | some (.ready c) =>
    if !c.epoch.contains target ||
        (genesis < c.epoch.first && applied.toNat < c.epoch.first.toNat - 1) then
      .wait
    else .enter target 0 c
  | _ => .wait

def resume (s : State) (genesis height : UInt64) (awaiting : Bool) : Result :=
  let target := sat s.tip.height 1
  ⟨sat s.applied 2 == sat s.tip.height 2,
   if awaiting then enter s.applied genesis target (s.slots target)
   else if sat s.applied 1 = height then .maybeExecute else .idle⟩

/-- Rejection exits before either callback. -/
def callback (hd : Headers) (valid : Config → Bool) (s : State) (e : AppliedNotice.Event)
    (genesis height : UInt64) (awaiting : Bool) : Option Result :=
  (consume hd valid s e).map fun xs => resume (publish s e (some xs)) genesis height awaiting

variable {hd : Headers} {valid : Config → Bool} {s : State} {e : AppliedNotice.Event} {xs : List (UInt64 × Slot)}
  {g r : UInt64} {n l : Config}

theorem callback_iff {a result} : callback hd valid s e g r a = some result ↔
    ∃ ys, consume hd valid s e = some ys ∧ resume (publish s e (some ys)) g r a = result := by
  simp [callback]

theorem enters_iff {a target : UInt64} {slot : Option Slot} :
    enter a g target slot = .enter target 0 n ↔
      slot = some (.ready n) ∧ Covers n.epoch target ∧
      (g < n.epoch.first → n.epoch.first.toNat ≤ a.toNat + 1) := by
  cases slot with
  | none => simp [enter]
  | some slot =>
    cases slot with
    | pending => simp [enter]
    | ready c =>
      simp [enter,Epoch.contains,Covers]
      split <;> simp_all <;> grind

private theorem ready {a target : UInt64} (cover : Covers n.epoch target)
    (parent : n.epoch.first.toNat ≤ a.toNat + 1) :
    enter a g target (some (.ready n)) = .enter target 0 n :=
  enters_iff.mpr ⟨rfl,cover,fun _ => parent⟩

/-- The only possible placements follow from authenticating the notice.
Both placements retain the two slots needed for the next entry decision. -/
theorem placement (ok : consume hd valid s e = some xs) :
    Plan valid s.slots e.height (hd.epoch e.header) e.config ∧ xs = writes e.height e.config ∧
    (s.tip.height = e.height ∨ s.tip.height.toNat = e.height.toNat + 1) := by
  obtain ⟨_,hh,_,committed,updates⟩ := accepted.mp ok
  rw [hh] at updates
  obtain ⟨plan,eq⟩ := updates_iff.mp updates
  refine ⟨plan,eq,?_⟩
  rcases (committed_iff ..).mp committed with ⟨same,_⟩ | ⟨prev,_⟩
  · exact .inl same.symm
  · exact .inr prev.symm

/-- The target really advances, and satisfies the debug assertion in
enter_height even when the notice was for the parent of the current tip. -/
theorem targetBounds (ok : consume hd valid s e = some xs) :
    (sat s.tip.height 1).toNat = s.tip.height.toNat + 1 ∧
    sat s.tip.height 1 ≤ sat e.height 2 := by
  obtain ⟨⟨fits,_⟩,_,pos⟩ := placement ok
  rw [UInt64.le_iff_toNat_le,sat_nat,sat_nat]
  rcases pos with eq | eq
  · rw [eq]; omega
  · omega

/-- At the top of the height range the two saturating sums can coincide
even for a parent notice. No checked application can exceed this case. -/
theorem anchor_iff {a} (ok : consume hd valid s e = some xs) :
    (resume (publish s e (some xs)) g r a).anchor = true ↔
      s.tip.height = e.height ∨ e.height.toNat + 2 = 2^64 - 1 := by
  obtain ⟨⟨fits,_⟩,_,pos⟩ := placement ok
  change (sat e.height 2 == sat s.tip.height 2) = true ↔ _
  rw [beq_iff_eq,← UInt64.toNat_inj,sat_nat,sat_nat,← UInt64.toNat_inj]
  rcases pos with eq | eq
  · rw [eq]; simp
  · omega

/-- If check_anchoring reaches its lookup, it reads the slot supplied by the
notice. A pending slot makes its config lookup fail. The call alone does
not establish a probe quorum or anchor any key. -/
theorem anchorSlot {a} (ok : consume hd valid s e = some xs)
    (called : (resume (publish s e (some xs)) g r a).anchor = true) :
    (publish s e (some xs)).slots (sat s.tip.height 2) = some (laterSlot e.config) := by
  obtain ⟨p,rfl,pos⟩ := placement ok
  have same : sat e.height 2 = sat s.tip.height 2 := beq_iff_eq.mp called
  have later : sat e.height 2 = laterHeight e.height := by
    rw [← UInt64.toNat_inj,sat_nat,(indices p.1).2]
    have := p.1
    omega
  rw [← same,later]
  apply p.later
  rcases pos with eq | eq <;> rw [eq] <;> omega

theorem current (ok : consume hd valid s e = some xs) (pos : s.tip.height = e.height) :
    resume (publish s e (some xs)) g r true =
      ⟨true, enter e.height g (nextHeight e.height) (nextSlot s.slots e.height e.config)⟩ := by
  have target := (targetBounds ok).1
  obtain ⟨p,rfl,_⟩ := placement ok
  have eq : sat s.tip.height 1 = nextHeight e.height := by
    rw [← UInt64.toNat_inj,target,pos,(indices p.1).1]
  simp [resume,publish,eq,p.next (tip := s.tip.height) (by rw [pos]; omega)]
  simp [pos]

theorem parent (ok : consume hd valid s e = some xs)
    (pos : s.tip.height.toNat = e.height.toNat + 1) :
    (resume (publish s e (some xs)) g r true).action =
      enter e.height g (laterHeight e.height) (some (laterSlot e.config)) := by
  have target := (targetBounds ok).1
  obtain ⟨p,rfl,_⟩ := placement ok
  have eq : sat s.tip.height 1 = laterHeight e.height := by
    rw [← UInt64.toNat_inj,target,pos,(indices p.1).2]
  simp [resume,publish,eq,p.later (tip := s.tip.height) (by omega)]

theorem boundaryCurrent (ok : consume hd valid s e = some xs)
    (pos : s.tip.height = e.height) (out : e.config = .boundary n l) :
    (resume (publish s e (some xs)) g r true).action = .enter (nextHeight e.height) 0 n := by
  obtain ⟨_,_,_,_,_,schedule⟩ := (placement ok).1
  rw [out] at schedule
  rw [current ok pos,out]
  obtain ⟨last,succ,cover,_⟩ := schedule
  apply ready cover
  simp [← succ.2.1,last]

theorem boundaryParent (ok : consume hd valid s e = some xs)
    (pos : s.tip.height.toNat = e.height.toNat + 1) (out : e.config = .boundary n l) :
    (resume (publish s e (some xs)) g r true).action = .enter (laterHeight e.height) 0 l := by
  obtain ⟨_,_,_,_,_,schedule⟩ := (placement ok).1
  rw [out] at schedule
  rw [parent ok pos,out]
  obtain ⟨last,succ,_,same,cover,_⟩ := schedule
  apply ready cover
  simp [same.1,← succ.2.1,last]

theorem readyParent (ok : consume hd valid s e = some xs)
    (pos : s.tip.height.toNat = e.height.toNat + 1) (out : e.config = .continuation (.ready l)) :
    (resume (publish s e (some xs)) g r true).action = .enter (laterHeight e.height) 0 l := by
  obtain ⟨_,_,_,_,covered,schedule⟩ := (placement ok).1
  rw [out] at schedule
  rw [parent ok pos,out]
  obtain ⟨_,cover,same,_⟩ := schedule
  apply ready (same.1.symm ▸ cover)
  rw [same.1]
  exact Nat.le_trans (UInt64.le_iff_toNat_le.mp covered.1) (Nat.le_succ _)

theorem pendingParent {b id} (ok : consume hd valid s e = some xs)
    (pos : s.tip.height.toNat = e.height.toNat + 1)
    (out : e.config = .continuation (.pending b id)) :
    (resume (publish s e (some xs)) g r true).action = .wait := by
  rw [parent ok pos,out]
  rfl

theorem active (ok : consume hd valid s e = some xs) :
    (resume (publish s e (some xs)) g r false).action =
      if e.height.toNat + 1 = r.toNat then .maybeExecute else .idle := by
  have fits := (placement ok).1.1
  have next : sat e.height 1 = r ↔ e.height.toNat + 1 = r.toNat := by
    rw [← UInt64.toNat_inj,sat_nat,Nat.min_eq_right (by omega)]
  simp [resume,publish,next]

/-- Entry repeats the same pruning floor. This second retain cannot remove
either the newly active configuration or any other published slot. -/
theorem entryPrune : TipWindow.prune (publish s e (some xs)) = publish s e (some xs) := by
  simp only [TipWindow.prune,publish]
  congr 1
  funext i
  simp [install]
  omega

inductive Cached where
  | absent | valid | invalid | pending | retryAt
  deriving DecidableEq

inductive Dispatch where
  | none
  | request (block : Nat) (attempt : UInt32)
  | outcome (block : Nat)
  deriving DecidableEq

/-- Project the held proposal, body availability, cache entry and first
body time. A pending request or scheduled retry must not be duplicated. -/
def maybeExecute (applied height : UInt64) (tipExecuted : Bool) (proposal : Option Nat)
    (hasBody : Nat → Bool) (cache : Nat → Cached) (seen : Option UInt64) (now : UInt64) :
    Option UInt64 × Dispatch :=
  match proposal with
  | none => (seen,.none)
  | some block =>
    if !hasBody block then (seen,.none)
    else
      let first := some (seen.getD now)
      if sat applied 1 ≥ height || tipExecuted then
        match cache block with
        | .absent => (first,.request block 0)
        | .valid | .invalid => (first,.outcome block)
        | .pending | .retryAt => (first,.none)
      else (first,.none)

/-- An active callback on a held body always clears the parent-readiness
guard. Whether it issues work depends on the cache, even for a speculative tip. -/
theorem activeDispatch {block : Nat} {hasBody : Nat → Bool}
    {result : Result} (ok : callback hd valid s e g r false = some result)
    (called : result.action = .maybeExecute)
    (held : hasBody block = true) (executed cache seen now) :
    maybeExecute e.height r executed (some block) hasBody cache seen now =
      (some (seen.getD now), match cache block with
        | .absent => .request block 0
        | .valid | .invalid => .outcome block
        | .pending | .retryAt => .none) := by
  obtain ⟨_,_,rfl⟩ := callback_iff.mp ok
  have eq : sat e.height 1 = r := by simpa [resume,publish] using called
  cases c : cache block <;> simp [maybeExecute,held,eq,c]

/-- Every newly entered round uses an installed and covering authority.
The entry cannot skip a height, start above view zero, or use a future
epoch before the required predecessor has applied. -/
theorem entered {a target view} (ok : consume hd valid s e = some xs)
    (started : (resume (publish s e (some xs)) g r a).action = .enter target view n) :
    a = true ∧ target.toNat = s.tip.height.toNat + 1 ∧ view = 0 ∧
    (TipWindow.prune (publish s e (some xs))).slots target = some (.ready n) ∧
    Covers n.epoch target ∧ (g < n.epoch.first → n.epoch.first.toNat ≤ e.height.toNat + 1) := by
  rw [entryPrune]
  cases a with
  | false =>
    rw [active ok] at started
    split at started <;> contradiction
  | true =>
    change enter e.height g (sat s.tip.height 1)
      ((publish s e (some xs)).slots (sat s.tip.height 1)) = .enter target view n at started
    have shape : sat s.tip.height 1 = target ∧ (0 : UInt64) = view := by
      unfold enter at started
      split at started
      · split at started <;> simp_all
      · contradiction
    obtain ⟨rfl,rfl⟩ := shape
    exact ⟨rfl,(targetBounds ok).1,rfl,enters_iff.mp started⟩

/-- Two successive deliveries at an unchanged tip. The parent reserves the
first new-epoch slot and keeps the node waiting. The tip header then
authenticates the boundary. Its second new slot must be vacant by the old
window bound. Neither success of the second notice nor readiness of the
reserved slot is a premise. -/
theorem pendingThenBoundary {b id} {old last : Config} {header : Nat}
    (ok : consume hd valid s e = some xs) (window : TipWindow.Horizon s)
    (pos : s.tip.height.toNat = e.height.toNat + 1)
    (out : e.config = .continuation (.pending b id))
    (here : s.slots e.height = some (.ready old))
    (there : s.slots s.tip.height = some (.ready last)) (same : last.epoch = old.epoch)
    (room : e.height.toNat + 3 < 2^64) (succ : Successor n last) (authority : Same l n)
    (vn : valid n = true) (vl : valid l = true)
    (height : hd.height header = s.tip.height) (hash : hd.hash header = s.tip.hash)
    (epoch : hd.epoch header = last.epoch.id) :
    (resume (publish s e (some xs)) g r true).action = .wait ∧
    callback hd valid (publish s e (some xs)) ⟨s.tip.height,s.tip.hash,header,.boundary n l⟩
      g r true = some ⟨true,.enter (laterHeight e.height) 0 n⟩ := by
  refine ⟨pendingParent ok pos out,?_⟩
  obtain ⟨p,rfl,_⟩ := placement ok
  have one := (indices p.1).1
  have tip : s.tip.height = nextHeight e.height := UInt64.toNat_inj.mp (by omega)
  have fits : s.tip.height.toNat + 2 < 2^64 := by omega
  obtain ⟨two,three⟩ := indices fits
  have common : nextHeight s.tip.height = laterHeight e.height :=
    UInt64.toNat_inj.mp (by have := (indices p.1).2; omega)
  have vacant : s.slots (laterHeight s.tip.height) = none := by
    have := (accepted.mp ok).1
    cases slot : s.slots (laterHeight s.tip.height) with
    | none => rfl
    | some c => have := window _ c slot; omega
  let next : AppliedNotice.Event := ⟨s.tip.height,s.tip.hash,header,.boundary n l⟩
  let post := publish s e (some (writes e.height e.config))
  have plan : Plan valid post.slots s.tip.height last.epoch.id (.boundary n l) := by
    change Plan valid (install s.tip.height s.slots (writes e.height e.config)) _ _ _
    rw [out] at p ⊢
    rw [tip] at there vacant ⊢
    exact p.handoff (by omega) here there same room succ authority vn vl (by rw [vacant]; trivial)
  have success : consume hd valid post next = some (writes next.height next.config) := by
    refine accepted.mpr ⟨pos,height,hash,(committed_iff ..).mpr (.inl ⟨rfl,rfl⟩),?_⟩
    simp only [next,height,epoch]
    exact plan.allowed
  refine callback_iff.mpr ⟨_,success,?_⟩
  have start := boundaryCurrent (g := g) (r := r) (n := n) (l := l) success rfl rfl
  rw [← common]
  change resume (publish post next (some (writes next.height next.config))) g r true = _
  rw [current success rfl] at start ⊢
  exact congrArg (Result.mk true) start

private def cfg : Config := ⟨⟨⟨3,17⟩,1,0,10,12,42⟩,[0,1,2,3],0⟩

example : enter 8 1 10 (some (.ready cfg)) = .wait := by decide
example : enter 9 1 10 (some (.ready cfg)) = .enter 10 0 cfg := by decide
example : enter 8 10 10 (some (.ready cfg)) = .enter 10 0 cfg := by decide
example : enter 12 1 13 (some (.ready cfg)) = .wait := by decide
example : enter 9 1 10 (some (.pending 9 cfg.epoch.id)) = .wait := by decide
example : sat (UInt64.ofNat (2^64-3)) 2 = sat (UInt64.ofNat (2^64-2)) 2 := by decide
example : maybeExecute 9 10 false (some 3) (fun _ => false) (fun _ => .absent) none 30 =
    (none,.none) := by decide
example : maybeExecute 9 10 false (some 3) (fun _ => true) (fun _ => .absent) none 30 =
    (some 30,.request 3 0) := by decide
example : maybeExecute 9 10 false (some 3) (fun _ => true) (fun _ => .retryAt) (some 10) 30 =
    (some 10,.none) := by decide

/-- Reviewed callback and callee bodies. The projection stops at dispatch
and at the entry checkpoint before recovery. -/
def rustRules : List (String × String) := [
  ("noticeResume", "#[cfg(not(sumeragi_mutation = \"ME6\"))]
    if a.saturating_add(2) == self.tip.height.saturating_add(2) {
    self.check_anchoring();
    }
    if self.awaiting {
    let next = self.tip.height.saturating_add(1);
    if self.config(next).is_some() {
    self.enter_height(next, true);
    }
    } else if a.saturating_add(1) == self.height {
    self.maybe_execute();
    }"),
  ("enterHeight", "pub(super) fn enter_height(&mut self, new_h: u64, late: bool) {
    let Some(cfg) = self.config(new_h).cloned() else {
    self.awaiting = true;
    return;
    };
    if !cfg.epoch.contains(new_h)
    || (cfg.epoch.first_height > self.genesis
    && self.applied < cfg.epoch.first_height.saturating_sub(1))
    {
    self.awaiting = true;
    return;
    }
    debug_assert!(
    new_h <= self.applied.saturating_add(2),
    \"entering height {new_h} with applied {}\",
    self.applied
    );
    let reconstructed;
    let parent = if self.topo.height() == self.tip.height {
    Some(&self.topo)
    } else {
    reconstructed = self.topology_of(self.tip.height);
    reconstructed.as_ref()
    };
    self.hint = parent.map_or(0, |p| initial_stage(p, self.tip.commit_qc.as_ref()));
    self.awaiting = false;
    self.height = new_h;
    self.view = 0;
    self.reset_view();
    self.late_entry = late;
    self.timeout_view = None;
    self.proposal = None;
    self.mine = Mine::default();
    self.control_received.clear();
    self.answered.clear();
    self.votes = Pools::new(cfg.committee.n());
    self.timeouts = vec![None; cfg.committee.n()];
    self.high_pqc = None;
    self.high_tc = None;
    self.exec.clear();
    self.cert_cache.reset(4 * cfg.committee.n());
    self.reported.clear();
    self.cfg = cfg;
    if let Some(topo) = self.topology_of(new_h) {
    self.topo = topo;
    }
    self.rnd = self.topo.round(0);
    self.update_t_max();
    let floor = self.tip.height.saturating_sub(1);
    self.configs.retain(|height, _| *height >= floor);
    self.prune_probe();
    self.select_keys();
    self.prune_bodies();
    let restore = self.take_restore();
    if self.halted.is_some() {
    return;
    }
    match restore {
    Some(record) => self.restore_round(record),
    None => self.propose(),
    }
    }"),
  ("checkAnchoring", "pub(super) fn check_anchoring(&mut self) {
    if !self.any_unanchored() {
    return;
    }
    let t = self.tip.height;
    let Some(next) = self.config(t.saturating_add(2)) else {
    return;
    };
    if self.probe_epoch != Some(next.epoch.id) {
    return;
    }
    let keys: Vec<PublicKey> = self.keys.iter().map(|k| k.pk.clone()).collect();
    if !safety::anchored(&next.committee, |k| keys.contains(k), &self.probe, t) {
    return;
    }
    let abstain_below = t.saturating_add(3);
    for key in &mut self.keys {
    if key.unanchored {
    key.unanchored = false;
    key.abstain_below = key.abstain_below.max(abstain_below);
    }
    }
    self.probe.clear();
    }"),
  ("maybeExecute", "pub(super) fn maybe_execute(&mut self) {
    let Some(bh) = self.proposal.as_ref().map(|held| held.bh) else {
    return;
    };
    if !self.blocks.contains_key(&bh) {
    return;
    }
    if self.t_body.is_none() {
    self.t_body = Some(self.now);
    }
    let parent_ready = self.applied.saturating_add(1) >= self.height || self.tip.exec_ok;
    if !parent_ready {
    return;
    }
    match self.exec.get(&bh) {
    None => self.request_exec(bh, 0),
    Some(ExecState::Valid { .. } | ExecState::Invalid) => self.on_outcome(bh),
    Some(ExecState::Pending { .. } | ExecState::RetryAt { .. }) => {}
    }
    }")]

end Sumeragi.HeightResume
