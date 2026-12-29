import FastpqCaptureEffects
import FastpqTransitionSerial

/-! First-touch correspondence for a whole entry. Compute the starting
words from World, independently of the before fields. Only dictionary
paths with an exact representation at the common scale are defined.
Every touched path is proved defined before the entry starts. -/
namespace Fastpq.Security.CaptureTrace
open CaptureLedger (World)
open CaptureEffects (Logical value first)
open FundedKey (Port encode)
open FundedTape (Tape Effect Op Result prepare derive entries)
open FundedDictionary (locate)
open FundedIntervals (Table Valid)
open FundedUnits (normalize)
open EffectExecution (Row Entry State execute put applyEntry)
open QuantityWords (Units)
set_option maxHeartbeats 2300000
set_option maxRecDepth 16384

inductive History : World → Tape → World → Prop
  | nil (w) : History w [] w
  | cons {w u v e es} (one : Logical w e.op u) (more : History u es v) :
      History w (e::es) v

def scale (t : Tape) (k : Port) : Fin 29 :=
  match k with
  | .lifecycle _ => 0
  | _ => FundedTape.common t k.asset

def words (t : Tape) (tab : Table) (view : Port → Nat) (p : UInt32) : Option Units :=
  let k := FundedTrace.port tab p
  if locate tab (encode k) = some p then normalize (scale t k) (view k) else none

def complete (f : UInt32 → Option Units) : State :=
  fun k => (f k).getD ⟨List.replicate 19 0,by simp,0⟩

def state (t : Tape) (tab : Table) (w : World) := complete (words t tab (value w))

variable {t es : Tape} {tab : Table} {w u v : World} {e : Effect} {x : Entry}
    {n : Nat} {us : List Entry} {view : Port → Nat} {key : Port} {p : UInt32}

theorem address (valid : Valid tab) (hit : locate tab (encode key) = some p) :
    FundedTrace.port tab p = key := by
  rw [FundedTrace.port,(FundedDictionary.inverse valid _ _).mp hit,
    Option.getD_some,FundedKey.recover]

theorem lookup (t : Tape) (view : Port → Nat) (valid : Valid tab)
    (hit : locate tab (encode key) = some p) :
    words t tab view p = normalize (scale t key) (view key) := by
  simp only [words,address valid hit,hit,↓reduceIte]

theorem overwrite {a : Nat} {q : Units} (view : Port → Nat) (valid : Valid tab)
    (hit : locate tab (encode key) = some p)
    (ok : normalize (scale t key) a = some q) :
    words t tab (CaptureLedger.set view key a) =
      CaptureLedger.set (words t tab view) p (some q) := by
  funext i
  by_cases same : i = p
  · subst i
    rw [lookup t _ valid hit]
    simp [CaptureLedger.set,ok]
  · by_cases alias : FundedTrace.port tab i = key
    · simp [words,alias,hit,Ne.symm same,CaptureLedger.set,same]
    · simp only [words,CaptureLedger.set,same,alias,↓reduceIte]

def Exact (t : Tape) (tab : Table) (k : Port) (a b : Nat) (r : EffectExecution.Row) :=
  locate tab (encode k) = some r.path ∧ normalize (scale t k) a = some r.before ∧
    normalize (scale t k) b = some r.afterValue

theorem decoded (ok : derive t tab e = some x) :
    Exact t tab e.op.ports.1 e.op.values.before₀.raw e.op.values.after₀.raw x.first ∧
    Exact t tab e.op.ports.2 e.op.values.before₁.raw e.op.values.after₁.raw x.second := by
  have same := (FundedSlice.addresses ok).1
  have left : scale t e.op.ports.1 = FundedTape.common t e.asset := by
    unfold Effect.asset
    cases e.op <;> rfl
  have right : scale t e.op.ports.2 =
      (match e.op with | .retire _ => 0 | _ => FundedTape.common t e.asset) := by
    unfold Effect.asset at same ⊢
    cases h : e.op <;> rw [h] at same <;> simp only [Op.ports,scale] at same ⊢
    all_goals first | rfl | exact congrArg (FundedTape.common t) same.symm
  unfold derive at ok
  split at ok
  · contradiction
  obtain ⟨_,_,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨_,a,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨_,b,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨_,c,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨_,d,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨_,p,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨_,q,ok⟩ := Option.bind_eq_some_iff.mp ok
  cases ok
  unfold Exact
  rw [left,right]
  exact ⟨⟨p,a,b⟩,q,c,d⟩

def write (f : UInt32 → Option Units) (r : EffectExecution.Row) :=
  CaptureLedger.set f r.path (some r.afterValue)

theorem updated (f : UInt32 → Option Units) (r : EffectExecution.Row) :
    complete (write f r) = put (complete f) r := by
  funext i
  by_cases same : i = r.path <;> simp [complete,write,put,CaptureLedger.set,same]

def Pair (f : UInt32 → Option Units) (x : Entry) (g : UInt32 → Option Units) :=
  f x.first.path = some x.first.before ∧
  write f x.first x.second.path = some x.second.before ∧
  g = write (write f x.first) x.second

theorem pair (valid : Valid tab) (ok : derive t tab e = some x)
    (seen : Logical w e.op v) :
    Pair (words t tab (value w)) x (words t tab (value v)) := by
  obtain ⟨⟨i,a,b⟩,j,c,d⟩ := decoded ok
  obtain ⟨start,mid,last⟩ := seen
  have step : words t tab (first w e.op) = write (words t tab (value w)) x.first :=
    overwrite (value w) valid i b
  refine ⟨?_,?_,?_⟩
  · rw [lookup t _ valid i,start,a]
  · rw [← step,lookup t _ valid j,mid,c]
  · rw [last,← step]
    exact overwrite _ valid j d

theorem applied {f g} (ok : Pair f x g) (arith : EffectExecution.check x = true) :
    applyEntry (complete f) x = some (complete g) := by
  obtain ⟨start,mid,rfl⟩ := ok
  have a : complete f x.first.path = x.first.before := by simp [complete,start]
  have b : complete (write f x.first) x.second.path = x.second.before := by
    simp [complete,mid]
  rw [updated] at b
  simp only [applyEntry,arith,a,b,updated,and_self,↓reduceIte]

theorem serialized (valid : Valid tab) (ok : entries t tab n es = some us)
    (hist : History w es v) :
    execute (state t tab w) us = some (state t tab v) ∧
      ∀ k ∈ FundedHistory.paths us, (words t tab (value w) k).isSome = true := by
  induction hist generalizing us n with
  | nil => cases ok; exact ⟨rfl,by simp [FundedHistory.paths]⟩
  | @cons w u v e es seen _ ih =>
    rw [entries] at ok
    split at ok
    · contradiction
    obtain ⟨x,hx,ok⟩ := Option.bind_eq_some_iff.mp ok
    split at ok
    · contradiction
    rename_i arith
    obtain ⟨ys,hy,ok⟩ := Option.bind_eq_some_iff.mp ok
    cases ok
    have one := pair valid hx seen
    have next := applied one (by simpa using arith)
    obtain ⟨ran,exists_⟩ := ih hy
    constructor
    · simp only [state,execute,List.foldlM_cons,Option.bind_eq_bind,next,Option.bind_some]
      exact ran
    · intro k mem
      change k ∈ x.first.path :: x.second.path :: FundedHistory.paths ys at mem
      obtain ⟨a,b,c⟩ := one
      by_cases l : k = x.first.path
      · rw [l,a]; rfl
      by_cases r : k = x.second.path
      · subst k
        simp only [write,CaptureLedger.set,l,↓reduceIte] at b
        rw [b]; rfl
      have tail := exists_ k (by simpa only [List.mem_cons,l,r,false_or] using mem)
      rw [c] at tail
      simpa only [write,CaptureLedger.set,l,r,↓reduceIte] using tail

variable {o : Result} {lim : FundedTape.Limits} {roots : TransitionTree.Roots}

structure Backed (t : Tape) (o : Result) (r : TransitionTree.Roots) (w v : World) : Prop where
  represented : ∀ k ∈ FundedHistory.paths o.rows, (words t o.table (value w) k).isSome = true
  initial : FundedHistory.initial o.rows (state t o.table w) = state t o.table w
  ran : execute (state t o.table w) o.rows = some (state t o.table v)
  tree : TransitionSerial.Bound o r (state t o.table w) (state t o.table v)

theorem backed (pass : prepare t lim = some o) (nonempty : t ≠ [])
    (derived : TransitionTree.derive t o = some roots) (hist : History w t v) :
    Backed t o roots w v := by
  obtain ⟨tabOk,entry⟩ := FundedTape.prepared pass
  obtain ⟨ran,exists_⟩ := serialized (FundedDictionary.built tabOk).1 entry hist
  obtain ⟨r,calculated,tree⟩ := TransitionSerial.total pass nonempty ran
  rw [derived] at calculated
  cases calculated
  exact ⟨exists_,FundedHistory.first_touch ran,ran,tree⟩

end Fastpq.Security.CaptureTrace
