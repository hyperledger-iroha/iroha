import FastpqDeployReadProgram
import FastpqDeployAttemptOwner
import FastpqDeployDecodeCause

/-! Stateful decoder observations along a directory read. The interpreter
takes the actual reply at each occurrence, so a later refusal need not
match an earlier result at the same key. Snapshot agreement is required
only of the completed prefix, never of the refused occurrence or suffix.
TODO: construct these callbacks from the native storage iterator, decoder,
thread-local counters and retry owners. -/
namespace Fastpq.Security.DeployReadAttempt
open Iroha
open DeployReadProgram
open DeployDecodeCause (Reply reason Deferred)
open DeployAttemptOwner (Event Encode Guards Failure)
set_option maxHeartbeats 950000
set_option maxRecDepth 16384

abbrev Calls (σ : Type) := σ → String → σ × Reply

def gate (c : Calls σ) : Gate σ := fun s k =>
  let out := c s k
  (out.1,(reason out.2).map Deferred.owner)

/-- No snapshot value is substituted for a decoder reply here. -/
def play (c : Calls σ) (s : σ) : Program α → σ × Answer α
  | .finish r => (s,.completed r)
  | .request k _ next =>
    let out := c s k
    match DeployDecodeCause.read out.2 with
    | .record row => play c out.1 (next row)
    | .malformed => (out.1,.completed (.error .malformed))
    | .deferred o => (out.1,.deferred k o)

def Agrees (c : Calls σ) (s : σ) : List Entry → Prop
  | [] => True
  | (k,v)::es =>
    let out := c s k
    reason out.2 = none → DeployDecodeCause.read out.2 = v ∧ Agrees c out.1 es

theorem replay (c : Calls σ) (s : σ) (p : Program α) (seen : Agrees c s (path p)) :
    play c s p = run (gate c) s p := by
  induction p generalizing s with
  | finish => rfl
  | request k v next ih =>
    simp only [play,run,gate]
    cases h : reason (c s k).2 with
    | some d =>
      have stop : DeployDecodeCause.read (c s k).2 = .deferred d.owner :=
        DeployDecodeCause.deferred_iff.mpr ⟨d,h,rfl⟩
      rw [stop]
      rfl
    | none =>
      cases v <;> simp only [path,Agrees] at seen
      all_goals obtain ⟨eq,tail⟩ := seen h; rw [eq]
      all_goals first | rfl | exact ih _ _ tail

/-- Every stored read on a successful path yielded a record. -/
theorem records (p : Program α) {a} (ok : erase p = .ok a) :
    ∀ e ∈ path p, ∃ r, e.2 = .record r := by
  induction p with
  | finish => simp [path]
  | request k v next ih =>
    cases v with
    | record row => exact List.forall_mem_cons.mpr ⟨⟨row,rfl⟩,ih row ok⟩
    | _ => cases ok

def At (c : Calls σ) (s t : σ) (es : List Entry) (key : String) (o : Nat) :=
  ∃ xs row ys mid f observer err why,
    es = xs ++ (key,.record row) :: ys ∧ first (gate c) s xs = (mid,none) ∧
    c mid key = (t,.error f observer o err) ∧
    DeployDecodeCause.classify f observer err = some why

theorem cause (r : Reply) (o : Nat) :
    (reason r).map Deferred.owner = some o ↔
      ∃ f obs e why, r = .error f obs o e ∧ DeployDecodeCause.classify f obs e = some why := by
  cases r with
  | error f obs h e =>
    rw [DeployDecodeCause.decision]
    cases he : DeployDecodeCause.classify f obs e <;> simp
    all_goals grind
  | _ => simp [reason]

theorem exactStop (c : Calls σ) (s t : σ) (p : Program α) {a} (ok : erase p = .ok a) (k o) :
    run (gate c) s p = (t,.deferred k o) ↔ At c s t (path p) k o := by
  rw [stopped,prefix_iff]
  constructor
  · rintro ⟨xs,v,ys,u,eq,passed,h⟩
    obtain ⟨row,rfl⟩ := records p ok (k,v) (by rw [eq];simp)
    change ((c u k).1, ((reason (c u k).2).map Deferred.owner).orElse (fun _ => none)) =
      (t,some o) at h
    have h₁ := (Prod.mk.inj h).1
    have h₂ := (Prod.mk.inj h).2
    have idOpt (z : Option Nat) : z.orElse (fun _ => none) = z := by cases z <;> rfl
    rw [idOpt] at h₂
    obtain ⟨f,observer,err,why,reply,localCause⟩ := (cause _ _).mp h₂
    exact ⟨xs,row,ys,u,f,observer,err,why,eq,passed,Prod.ext h₁ reply,localCause⟩
  · rintro ⟨xs,row,ys,u,f,observer,err,why,eq,passed,reply,localCause⟩
    exact ⟨xs,.record row,ys,u,eq,passed,by
      simp only [step,gate,reply,DeployDecodeCause.decision,localCause];rfl⟩

/-- An error already carried by the instruction slot wins. If the slot is
fresh, the first caller to take it receives the original owner, once. -/
def Kept (o : Nat) : Prop :=
  let slot := (DeployAttemptOwner.read .ready (.deferred o)).1
  (∀ old, DeployAttemptOwner.refused old = true →
    (DeployAttemptOwner.read old (.deferred o)).1 = old) ∧
  (∀ e effects body, DeployAttemptOwner.exit slot e effects body =
    (.moved,.deferred (.original o))) ∧
  ∀ xs : List Event,
    let result := DeployAttemptOwner.run slot xs
    (result = (.refused o,[]) ∨
      ∃ tail, result = (.moved,.original o :: tail) ∧ ∀ f ∈ tail, f = .reuse) ∧
    (∀ lifecycle g flush, DeployAttemptOwner.worldApply result.1 lifecycle = false ∧
      DeployAttemptOwner.prepareApply result.1 g flush = .poison)

theorem kept (o : Nat) : Kept o := by
  unfold Kept
  rw [DeployAttemptOwner.deferred]
  exact ⟨fun old h => DeployAttemptOwner.retained old o h,
    DeployAttemptOwner.exported o, fun xs => ⟨DeployAttemptOwner.held o xs,
      DeployAttemptOwner.blocked _ (DeployAttemptOwner.permanent (.refused o) xs rfl)⟩⟩

/-- A list supplies concrete decoder replies in call order. This is a
witness for the abstract interface, without a claim that a given budget
can generate all of these schedules. -/
def pull : Calls (List Reply)
  | [],_ => ([],.preflight)
  | r::rs,_ => (rs,r)

def replies (xs : List Entry) : List Reply :=
  xs.map fun p => match p.2 with
    | .record r => .record r
    | _ => .preflight

theorem prefixRun (xs : List Entry) (tail : List Reply) (ys : List Entry)
    (rows : ∀ e ∈ xs, ∃ r, e.2 = .record r) :
    first (gate pull) (replies xs ++ tail) xs = (tail,none) ∧
    (Agrees pull (replies xs ++ tail) (xs ++ ys) ↔ Agrees pull tail ys) := by
  induction xs with
  | nil => simp [replies,first]
  | cons e xs ih =>
    obtain ⟨⟨row,eq⟩,more⟩ := List.forall_mem_cons.mp rows
    rcases e with ⟨k,v⟩
    change v = _ at eq
    subst v
    refine ⟨(ih more).1,?_⟩
    simp only [List.cons_append,replies,List.map_cons,Agrees,pull,reason,
      DeployDecodeCause.read,true_and,true_implies]
    exact (ih more).2

theorem full (p : Program α) {a} (ok : erase p = .ok a) :
    Agrees pull (replies (path p)) (path p) ∧
    play pull (replies (path p)) p = ([],.completed (.ok a)) := by
  have h := prefixRun (path p) [] [] (records p ok)
  simp only [List.append_nil] at h
  have seen := h.2.mpr trivial
  exact ⟨seen,by rw [replay _ _ _ seen,pass];exact ⟨h.1,ok⟩⟩

def Interruptible (p : Program α) := ∀ xs k v ys f obs o e why,
  path p = xs ++ (k,v) :: ys → DeployDecodeCause.classify f obs e = some why →
  let feed := replies xs ++ [.error f obs o e]
  Agrees pull feed (path p) ∧ play pull feed p = ([],.deferred k o) ∧ Kept o

theorem interruptible (p : Program α) {a} (ok : erase p = .ok a) : Interruptible p := by
  intro xs k v ys f obs o e why eq eligible
  have rows := records p ok
  rw [eq] at rows
  obtain ⟨row,hrow⟩ := rows (k,v) (by simp)
  change v = _ at hrow
  subst v
  have hx := prefixRun xs [.error f obs o e] ((k,.record row)::ys)
    (fun z mem => rows z (List.mem_append_left _ mem))
  have seen : Agrees pull (replies xs ++ [.error f obs o e]) (path p) := by
    rw [eq,hx.2]
    simp [Agrees,pull,DeployDecodeCause.decision,eligible]
  refine ⟨seen,?_,kept o⟩
  rw [replay _ _ _ seen,exactStop _ _ _ p ok]
  exact ⟨xs,row,ys,_,f,obs,e,why,eq,hx.1,rfl,eligible⟩

/-- The dynamic call stack to the first refusal. A continuation may only
be entered with the record actually returned by that occurrence. -/
inductive Stops (c : Calls σ) (t : σ) (k : String) (o : Nat) :
    σ → Program α → Prop where
  | here {s v next f obs e why} (out : c s k = (t,.error f obs o e))
      (classified : DeployDecodeCause.classify f obs e = some why) :
      Stops c t k o s (.request k v next)
  | later {s mid j v next row} (out : c s j = (mid,.record row))
      (rest : Stops c t k o mid (next row)) : Stops c t k o s (.request j v next)

/-- No agreement with the stored projection is needed to identify the
read and owner of a dynamic failure, even if an earlier row differed. -/
theorem dynamic (p : Program α) (c : Calls σ) (s t : σ) (k o) :
    play c s p = (t,.deferred k o) ↔ Stops c t k o s p := by
  constructor
  · induction p generalizing s with
    | finish => intro h; cases h
    | request j v next ih =>
      rw [play]
      cases h : DeployDecodeCause.read (c s j).2 with
      | record row =>
        exact fun stop => .later (Prod.ext rfl (DeployDecodeCause.record_iff.mp h)) (ih row _ stop)
      | malformed => intro stop; cases stop
      | deferred n =>
        intro stop
        obtain ⟨ht,eq⟩ := Prod.mk.inj stop
        obtain ⟨rfl,rfl⟩ := Answer.deferred.inj eq
        obtain ⟨d,why,owned⟩ := DeployDecodeCause.deferred_iff.mp h
        have mapped := (cause (c s j).2 n).mp (by rw [why,Option.map_some,owned])
        obtain ⟨f,obs,e,w,reply,cls⟩ := mapped
        exact .here (Prod.ext ht reply) cls
  · intro stop
    induction stop with
    | @here s v next f obs e why out cls =>
      rw [play,out]
      have refused : DeployDecodeCause.read (.error f obs o e) = .deferred o := by
        exact DeployDecodeCause.deferred_iff.mpr
          ⟨⟨o,why⟩,by rw [DeployDecodeCause.decision,cls];rfl,rfl⟩
      simp only [refused]
    | later out _ ih => simp only [play,out,DeployDecodeCause.read,ih]

def Verified (p : Program α) (a : α) : Prop :=
  (∀ e ∈ path p, ∃ r, e.2 = .record r) ∧
  run allow () p = ((),.completed (.ok a)) ∧
  (Agrees pull (replies (path p)) (path p) ∧
    play pull (replies (path p)) p = ([],.completed (.ok a))) ∧
  Interruptible p ∧
  (∀ (σ : Type) (c : Calls σ) s t k o, play c s p = (t,.deferred k o) ↔
    Stops c t k o s p ∧ Kept o) ∧
  ∀ (σ : Type) (c : Calls σ) (s : σ), Agrees c s (path p) →
    play c s p = result (first (gate c) s (path p)) (.ok a) ∧
    (∀ t, play c s p = (t,.completed (.ok a)) ↔ first (gate c) s (path p) = (t,none)) ∧
    (∀ t k o, play c s p = (t,.deferred k o) ↔ At c s t (path p) k o ∧ Kept o)

theorem verified (p : Program α) {a} (ok : erase p = .ok a) : Verified p a := by
  refine ⟨records p ok,funded p () ok,full p ok,interruptible p ok,
    fun _ c s t k o => (dynamic p c s t k o).trans
      ⟨fun h => ⟨h,kept o⟩,fun h => h.1⟩,?_⟩
  intro σ c s seen
  simp only [replay c s p seen]
  refine ⟨by rw [ordered,ok],fun t => ?_,fun t k o => ?_⟩
  · simp only [pass,ok,and_true]
  · rw [exactStop c s t p ok k o]
    exact ⟨fun h => ⟨h,kept o⟩,fun h => h.1⟩

#print axioms replay
#print axioms records
#print axioms cause
#print axioms exactStop
#print axioms kept
#print axioms full
#print axioms interruptible
#print axioms dynamic
#print axioms verified
end Fastpq.Security.DeployReadAttempt
