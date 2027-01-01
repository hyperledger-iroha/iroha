import Sumeragi.AppliedNotice
import Sumeragi.KuraReopen
import Sumeragi.ExecutorPublication
import Sumeragi.ExecutorPrepare

/-! Strict global startup replay after a process crash. The installed anchor
is either the re-executed genesis or an authenticated restored State. Only
the logical certified prefix is recorded. Re-execution can repeat physical
work after a crash. Receipt delivery and external notifications are outside
this prefix. A stable Kura reader and a consistent anchor are premises. -/
namespace Sumeragi.CrashApplication

structure Block where
  body : KuraAppend.Body
  qc : VotePool.QC
  /-- Iroha block hash in the Kura marker. The Core block hash is in the QC. -/
  kuraHash : Nat
  deriving DecidableEq, Repr

/-- One call to replay, or the observed result of a checkpoint deferral and
writer step. A stopped finite observation supplies no successful completion. -/
inductive Call where
  | completed (prepared : Option Nat) (published retired : Bool)
  | checkpointPending (stepped : Bool)
  | checkpointFull (stepped : Bool)
  | failed
  deriving DecidableEq, Repr

def calls (b : Block) (writer : Bool) : List Call → Bool
  | [] => false
  | .completed result published retired :: _ =>
    result == some b.qc.fields.value.result && published && retired
  | .checkpointPending ok :: rest | .checkpointFull ok :: rest =>
    writer && ok && calls b writer rest
  | .failed :: _ => false

/-- Link the final historical call to the ordinary preparation and publication
functions. Retirement is the observed successful kernel/worker return after
the native tip and original staged frame checks. -/
def completedCall (b : Block) (i : ExecutorPrepare.Inputs) (s : ExecutorPrepare.State)
    (o : ExecutorPublication.Owner) (phase : ExecutorPublication.Phase)
    (publication : ExecutorPublication.Inputs) (retired : Bool) : Call :=
  let prepared := (ExecutorPrepare.prepare {i with origin := true} s b.body b.qc).reply
  let result := match prepared with | .ok value => value | _ => none
  let published := match (ExecutorPublication.commit o phase publication
    (ExecutorPublication.decision b.body b.qc)).reply with | .ok _ => true | _ => false
  .completed result published retired

theorem historical {b i s o phase pub live cert cfg}
    (ready : ExecutorPrepare.Fresh {i with origin := true} s b.body b.qc live cert)
    (published : (ExecutorPublication.commit o phase pub
      (ExecutorPublication.decision b.body b.qc)).reply = .ok cfg) :
    calls b writer [completedCall b i s o phase pub true] = true := by
  simp [completedCall,calls,(ExecutorPrepare.freshProgress ready).1,published]

theorem diverged {b i s o phase pub live}
    (executed : ExecutorPrepare.Executed {i with origin := true} s b.body b.qc live)
    (wrong : live.result ≠ b.qc.fields.value.result) :
    calls b writer (completedCall b i s o phase pub retired :: rest) = false := by
  simp [completedCall,calls,ExecutorPrepare.mismatch executed wrong,wrong]

def retryable (writer : Bool) : Call → Prop
  | .checkpointPending true | .checkpointFull true => writer = true
  | _ => False

theorem calls_iff (b writer xs) : calls b writer xs = true ↔
    ∃ before after, xs = before ++ .completed (some b.qc.fields.value.result) true true :: after ∧
      ∀ c ∈ before, retryable writer c := by
  induction xs with
  | nil => simp [calls]
  | cons x xs ih =>
    constructor
    · intro ok
      cases x with
      | completed r p t =>
        simp [calls] at ok
        exact ⟨[],xs,by simp [ok.1.1,ok.1.2,ok.2],by simp⟩
      | failed => simp [calls] at ok
      | checkpointPending step | checkpointFull step =>
        have ok' : (writer && step && calls b writer xs) = true := ok
        simp only [Bool.and_eq_true] at ok'
        obtain ⟨⟨rfl,rfl⟩,next⟩ := ok'
        obtain ⟨before,after,eq,all⟩ := ih.mp next
        exact ⟨_ :: before,after,by rw [eq]; rfl,by simp_all [retryable]⟩
    · rintro ⟨before,after,eq,all⟩
      cases before with
      | nil => cases eq; simp [calls]
      | cons y ys =>
        simp only [List.cons_append,List.cons.injEq] at eq
        obtain ⟨rfl,rfl⟩ := eq
        have go := ih.mpr ⟨ys,after,rfl,fun _ mem => all _ (List.mem_cons_of_mem _ mem)⟩
        have h := all _ (List.mem_cons_self ..)
        cases x with
        | completed | failed => contradiction
        | checkpointPending step | checkpointFull step =>
          cases step <;> simp_all [retryable,calls]

structure Inputs where
  reopened : KuraReopen.Inputs
  path : KuraReopen.Path
  /-- Checked history boundary, genesis identity or authenticated snapshot,
  original native tip, replay resources and State/Kura ownership. -/
  anchorOk : Bool
  read : Nat → Option Block
  attempts : Block → List Call
  writer : Bool
  /-- A writer must complete its post-replay step for this height. -/
  afterBlock : Nat → Bool
  archive : Bool
  stateRoot : Bool
  window : Bool

/-- Replay enumerates the inclusive Rust range. The loop is empty when its
first height exceeds the marker. Keep the saturation at the u64 limit. -/
def first (restored : Nat) := min ((2:Nat)^64 - 1) (max restored 1 + 1)
def length (restored stored : Nat) := stored + 1 - first restored

def walk (i : Inputs) (next : Nat) : Nat → Option (List Block)
  | 0 => some []
  | n+1 => do
    let b ← i.read next
    if calls b i.writer (i.attempts b) && (!i.writer || i.afterBlock next) then
      let rest ← walk i (next+1) n
      return b :: rest
    else none

/-- Every height was read at its requested index with the same body and QC.
The reader supplies authenticated frames and may refuse a read. -/
inductive Served (i : Inputs) : Nat → List Block → Prop where
  | done (next) : Served i next []
  | step {next b bs} (read : i.read next = some b)
      (complete : calls b i.writer (i.attempts b) = true)
      (checkpoint : i.writer = true → i.afterBlock next = true)
      (rest : Served i (next+1) bs) : Served i next (b :: bs)

theorem walk_iff (i next n xs) : walk i next n = some xs ↔ xs.length = n ∧ Served i next xs := by
  induction n generalizing next xs with
  | zero =>
    cases xs <;> simp [walk,Served.done]
  | succ n ih =>
    constructor
    · intro out
      cases rd : i.read next with
      | none => simp [walk,rd] at out
      | some b =>
        by_cases ok : calls b i.writer (i.attempts b) = true
        · by_cases ck : (!i.writer || i.afterBlock next) = true
          · cases tail : walk i (next+1) n with
            | none => simp [walk,rd,ck,tail] at out
            | some bs =>
              simp [walk,rd,ok,ck,tail] at out
              subst xs
              obtain ⟨len,done⟩ := (ih ..).mp tail
              exact ⟨by simp [len],.step rd ok (by intro w; simpa [w] using ck) done⟩
          · simp [walk,rd,ck] at out
        · simp [walk,rd,ok] at out
    · rintro ⟨len,service⟩
      cases service with
      | done => simp at len
      | @step _ b bs rd ok checkpoint rest =>
        have ck : (!i.writer || i.afterBlock next) = true := by cases eq : i.writer <;> simp_all
        simp only [List.length_cons,Nat.add_right_cancel_iff] at len
        simp [walk,rd,ok,ck,(ih ..).mpr ⟨len,rest⟩]

structure Anchor where
  /-- Height of the common signed genesis or authenticated checkpoint. -/
  base : Nat
  /-- Logical certified blocks restored above that base. -/
  blocks : List Block

def Anchor.height (a : Anchor) := a.base + a.blocks.length

def Admitted (i : Inputs) : Prop :=
  (KuraReopen.run i.reopened (KuraReopen.program i.path)).2 = true ∧ i.anchorOk = true ∧
  i.archive = true ∧ i.stateRoot = true ∧ i.window = true

def recover (i : Inputs) (a : Anchor) : Option (List Block) := do
  if !(KuraReopen.run i.reopened (KuraReopen.program i.path)).2 || !i.anchorOk then none else
  let suffix ← walk i (first a.height) (length a.height i.reopened.marker.count)
  if i.archive && i.stateRoot && i.window then some (a.blocks ++ suffix) else none

theorem recovered_iff (i a xs) : recover i a = some xs ↔ Admitted i ∧
    ∃ suffix, xs = a.blocks ++ suffix ∧ suffix.length = length a.height i.reopened.marker.count ∧
      Served i (first a.height) suffix := by
  simp only [← walk_iff]
  unfold recover Admitted
  generalize walk i (first a.height) (length a.height i.reopened.marker.count) = out
  cases (KuraReopen.run i.reopened (KuraReopen.program i.path)).2 <;> cases i.anchorOk <;>
    cases i.archive <;> cases i.stateRoot <;> cases i.window <;>
    cases out <;> simp [eq_comm (a := xs)]

theorem exactPrefix {i a suffix} (ok : Admitted i) (served : Served i (a.height+1) suffix)
    (genesis : 1 ≤ a.height) (room : a.height < 2^64-1)
    (marker : i.reopened.marker.count = a.height + suffix.length) :
    recover i a = some (a.blocks ++ suffix) := by
  have next : first a.height = a.height+1 := by unfold first; omega
  apply (recovered_iff ..).mpr
  exact ⟨ok,suffix,rfl,by unfold length; rw [next,marker]; omega,next ▸ served⟩

/-- After a new process restores this resulting durable prefix, all earlier
notices have lost their authority. A second successful startup makes zero
worker calls for those blocks, regardless of its provider or prior queue. -/
theorem restartAgain {i a xs} (firstRun : recover i a = some xs) (consistent : 1 ≤ a.height ∧
    a.height ≤ i.reopened.marker.count ∧ i.reopened.marker.count < 2^64-1)
    (i' : Inputs) (same : i'.reopened.marker.count = i.reopened.marker.count)
    (ok : Admitted i') :
    recover i' ⟨a.base,xs⟩ = some xs ∧
    length (a.base+xs.length) i'.reopened.marker.count = 0 := by
  obtain ⟨_,bs,rfl,sz,_⟩ := (recovered_iff ..).mp firstRun
  have firstEq : first a.height = a.height+1 := by unfold first; omega
  unfold length at sz
  rw [firstEq] at sz
  have height : (⟨a.base,a.blocks ++ bs⟩ : Anchor).height = i.reopened.marker.count := by
    simp [Anchor.height] at *
    omega
  have firstEq' : first i.reopened.marker.count = i.reopened.marker.count+1 := by unfold first; omega
  have count : length (a.base+(a.blocks ++ bs).length) i'.reopened.marker.count = 0 := by
    change length (Anchor.height ⟨a.base,a.blocks ++ bs⟩) _ = _
    simp [length,height,same,firstEq']
  refine ⟨?_,count⟩
  apply (recovered_iff ..).mpr
  exact ⟨ok,[],by simp,count.symm, .done _⟩

/-- The loop advances strictly between successful worker completions.
The block returned at position j came from Kura's (start+j) read. -/
theorem Served.atIndex {i start xs} (served : Served i start xs) {j : Nat} {b : Block}
    (atPos : xs[j]? = some b) : i.read (start+j) = some b := by
  induction served generalizing j with
  | done => simp at atPos
  | @step start first rest rd ok ck more ih =>
    cases j with
    | zero => simpa using rd.trans (by simpa using atPos)
    | succ k =>
      simpa [Nat.add_assoc,Nat.add_comm,Nat.add_left_comm] using ih (j := k) (by simpa using atPos)

theorem Served.uniqueHeight {i start xs} (served : Served i start xs)
    (reader : ∀ height b, i.read height = some b → b.body.header.height.toNat = height)
    {j k : Nat} {b c : Block} (left : xs[j]? = some b) (right : xs[k]? = some c)
    (same : b.body.header.height = c.body.header.height) : j = k := by
  have l := reader _ _ (served.atIndex left)
  have r := reader _ _ (served.atIndex right)
  rw [same] at l
  omega

/-- The scheduler starts with the block-store tip height. Core checks the
same watermark before publishing any re-delivered BlockApplied. -/
theorem priorNoticeRefused {i a xs} (replay : recover i a = some xs)
    (bounds : 1 ≤ a.height ∧ a.height ≤ i.reopened.marker.count ∧ a.height < 2^64-1)
    {s : AppliedNotice.State} (startup : s.applied.toNat = a.base + xs.length)
    (e : AppliedNotice.Event) (old : e.height.toNat ≤ i.reopened.marker.count) :
    AppliedNotice.consume hd valid s e = none := by
  obtain ⟨_,bs,rfl,sz,_⟩ := (recovered_iff ..).mp replay
  have next : first a.height = a.height+1 := by unfold first; omega
  unfold length at sz
  rw [next] at sz
  cases accepted : AppliedNotice.consume hd valid s e with
  | none => rfl
  | some changes =>
    have advanced := (AppliedNotice.accepted.mp accepted).1
    simp only [Anchor.height,List.length_append] at *
    omega

/-- The storage cut names the marker actually recovered. A crash during
marker publication can land on either side. A visible State can still
restart from an older authenticated image. -/
inductive Cut where
  | priorMarker | durable | visible | notified
  deriving DecidableEq, Repr

def onDisk (point : Cut) (b : Block) : List Block :=
  match point with | .priorMarker => [] | _ => [b]

def image (point : Cut) (saved : Bool) (a : Anchor) (b : Block) : Anchor :=
  match point, saved with
  | .visible,true | .notified,true => {a with blocks := a.blocks ++ [b]}
  | _,_ => a

def missing (point : Cut) (saved : Bool) (b : Block) : List Block :=
  match point,saved with
  | .priorMarker,_ | .visible,true | .notified,true => []
  | _,_ => [b]

theorem splitCut (point saved a b) :
    (image point saved a b).blocks ++ missing point saved b = a.blocks ++ onDisk point b := by
  cases point <;> cases saved <;> simp [image,missing,onDisk]

/-- Restart at any of the four cuts reconstructs exactly the selected durable
prefix. A restored State already containing the target skips it. A stale
image replays it once even when the old process consumed its notice.
The result names the original Kura hash independently of the Core block hash. -/
theorem acrossCut (point saved a b) (admitted : Admitted i)
    (genesis : 1 ≤ a.height) (room : a.height+1 < 2^64-1)
    (marker : i.reopened.marker.count = a.height + (onDisk point b).length)
    (bound : b ∈ onDisk point b → i.reopened.marker.tip = some b.kuraHash)
    (service : b ∈ missing point saved b →
      i.read (a.height+1) = some b ∧ calls b i.writer (i.attempts b) = true ∧
      (i.writer = true → i.afterBlock (a.height+1) = true)) :
    recover i (image point saved a b) = some (a.blocks ++ onDisk point b) ∧
    KuraReopen.Confirmed i.reopened ∧
    (b ∈ onDisk point b → i.reopened.observation.confirmed =
      some {i.reopened.marker with count := a.height+1, tip := some b.kuraHash}) := by
  refine ⟨?_,((KuraReopen.success_iff ..).mp admitted.1).1,?_⟩
  · rw [← splitCut point saved a b]
    apply exactPrefix admitted
    · cases point <;> cases saved <;> simp [missing,image] at service ⊢ <;>
        first | exact .done _ | exact .step service.1 service.2.1 service.2.2 (.done _)
    · cases point <;> cases saved <;> simp_all [image,Anchor.height] <;> omega
    · cases point <;> cases saved <;> simp_all [image,Anchor.height] <;> omega
    · cases point <;> cases saved <;> simp_all [image,Anchor.height,onDisk,missing] <;> omega
  · intro held
    have tip := bound held
    have count : i.reopened.marker.count = a.height+1 := by
      cases point <;> simp_all [onDisk]
    have confirmed := ((KuraReopen.success_iff ..).mp admitted.1).1.2.2
    rw [confirmed,← count,← tip]

/-- Reopen must complete the original confirmation and every terminal
barrier. Failures can leave partial physical work. They prohibit success. -/
theorem rejected (i : Inputs) (a : Anchor)
    (failure : ¬KuraReopen.Confirmed i.reopened ∨ i.anchorOk = false ∨
      i.archive = false ∨ i.stateRoot = false ∨ i.window = false) :
    recover i a = none := by
  cases out : recover i a with
  | none => rfl
  | some xs =>
    have ok := ((recovered_iff ..).mp out).1
    have seen := ((KuraReopen.success_iff ..).mp ok.1).1
    rcases ok with ⟨_,_,_,_,_⟩
    rcases failure with no | no | no | no | no <;> simp_all

private def block : Block :=
  let cfg : KuraAppend.Config := ⟨7,1,1,5,[0,1,2,3]⟩
  let header : KuraAppend.Header := ⟨11,31,2,1,2⟩
  let source : KuraAppend.Source := ⟨2,2,31,cfg⟩
  ⟨⟨⟨source,header,[2],[3]⟩,8,some 1,some 1⟩,⟨⟨.commit,2,1,2,0,⟨31,41⟩⟩,[1,2,3],59⟩,67⟩

private def testInputs (height : Nat) : Inputs :=
  let marker : KuraDurability.Marker := ⟨1,height,some (if height = 2 then block.kuraHash else 61)⟩
  let io : KuraDurability.MarkerIO :=
    ⟨true,⟨true,true,true,true,true⟩,true,true,some marker,some marker⟩
  ⟨⟨marker,io,true,true,true⟩,.clean,true,
    fun h => if h = 2 then some block else none,
    fun _ => [.checkpointFull true,.checkpointPending true,.completed (some 41) true true],
    true,fun _ => true,true,true,true⟩

/-- A before-marker crash, loss of the local notice, a late snapshot and
permanent failure at individual stages. Payload, certificate and both hash
names are kept in the recovered result. -/
example : let a : Anchor := ⟨1,[]⟩
    let i := testInputs 2
    recover (testInputs 1) a = some [] ∧
    recover i (image .durable false a block) = some [block] ∧
    recover i (image .visible false a block) = some [block] ∧
    recover {i with read := fun _ => none} (image .notified true a block) = some [block] ∧
    recover {i with writer := false} a = none ∧
    recover {i with attempts := fun _ => [.checkpointFull false,.completed (some 41) true true]} a = none ∧
    recover {i with attempts := fun _ => [.completed (some 42) true true]} a = none ∧
    recover {i with attempts := fun _ => [.completed (some 41) true false]} a = none ∧
    recover {i with stateRoot := false} (image .visible true a block) = none ∧
    recover {i with reopened.observation.directoryResynced := false} a = none := by decide

def rustRules : List (String × String) := [
  ("crashReplayRange", "let stored = blocks.height();
    for height in restored.max(GENESIS_HEIGHT).saturating_add(1)..=stored"),
  ("crashReplayPrepare", r#"let prepared = self.prepare_with_origin(block, qc, CommitTelemetryOrigin::HistoricalReplay);
    self.retire_append_result();"#),
  ("crashReplayResult", r#"match prepared? {
      Some(result) if result == qc.result => {}
      Some(_) => {
        return Err(PublicationError::Retryable(
          "replayed block diverges from its certified result".into(),
        ));
      }
      None => {
        return Err(PublicationError::Retryable(
          "replayed block no longer executes".into(),
        ));
      }
    }"#)
]

end Sumeragi.CrashApplication
