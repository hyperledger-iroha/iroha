import FastpqExactWriter
import FastpqEffectTape
import FastpqTransitionWire

/-! Count and length checks in execution_effect.rs::preflight.
The typed row pass charges each key, pre-value and post-value. A separate
counter starts with the context frame, adding the nominal effect frames.
The final statement length is measured independently of both counters. -/
namespace Fastpq.Security.TransitionLimits
open TransitionWire (Transition)
open SourceAdmission (Hash)
open ExactWriter (scan scanned)
set_option maxHeartbeats 1500000
set_option maxRecDepth 16384

structure Limits where
  maxEffects : UInt64
  maxRows : UInt64
  maxPublicBytes : UInt64

def Limits.cap (l : Limits) := l.maxPublicBytes.toNat

def rows (n : Nat) (l : Limits) : Option Nat :=
  if n > l.maxEffects.toNat then none else
  if 2*n ≥ 2^64 then none else
  if 2*n ≥ 2^32 then none else
  if 2*n > l.maxRows.toNat then none else some (2*n)

theorem rows_iff {n l r} : rows n l = some r ↔
    n ≤ l.maxEffects.toNat ∧ r = 2*n ∧ r < 2^32 ∧ r ≤ l.maxRows.toNat := by
  unfold rows
  repeat' first | split | (simp only [reduceCtorEq,false_iff,Option.some.injEq];omega)

theorem hash_count {n l r} (ok : rows n l = some r) :
    2*r = 4*n ∧ 2*r < 2^64 := by
  have := rows_iff.mp ok
  omega

def values (xs : List Transition) : List Nat :=
  xs.flatMap fun x => [x.key.length,x.pre.length,x.post.length]

theorem fields (xs : List Transition) : (values xs).length = 3*xs.length := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    change (x.key.length::x.pre.length::x.post.length::values xs).length = _
    simp only [List.length_cons,ih]
    omega

def pieces (d : EffectTape.Data) :=
  d.effects.map fun e => (EffectWire.frame e).length

def header (d : EffectTape.Data) := (EffectContext.frame d.context).length

def pass (cap initial : Nat) (ns : List Nat) :=
  (scan cap initial ns).toOption.isSome

theorem pass_iff {cap initial ns} (fit : cap < 2^64) :
    pass cap initial ns = true ↔ ns = [] ∨ initial+ns.sum ≤ cap := by
  unfold pass
  cases check : scan cap initial ns with
  | ok n =>
    have good := scanned.mp check
    simp only [Except.toOption,Option.isSome_some,true_iff]
    rcases good.2 with empty|both
    · exact Or.inl empty
    · exact Or.inr (by omega)
  | error e =>
    simp only [Except.toOption,Option.isSome_none,Bool.false_eq_true,false_iff]
    intro limit
    have ok : scan cap initial ns = .ok (initial+ns.sum) := by
      apply scanned.mpr
      exact ⟨rfl,limit.imp_right (fun h => ⟨by omega,h⟩)⟩
    rw [check] at ok
    contradiction

def checkRows (l : Limits) (r : Nat) : Option (List Transition) → Bool
  | none => true
  | some xs => decide (xs.length = r) && pass l.cap 0 (values xs)

theorem checked_rows (l : Limits) (r : Nat) (xs : List Transition) :
    checkRows l r (some xs) = true ↔ xs.length = r ∧ (values xs).sum ≤ l.cap := by
  simp only [checkRows,Bool.and_eq_true,decide_eq_true_eq,pass_iff (cap := l.cap) l.maxPublicBytes.toNat_lt,
    Nat.zero_add]
  exact and_congr_right fun _ => or_iff_right_of_imp fun empty => by simp [empty]

def preflight (l : Limits) (d : EffectTape.Data) (supplied : Option (List Transition)) :=
  match rows d.effects.length l with
  | none => false
  | some r => checkRows l r supplied && pass l.cap (header d) (pieces d)

def Allowed (l : Limits) (d : EffectTape.Data) :=
  d.effects.length ≤ l.maxEffects.toNat ∧ 2*d.effects.length < 2^32 ∧
  2*d.effects.length ≤ l.maxRows.toNat ∧
    (d.effects = [] ∨ header d+(pieces d).sum ≤ l.cap)

theorem preflight_iff {l d xs} : preflight l d xs = true ↔
    Allowed l d ∧ checkRows l (2*d.effects.length) xs = true := by
  unfold preflight
  cases eq : rows d.effects.length l with
  | none =>
    simp only [Bool.false_eq_true,false_iff]
    rintro ⟨⟨eff,fit,bound,_⟩,_⟩
    have contradiction_ : rows d.effects.length l = some (2*d.effects.length) :=
      rows_iff.mpr ⟨eff,rfl,fit,bound⟩
    rw [eq] at contradiction_
    contradiction
  | some n =>
    obtain ⟨eff,rfl,fit,bound⟩ := rows_iff.mp eq
    have empty : pieces d = [] ↔ d.effects = [] := by simp [pieces]
    simp only [Allowed,eff,fit,bound,true_and,Bool.and_eq_true,
      pass_iff (cap := l.cap) l.maxPublicBytes.toNat_lt,empty,and_comm]

theorem supplied {l d xs} : preflight l d (some xs) = true ↔
    Allowed l d ∧ xs.length = 2*d.effects.length ∧ (values xs).sum ≤ l.cap := by
  rw [preflight_iff,checked_rows]

theorem source {l d} : preflight l d none = true ↔ Allowed l d := by
  rw [preflight_iff];simp [checkRows]

theorem prefixes {l d xs} (ok : preflight l d (some xs) = true) :
    (∀ before after, values xs = before ++ after → before.sum ≤ l.cap) ∧
    (∀ before after, pieces d = before ++ after → before ≠ [] → header d+before.sum ≤ l.cap) := by
  obtain ⟨⟨_,_,_,total⟩,_,limit⟩ := supplied.mp ok
  constructor
  · intro before after eq
    rw [eq,List.sum_append] at limit
    omega
  · intro before after eq ne
    rcases total with empty|total
    · simp [pieces,empty] at eq
      exact False.elim (ne eq.1)
    · rw [eq,List.sum_append] at total
      omega

end Fastpq.Security.TransitionLimits
