import PadRounds

/-!
Conditional distribution of the private power reduction's algebraic tape.
The public prefix and the deterministic coin functions are fixed *before*
the 68 extension words are sampled independently. The two terminal pads may
affect every raw round polynomial. No independence conditioned on a real
digest, binding, opening, Fiat–Shamir or recursive verification is assumed
or obtained from this calculation.
-/
namespace PowerTape
open Lean.Grind PadRounds
open scoped Classical
noncomputable section

variable {K : Type} [Field K]

/-- Weight of an address consisting entirely of one bits. -/
def mass : List K → K
  | [] => 1
  | x :: xs => x * mass xs

/-- Product tested for invertibility in each call to transcript::nonzero. -/
def guardProd : List K → K
  | [] => 1
  | x :: xs => (x * (1 - x)) * guardProd xs

theorem guarded (xs : List K) :
    guardProd xs ≠ 0 ↔ ∀ x ∈ xs, x ≠ 0 ∧ x ≠ 1 := by
  induction xs with
  | nil => simp only [guardProd, List.not_mem_nil]; grind
  | cons x xs ih =>
    rw [guardProd]
    simp only [List.mem_cons]
    grind

theorem positiveMass (xs : List K) (h : guardProd xs ≠ 0) : mass xs ≠ 0 := by
  induction xs with
  | nil => rw [mass]; grind
  | cons x xs ih => rw [mass]; rw [guardProd] at h; grind

theorem splitMass (head tail : List K) : mass (head ++ tail) = mass head * mass tail := by
  induction head with
  | nil => simp only [List.nil_append,mass]; grind
  | cons x xs ih => rw [List.cons_append,mass,mass,ih]; grind

/-- Scalar U along the last address. Each pair contains the unmodified
    left sibling and that node's next challenge, in folding order. -/
def lastFold (v : K) : List (K × K) → K
  | [] => v
  | (a,x) :: rows => lastFold (a*(1-x) + v*x) rows

/-- Inserting the two scaled pads after the first ten rounds contributes
    exactly the product over the full point to each U. All left siblings
    are arbitrary, so this applies to the actual unpadded trace values. -/
theorem delayed (head : List K) (rows : List (K × K)) (v p : K) :
    lastFold (v + p * mass head) rows =
      lastFold v rows + p * mass (head ++ rows.map Prod.snd) := by
  rw [splitMass]
  induction rows generalizing v p with
  | nil => simp only [lastFold,List.map_nil,mass]; grind
  | cons r rows ih =>
    obtain ⟨a,x⟩ := r
    simp only [lastFold,List.map_cons,mass]
    have step : a*(1-x) + (v+p*mass head)*x =
        (a*(1-x) + v*x) + (p*x)*mass head := by grind
    rw [step, ih]
    grind

/-- Before folding, the previously empty address has V = T = 0. -/
theorem emptyValue (p q : K) : p * 0 + q * 0 - 0 = 0 := by grind

/-- Same carry update as Prover::round. -/
theorem carry (acc x a b : K) :
    PadRounds.next acc x (a,b) = acc + (x*(a+x*b) - (a+b)/2) := by
  simp only [PadRounds.next]
  grind

/-- The native endpoint update and the replay with omitted linear term
    compute the same scalar, with the expected accumulated mask. -/
theorem roundStep (h : (2 : K) ≠ 0) (c d e a b acc s x : K) :
    let off := (a+b)/2
    let c' := c + s*(acc-off)
    let d' := d + s*b
    let e' := e + s*(acc+off)
    c' + e' = c + e + 2*s*acc ∧
    c' + x*(e'-c') + x*(x-1)*d' = foldAt (c+e+2*s*acc) (c',d') x ∧
    foldAt (c+e+2*s*acc) (c',d') x =
      (c + x*(e-c) + x*(x-1)*d) + s*(acc + (x*(a+x*b)-off)) := by
  dsimp only
  exact ⟨by grind, by simp only [foldAt]; grind, by
    have step := foldStep h (c,d) (a,b) s acc (c+e) x
    rw [carry] at step
    simp only [addPad, foldAt] at step ⊢
    grind⟩

/-- Final scalar before the public mix in transcript::read. -/
def replay (coin : Coin K) : (i : Nat) → Tape K i → K
  | 0, _ => 0
  | i+1, (t,q) => foldAt (replay coin i t) q (coin i (t,q))

/-- Fold the raw quadratics at challenges derived from masked messages. -/
def plain (raw : Raw K) (coin : Coin K) : (i : Nat) → Tape K i → K
  | 0, _ => 0
  | i+1, (t,q) => foldAt (plain raw coin i t) (raw i t) (coin i (t,q))

theorem accumulated (odd : (2 : K) ≠ 0) (total : Nat) (raw : Raw K)
    (coin : Coin K) (i : Nat) (le : i ≤ total) (p : Tape K i) :
    let sent := send total raw coin i p
    replay coin i sent.1 =
      plain raw coin i sent.1 + (2 : K)^(total-i) * sent.2 := by
  induction i with
  | zero => simp only [send,replay,plain]; grind
  | succ i ih =>
    obtain ⟨p,pad⟩ := p
    have prior := ih (by omega) p
    dsimp only at prior
    have weightStep (v : K) : (2 : K)^(total-i)*v = 2*weight total i*v := by
      unfold weight
      rw [show total-i = total-(i+1)+1 by omega,Semiring.pow_succ]
      grind
    rw [weightStep] at prior
    simp only [send,replay,plain,prior,foldStep odd]
    rfl

theorem terminalReplay (odd : (2 : K) ≠ 0) (raw : Raw K)
    (coin : Coin K) (n : Nat) (p : Tape K n) :
    let sent := send n raw coin n p
    replay coin n sent.1 = plain raw coin n sent.1 + sent.2 := by
  have h := accumulated odd n raw coin n (Nat.le_refl _) p
  dsimp only at h ⊢
  rw [Nat.sub_self,Semiring.pow_zero] at h
  grind

/-- Coin sequence in challenge order from the masked round pairs. -/
def point (coin : Coin K) : (n : Nat) → Tape K n → List K
  | 0, _ => []
  | i+1, (t,q) => point coin i t ++ [coin i (t,q)]

omit [Field K] in
theorem pointLength (coin : Coin K) (n : Nat) (t : Tape K n) :
    (point coin n t).length = n := by
  induction n with
  | zero => rfl
  | succ i ih =>
    obtain ⟨t,q⟩ := t
    simp only [point,List.length_append,ih,List.length_cons,List.length_nil]

/-- A mask sample is 33 pairs of coefficients and one pair of terminal
    pads. The wire tape has the same shape. All coordinates live in K. -/
abbrev Sample (K : Type) (n : Nat) := Tape K n × (K × K)
abbrev Body (K : Type) := (K × K) → Raw K
abbrev Terminal (K : Type) (n : Nat) := Tape K n → K × K

def addTerminal (u pad : K × K) (s : K) : K × K :=
  (u.1 + pad.1 * s, u.2 + pad.2 * s)

def undoTerminal (u msg : K × K) (s : K) : K × K :=
  ((msg.1 - u.1) / s, (msg.2 - u.2) / s)

private theorem cancel (u pad : K × K) {s : K} (hs : s ≠ 0) :
    undoTerminal u (addTerminal u pad s) s = pad := by
  apply Prod.ext <;> simp only [undoTerminal,addTerminal] <;> grind

private theorem reapply (u msg : K × K) {s : K} (hs : s ≠ 0) :
    addTerminal u (undoTerminal u msg s) s = msg := by
  apply Prod.ext <;> simp only [undoTerminal,addTerminal] <;> grind

/-- A bijection needs a nonzero multiplier even on histories that are
    rejected before U is read. This extension is private to the proof. -/
private def multiplier (xs : List K) := if guardProd xs ≠ 0 then mass xs else 1

private theorem nonzero (xs : List K) : multiplier xs ≠ 0 := by
  unfold multiplier
  split
  · exact positiveMass xs (by assumption)
  · grind

variable {n : Nat} (coin : Coin K) (body : Body K) (u : Terminal K n)

/-- The unguarded algebraic computation of both message blocks. -/
def realTape (p : Sample K n) : Sample K n :=
  let t := (send n (body p.2) coin n p.1).1
  (t, addTerminal (u t) p.2 (mass (point coin n t)))

private def completeTape (p : Sample K n) : Sample K n :=
  let t := (send n (body p.2) coin n p.1).1
  (t, addTerminal (u t) p.2 (multiplier (point coin n t)))

/-- Recover the terminal pad first, even when the raw polynomials depend
    on it. Recover each quadratic mask from the now fixed message history. -/
private def recoverTape (m : Sample K n) : Sample K n :=
  let pad := undoTerminal (u m.1) m.2 (multiplier (point coin n m.1))
  ((recover n (body pad) coin n m.1).1, pad)

variable (odd : (2 : K) ≠ 0)
include odd in
private theorem inverseTape (p : Sample K n) :
    recoverTape coin body u (completeTape coin body u p) = p := by
  simp only [recoverTape,completeTape,cancel _ _ (nonzero _),PadRounds.inverse _ _ _ odd]

include odd in
private theorem forwardTape (m : Sample K n) :
    completeTape coin body u (recoverTape coin body u m) = m := by
  simp only [recoverTape,completeTape,PadRounds.forward _ _ _ odd,reapply _ _ (nonzero _)]

private theorem permOfInverse {T : Type} (f g : T → T)
    (left : ∀ p, g (f p) = p) (right : ∀ t, f (g t) = t)
    (all : List T) (once : all.Nodup) (every : ∀ x, x ∈ all) :
    (all.map f).Perm all := by
  apply List.perm_iff_count.mpr
  intro t
  have same (p : T) : (f p == t) = (p == g t) := by
    apply Bool.eq_iff_iff.mpr
    simp only [beq_iff_eq]
    constructor
    · rintro rfl
      rw [left]
    · rintro rfl
      rw [right]
  rw [List.count_eq_countP,List.countP_map]
  change all.countP (fun p => f p == t) = _
  simp only [same, ← List.count_eq_countP]
  rw [once.count,once.count,if_pos (every _),if_pos (every _)]

/-- For n = 33 there are 35 initial challenges (theta, 34 address
    coordinates) and 15 mix weights after absorbing the two U words. -/
abbrev Start (K : Type) (n : Nat) := Fin (n + 2) → K
abbrev Mix (K : Type) (n : Nat) := Sample K n → Fin 15 → K

variable (start : Start K n) (mix : Mix K n)

/-- Public observation, retaining aborts with their full multiplicity. -/
def view (m : Sample K n) : Option (Sample K n) :=
  if guardProd (List.ofFn start) ≠ 0 ∧
      guardProd (point coin n m.1) ≠ 0 ∧
      guardProd (List.ofFn (mix m)) ≠ 0 then some m else none

private theorem onView (p : Sample K n) :
    view coin start mix (realTape coin body u p) =
      view coin start mix (completeTape coin body u p) := by
  let t := (send n (body p.2) coin n p.1).1
  by_cases ok : guardProd (point coin n t) ≠ 0
  · unfold t at ok
    simp only [realTape,completeTape,multiplier,if_pos ok]
  · unfold t at ok
    simp only [realTape,completeTape,view,ok,false_and,and_false,if_false]

variable (all : List (Sample K n)) (once : all.Nodup) (every : ∀ x, x ∈ all)

include odd once every in
/-- At this prefix an exact simulator samples the complete message tape
    uniformly, then applies the three public guards. The permutation is
    equality of all outcome counts, including aborts. -/
theorem simulated :
    (all.map (fun p => view coin start mix (realTape coin body u p))).Perm
      (all.map (view coin start mix)) := by
  have h := permOfInverse _ _ (inverseTape coin body u odd)
    (forwardTape coin body u odd) all once every
  simpa only [List.map_map,Function.comp_def,onView] using h.map (view coin start mix)

include odd in
/-- The actual 66 + 2 extension words. The unpadded U values and the raw
    coefficient functions may differ between witnesses. The public prefix
    and all coin derivations must be identical. -/
theorem hiding33 (a b : Body K) (ua ub : Terminal K 33)
    (initial : Start K 33) (final : Mix K 33)
    (samples : List (Sample K 33)) (nodup : samples.Nodup)
    (full : ∀ p, p ∈ samples) :
    (samples.map (fun p => view coin initial final (realTape coin a ua p))).Perm
      (samples.map (fun p => view coin initial final (realTape coin b ub p))) := by
  exact (simulated coin a ua odd initial final samples nodup full).trans
    (simulated coin b ub odd initial final samples nodup full).symm

#print axioms guarded
#print axioms delayed
#print axioms carry
#print axioms roundStep
#print axioms terminalReplay
#print axioms simulated
#print axioms hiding33
end
end PowerTape
