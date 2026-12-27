import Sumeragi.AppliedWindow

/-! The two-height configuration window bounds the distance between application
and installation. A delayed notice stays identifiable across other reducer
steps until its position in application order. The projection starts at the
checked startup tip, before any restart recommit. Each install is for the
consecutive configured height. Steps outside these fields stutter. -/
namespace Sumeragi.TipWindow
open AppliedNotice AppliedWindow CertifiedApply

def sat (h : UInt64) (n : Nat) : UInt64 := .ofNat (min (2^64-1) (h.toNat+n))

theorem sat_nat (h n) : (sat h n).toNat = min (2^64-1) (h.toNat+n) := by
  rw [sat,UInt64.toNat_ofNat',Nat.mod_eq_of_lt (by omega)]

def Horizon (s : State) : Prop :=
  ∀ i slot, s.slots i = some slot → i.toNat ≤ s.applied.toNat + 2

structure Bounded (s : State) : Prop where
  window : Horizon s
  lower : s.applied.toNat ≤ s.tip.height.toNat
  upper : s.tip.height.toNat ≤ s.applied.toNat + 2

/-- The upper bound is the actual saturating comparison in check_init. -/
theorem initial (tip : Tip) (slots : Window)
    (checked : ∀ i slot, slots i = some slot → i ≥ tip.height ∧ i ≤ sat tip.height 2) :
    Bounded ⟨tip.height,tip,slots⟩ := by
  refine ⟨?_,Nat.le_refl _,Nat.le_add_right _ _⟩
  intro i slot present
  have bound := UInt64.le_iff_toNat_le.mp (checked i slot present).2
  rw [sat_nat] at bound
  exact Nat.le_trans bound (Nat.min_le_right ..)

def afterCommit (s : State) (old : CommitInstall.Tip) (qc : VotePool.QC)
    (exec : Option CommitInstall.Execution) : State :=
  {s with tip := noticeTip (old.fromQC qc exec)}

def prune (s : State) : State :=
  {s with slots := fun i => if s.tip.height.toNat - 1 ≤ i.toNat then s.slots i else none}

/-- The ghost FIFO spans bodies, protected effects, workers and local notices.
Its front is consumed only on matching, accepted feedback. Count only those notices. A commit may arrive between any two notices.
Entry pruning can only remove slots. Rejected notices leave this projection
unchanged and halt normal service, which is required separately for progress. -/
inductive Run (start : State) (initialQueue : List VotePool.QC) :
    State → List VotePool.QC → Nat → Prop where
  | beginRun : Run start initialQueue start initialQueue 0
  | commit {s q k} (prior : Run start initialQueue s q k) (old : CommitInstall.Tip) (qc : VotePool.QC)
      (exec : Option CommitInstall.Execution) (cfg : Config)
      (same : noticeTip old = s.tip) (kind : qc.fields.kind = .commit)
      (next : old.height.toNat + 1 = qc.fields.height.toNat)
      (ready : s.slots qc.fields.height = some (.ready cfg)) :
      Run start initialQueue (afterCommit s old qc exec) (q ++ [qc]) k
  | applyNotice {s q k qc} (prior : Run start initialQueue s (qc :: q) k) (headers : Headers) (valid : Config → Bool)
      (e : AppliedNotice.Event) (xs : List (UInt64 × Slot))
      (height : e.height = qc.fields.height) (hash : e.blockHash = qc.fields.value.blockHash)
      (accepted : consume headers valid s e = some xs) :
      Run start initialQueue (publish s e (some xs)) q (k+1)
  | enter {s q k} (prior : Run start initialQueue s q k) : Run start initialQueue (prune s) q k

theorem Bounded.afterNotice {s hd valid e xs} (b : Bounded s)
    (ok : consume hd valid s e = some xs) : Bounded (publish s e (some xs)) := by
  obtain ⟨next,hh,_,committed,updates⟩ := accepted.mp ok
  rw [hh] at updates
  obtain ⟨plan,rfl⟩ := updates_iff.mp updates
  have below : e.height.toNat ≤ s.tip.height.toNat := by
    rcases (committed_iff ..).mp committed with ⟨same,_⟩ | ⟨parent,_⟩
    · rw [same]; exact Nat.le_refl _
    · omega
  refine ⟨?_,below,show s.tip.height.toNat ≤ e.height.toNat + 2 from by have := b.upper; omega⟩
  intro i slot present
  change install _ _ _ i = some slot at present
  rw [lookup] at present
  obtain ⟨n,l⟩ := indices plan.1
  change i.toNat ≤ e.height.toNat + 2
  split at present
  · split at present
    · subst i; omega
    · split at present
      · subst i; omega
      · have := b.window i slot present
        omega
  · contradiction

theorem Run.bounded {start init s q k} (r : Run start init s q k) (b : Bounded start) : Bounded s := by
  induction r with
  | beginRun => exact b
  | @commit s _ _ _ old qc exec cfg same kind next ready ih =>
    have height : old.height = s.tip.height := congrArg Tip.height same
    refine ⟨ih.window,?_,ih.window _ _ ready⟩
    change s.applied.toNat ≤ qc.fields.height.toNat
    rw [height] at next
    have := ih.lower
    omega
  | applyNotice _ _ _ _ _ _ _ ok ih => exact ih.afterNotice ok
  | enter _ ih =>
    refine ⟨?_,ih.lower,ih.upper⟩
    intro i slot present
    simp only [prune] at present
    split at present
    · exact ih.window i slot present
    · contradiction

theorem Run.count {start init s q k} (r : Run start init s q k) : s.applied.toNat = start.applied.toNat + k := by
  induction r with
  | beginRun => rfl
  | commit _ _ _ _ _ _ _ _ _ ih | enter _ ih => exact ih
  | applyNotice _ _ _ _ _ _ _ ok ih =>
    exact (accepted.mp ok).1.trans (by rw [ih,Nat.add_assoc])

/-- Every installation adds one outstanding result. Every accepted notice
removes one. A completed prefix therefore determines the next applied height. -/
theorem Run.balance {start init s q k} (r : Run start init s q k)
    (base : start.tip.height.toNat = start.applied.toNat + init.length) :
    s.tip.height.toNat = s.applied.toNat + q.length := by
  induction r with
  | beginRun => exact base
  | @commit s q _ _ old qc exec cfg same kind next ready ih =>
    have height : old.height = s.tip.height := congrArg Tip.height same
    change qc.fields.height.toNat = s.applied.toNat + (q ++ [qc]).length
    rw [height,ih] at next
    simp [← next,Nat.add_assoc]
  | @applyNotice s q _ _ _ _ _ e _ _ _ ok ih =>
    have next := (accepted.mp ok).1
    change s.tip.height.toNat = e.height.toNat + q.length
    rw [List.length_cons] at ih
    omega
  | enter _ ih => exact ih

/-- Younger installs cannot replace or reorder any surviving original entry. -/
theorem Run.suffix {start init s q k} (r : Run start init s q k) :
    ∃ later, q = init.drop k ++ later := by
  induction r with
  | beginRun => exact ⟨[],by simp⟩
  | commit _ _ qc _ _ _ _ _ _ ih =>
    obtain ⟨tail,eq⟩ := ih
    exact ⟨tail ++ [qc],by rw [eq,List.append_assoc]⟩
  | @applyNotice _ q k qc _ _ _ _ _ _ _ _ ih =>
    obtain ⟨tail,eq⟩ := ih
    rw [← List.drop_drop (i := 1) (j := k)]
    cases h : init.drop k with
    | nil => exact ⟨q,rfl⟩
    | cons x xs =>
      rw [h,List.cons_append,List.cons.injEq] at eq
      exact ⟨tail,eq.2⟩
  | enter _ ih => exact ih

/-- A configured successor cannot displace an unapplied grandparent.
Equality of the projected tip suffices even if execution bookkeeping changed. -/
private theorem stillLive {target old : CommitInstall.Tip} {qc : VotePool.QC}
    (exec : Option CommitInstall.Execution) (kind : qc.fields.kind = .commit)
    (next : old.height.toNat + 1 = qc.fields.height.toNat)
    (bound : qc.fields.height.toNat ≤ target.height.toNat + 1)
    (live : LiveTip target (noticeTip old)) :
    LiveTip target (noticeTip (old.fromQC qc exec)) := by
  generalize eq : noticeTip old = tip at live
  cases live with
  | current =>
    have height : old.height = target.height := congrArg Tip.height eq
    have hash : old.value.blockHash = target.value.blockHash := congrArg Tip.hash eq
    have same : noticeTip (old.fromQC qc exec) = noticeTip (target.fromQC qc exec) := by
      simp [noticeTip,CommitInstall.Tip.fromQC,hash]
    rw [same]
    exact .parent qc exec kind (height ▸ next)
  | parent child applied commit step =>
    have height : old.height = child.fields.height := congrArg Tip.height eq
    rw [height] at next
    omega

theorem Run.live {start init s q k} (r : Run start init s q k) (b : Bounded start)
    (target : CommitInstall.Tip) (atInstall : start.tip = noticeTip target)
    (pending : start.applied.toNat + k < target.height.toNat) : LiveTip target s.tip := by
  induction r with
  | beginRun => rw [atInstall]; exact .current
  | commit prior old qc exec cfg same kind next ready ih =>
    have bound := (prior.bounded b).window _ _ ready
    rw [prior.count] at bound
    exact stillLive exec kind next (by omega) (same.symm ▸ ih pending)
  | applyNotice _ _ _ _ _ _ _ _ ih => exact ih (by omega)
  | enter _ ih => exact ih pending

/-- Once the earlier notices have been accepted, both Core height tests follow.
There can be at most one earlier unapplied height at the installation cut. -/
theorem Run.front {start init s q k} (r : Run start init s q k) (b : Bounded start)
    (target : CommitInstall.Tip) (atInstall : start.tip = noticeTip target)
    (order : start.applied.toNat + k + 1 = target.height.toNat) :
    k ≤ 1 ∧ target.height.toNat = s.applied.toNat + 1 ∧ LiveTip target s.tip := by
  have upper := b.upper
  rw [atInstall] at upper
  change target.height.toNat ≤ start.applied.toNat + 2 at upper
  exact ⟨by omega,by rw [r.count,order],r.live b target atInstall (by omega)⟩

theorem Run.append {a b c qa qb qc m n} (left : Run a qa b qb m)
    (right : Run b qb c qc n) : Run a qa c qc (m+n) := by
  induction right with
  | beginRun => exact left
  | commit _ old cert exec cfg same kind next ready ih =>
    exact ih.commit old cert exec cfg same kind next ready
  | applyNotice _ hd v e xs height hash ok ih =>
    exact ih.applyNotice hd v e xs height hash ok
  | enter _ ih => exact ih.enter

/-- At installation the outstanding suffix ends in this QC. Service of
exactly the older notices exposes this occurrence even if more commits arrive. -/
theorem Run.headAfter {boot before installed live older rest m} {qc : VotePool.QC}
    (past : Run boot [] before older m)
    (base : boot.tip.height = boot.applied) (b : Bounded boot)
    (old : CommitInstall.Tip) (exec : Option CommitInstall.Execution) (cfg : Config)
    (same : noticeTip old = before.tip) (kind : qc.fields.kind = .commit)
    (next : old.height.toNat + 1 = qc.fields.height.toNat)
    (ready : before.slots qc.fields.height = some (.ready cfg))
    (cut : installed = afterCommit before old qc exec)
    (later : Run installed (older ++ [qc]) live rest older.length) :
    older.length ≤ 1 ∧ qc.fields.height.toNat = live.applied.toNat + 1 ∧
    LiveTip (old.fromQC qc exec) live.tip ∧ (∃ tail, rest = qc :: tail) ∧
    Run boot [] live rest (m + older.length) := by
  subst installed
  have installed := past.commit old qc exec cfg same kind next ready
  have balance := installed.balance (by simp [base])
  rw [List.length_append,List.length_singleton] at balance
  obtain ⟨small,step,anchor⟩ := later.front (installed.bounded b) (old.fromQC qc exec) rfl
    (by rw [Nat.add_assoc]; exact balance.symm)
  obtain ⟨tail,eq⟩ := later.suffix
  exact ⟨small,step,anchor,⟨tail,by simpa using eq⟩,installed.append later⟩

/-- Replaying a consumed notice cannot advance the watermark a second time. -/
theorem duplicate {s hd valid e xs} (ok : consume hd valid s e = some xs) :
    consume hd valid (publish s e (consume hd valid s e)) e = none := by
  rw [ok]
  cases again : consume hd valid (publish s e (some xs)) e with
  | none => rfl
  | some ys =>
    have impossible := (accepted.mp again).1
    change e.height.toNat = e.height.toNat + 1 at impossible
    omega

/-- Startup uses a unique key map. The list here is the keys of that map.
Other startup checks (in particular the actual epoch and committee) are
separate. Refuse duplicate input keys and arithmetic overflow. -/
def rangeOK (h : UInt64) (keys : List UInt64) (inputCount : Nat) : Bool :=
  keys.length == inputCount &&
  !(keys.any fun i => i < h || i > sat h 2) &&
  (ahead h 1).isSome && (ahead h 2).isSome

theorem checkedInitial {tip : Tip} {slots : Window} {keys count}
    (domain : ∀ i slot, slots i = some slot → i ∈ keys)
    (ok : rangeOK tip.height keys count = true) :
    Bounded ⟨tip.height,tip,slots⟩ := by
  apply initial
  intro i slot present
  simp only [rangeOK,Bool.and_eq_true,Bool.not_eq_true'] at ok
  have no := List.any_eq_false.mp ok.1.1.2 i (domain i slot present)
  simpa using no

theorem Bounded.noThird {s : State} (b : Bounded s) (i : UInt64)
    (far : s.applied.toNat + 2 < i.toNat) : s.slots i = none := by
  cases eq : s.slots i with
  | none => rfl
  | some slot => have := b.window i slot eq; omega

example : rangeOK 1 [1,2,3] 3 = true := rfl
example : rangeOK 1 [1,2,4] 3 = false := rfl
example : rangeOK 1 [0,2,3] 3 = false := rfl
example : rangeOK 1 [1,2,3] 4 = false := rfl
example : rangeOK 18446744073709551614 [] 0 = false := rfl

def rustRules : List (String × String) := [
  ("initialRange", r#"if configs.len() != init.configs.len() {
        return Err(InvalidInit("a configuration listed twice"));
    }
    if configs.keys().any(|height| *height < tip.height || *height > tip.height.saturating_add(2)) {
        return Err(InvalidInit(
            "a configuration for a height other than t, t + 1 and t + 2",
        ));
    }
    let (Some(next_height), Some(later_height)) =
        (tip.height.checked_add(1), tip.height.checked_add(2))
    else {
        return Err(InvalidInit("height overflow"));
    };"#),
  ("heightSlot", "fn config(&self, height: u64) -> Option<&HeightConfig> {
    self.configs.get(&height).and_then(crate::types::ConfigSlot::ready)
  }"),
  ("slotReady", "pub fn ready(&self) -> Option<&HeightConfig> {
    match self { Self::Ready(config) => Some(config), Self::PendingBoundary { .. } => None, }
  }")
]

end Sumeragi.TipWindow
