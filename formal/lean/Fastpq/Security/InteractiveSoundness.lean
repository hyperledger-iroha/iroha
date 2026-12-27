import Fastpq.Security.InteractiveGame

/-! Conditional interactive soundness for the q77 challenge order.
We enumerate the lists before the relevant draw, project joint candidates
back to rows, and use the OOD check to exclude every possible lifting of the
claimed answers. No choice of the next commitment is fixed in advance. -/

-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn check_ood(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security
open Game Lean.Grind Fastpq.GraphDegree
noncomputable section
open scoped Classical
variable {K A I : Type} [Field K]

def Candidate (D : List K) (word c : K → I → K) :=
  (∀ i, Represented 131072 (fun x => c x i)) ∧
    D.length ≤ 6*tally D (fun x => flag (c x = word x))

/-- Build an exhaustive finite list without assuming a decoder for the code. -/
theorem catalog {D : List K} (size : D.length = 8388608) (nd : D.Nodup)
    (word : K → I → K) :
    ∃ cs : List (K → I → K), cs.length ≤ 12 ∧ ∀ c, c ∈ cs ↔ Candidate D word c := by
  have grow (n : Nat) : ∃ cs : List (K → I → K), cs.Nodup ∧
      (∀ c ∈ cs, Candidate D word c) ∧
      (n ≤ cs.length ∨ ∀ c, Candidate D word c → c ∈ cs) := by
    induction n with
    | zero => exact ⟨[], .nil, by simp, .inl (Nat.zero_le _)⟩
    | succ n ih =>
      obtain ⟨cs,nd',sound,finish⟩ := ih
      by_cases full : ∀ c, Candidate D word c → c ∈ cs
      · exact ⟨cs,nd',sound,.inr full⟩
      obtain ⟨y, hy⟩ := Classical.not_forall.mp full
      have ok : Candidate D word y := Classical.byContradiction fun h => hy (fun a => False.elim (h a))
      have fresh : y ∉ cs := fun h => hy fun _ => h
      exact ⟨y::cs,List.nodup_cons.mpr ⟨fresh,nd'⟩, by
        intro c hc
        rcases List.mem_cons.mp hc with rfl|rest
        · exact ok
        · exact sound c rest, .inl (Nat.succ_le_succ (finish.resolve_right full))⟩
  obtain ⟨cs,nd',sound,finish⟩ := grow 13
  have count := q77_candidates D word cs size nd nd'
    (fun c hc => (sound c hc).1) (fun c hc => (sound c hc).2)
  exact ⟨cs,count, fun c => ⟨sound c, finish.resolve_left (by omega) c⟩⟩

abbrev Row (K : Type) := K → Fin 301 → K
abbrev Joined (K : Type) := K → Option (Fin 303) → K

def slot (i : Fin 301) : Fin 303 := ⟨i.val,by omega⟩
def project (w : Joined K) : Row K := fun x i => w x (some (slot i))
def low (w : Joined K) := fun x => w x (some 301)
def high (w : Joined K) := fun x => w x (some 302)
def maskWord (w : Joined K) := fun x => w x none

theorem project_candidate {D : List K} {w c : Joined K} (cand : Candidate D w c) :
    Candidate D (project w) (project c) := by
  refine ⟨fun i => cand.1 (some (slot i)), Nat.le_trans cand.2 (Nat.mul_le_mul_left _ ?_)⟩
  apply tally_mono
  intro x _
  apply flag_mono
  intro h
  funext i
  exact congrFun h (some (slot i))

/-- Relation-level interpretation of one OOD check. Each retained column
has the two claims at z and zNext. Only the first point is used by the
quotient chunks. The AIR at z reads the retained rows through these claims. -/
structure Claims (D : List K) (w : Joined K) (P : Row K → K → K)
    (z : K) (cols : Fin 303 → DeepColumn K) : Prop where
  valid : ∀ i, ColumnData D (cols i)
  source : ∀ i x, (cols i).source x = w x (some i)
  first : ∀ i, (cols i).z = z
  double : ∀ i, (cols (slot i)).two = true
  check : ∀ row : Row K,
    (∀ i, row z i = (cols (slot i)).line z ∧
      row (cols (slot i)).zNext i = (cols (slot i)).line (cols (slot i)).zNext) →
    P row z = (z^65536 - 1) * ((cols 301).line z + z^65536 * (cols 302).line z)

private theorem subset_size {xs ys : List A} (nd : xs.Nodup) (incl : xs ⊆ ys) :
    xs.length ≤ ys.length := by
  induction xs generalizing ys with
  | nil => exact Nat.zero_le _
  | cons x xs ih =>
    obtain ⟨fresh, unique⟩ := List.nodup_cons.mp nd
    have mem := incl (List.mem_cons_self)
    have small := ih (ys := ys.erase x) unique (by
      intro y hy
      have different : y ≠ x := fun e => fresh (e ▸ hy)
      exact (List.mem_erase_of_ne different).mpr (incl (.tail _ hy)))
    rw [List.length_erase_of_mem mem] at small
    have := List.length_pos_of_mem mem
    rw [List.length_cons]
    omega

theorem claims_lift {D : List K} (size : D.length = 8388608) {w : Joined K}
    {P : Row K → K → K} {z : K} {cols : Fin 303 → DeepColumn K}
    (claims : Claims D w P z cols)
    (listed : Listed D (maskWord w) (List.ofFn cols)) :
    ∃ c, Candidate D w c ∧ residual (P (project c)) (low c) (high c) z = 0 := by
  obtain ⟨xs,sub,nd,many,⟨r,hr,er⟩,lifted⟩ := listed
  have each (i : Fin 303) := lifted (cols i) (List.mem_ofFn.mpr ⟨i,rfl⟩)
  let f := fun i => Classical.choose (each i)
  have ok (i : Fin 303) : Realized xs (cols i) (f i) := Classical.choose_spec (each i)
  let c : Joined K := fun x j => match j with
    | none => r x
    | some i => f i x
  have agree (x : K) (hx : x ∈ xs) : c x = w x := by
    funext j
    cases j with
    | none => exact er x hx
    | some i => exact ((ok i).2.1 x hx).trans (claims.source i x)
  have atZ (i : Fin 303) : c z (some i) = (cols i).line z := by
    have a := (ok i).2.2.1
    rw [claims.first] at a
    exact a
  refine ⟨c,⟨?_,?_⟩,?_⟩
  · intro i
    cases i with
    | none => exact hr
    | some j => exact (ok j).1
  · rw [size]
    apply Nat.le_trans many
    apply Nat.mul_le_mul_left
    rw [← agreeing_count]
    have incl : xs ⊆ agreeing D (fun x => c x = w x) :=
      fun x hx => on_agreeing.mpr ⟨sub hx,agree _ hx⟩
    exact subset_size nd incl
  · have test := claims.check (project c) (fun i =>
      ⟨atZ _, (ok (slot i)).2.2.2 (claims.double i)⟩)
    unfold residual low high
    rw [test, atZ, atZ, AddCommGroup.sub_self]

/-- Every accepted OOD answer vector must satisfy the same evaluation
identity, even when selected after the complete challenge tape. -/
inductive AfterPoint (coins D : List K) (w : Joined K) (P : Row K → K → K)
    (z : K) : History → Prop where
  | reject : AfterPoint coins D w P z (.stop false)
  | proceed {cols : Fin 303 → DeepColumn K} {t : History}
      (claims : Claims D w P z cols)
      (tree : BatchTree coins D (maskWord w) (List.ofFn cols) t) :
      AfterPoint coins D w P z t

/-- A field enumeration and a nonbase OOD enumeration. The challenges before
the final raw tape carry the balance condition of `Draw`. -/
structure ChallengeSpace (coins zs D : List K) : Prop where
  wca : WeightedAgreement coins
  card : coins.length = Game.k
  nd : coins.Nodup
  cardZ : zs.length = Game.k - Game.p
  ndZ : zs.Nodup
  size : D.length = 8388608
  distinct : D.Nodup
  nonzero : ∀ x ∈ D, x ≠ 0

inductive PointTree (coins zs D : List K) (row : Row K) (P : Row K → K → K) :
    History → Prop where
  | reject : PointTree coins zs D row P (.stop false)
  | draw {w : Joined K} (fixed : project w = row) (draw : Draw zs)
      {next : List Nat → History}
      (abort : ∀ raw ∈ draw.tapes, draw.decode raw = none → next raw = .stop false)
      (tail : ∀ raw ∈ draw.tapes, ∀ z, draw.decode raw = some z →
        AfterPoint coins D w P z (next raw)) :
      PointTree coins zs D row P (draw.ask next)

theorem point_safe {coins zs D : List K} (space : ChallengeSpace coins zs D)
    {row : Row K} {P : Row K → K → K}
    (width : ∀ r, Candidate D row r → Represented 327680 (P r))
    (witness : ∀ r, Candidate D row r → ∃ h, h^65536 = 1 ∧ P r h ≠ 0)
    {t : History} (tree : PointTree coins zs D row P t) :
    Safe t (Game.costs.drop 2) := by
  cases tree with
  | reject => exact .reject _
  | @draw w fixed draw next abort tail =>
    obtain ⟨cs,small,all⟩ := catalog space.size space.distinct w
    have projected (c : Joined K) (hc : c ∈ cs) : Candidate D row (project c) :=
      fixed ▸ project_candidate ((all c).mp hc)
    have count := ood_count zs space.ndZ cs small (fun c => P (project c)) low high
      (fun c hc => ⟨width _ (projected c hc), ((all c).mp hc).1 (some 301),
        ((all c).mp hc).1 (some 302)⟩) (fun c hc => witness _ (projected c hc))
    have rate : ((60*65536 : Nat) : Rat) = 60*65536 := by decide +kernel
    change Safe (draw.ask next) ((60*65536 / ((Game.k-Game.p : Nat) : Rat)) :: Game.costs.drop 3)
    rw [← rate]
    apply decoded_step draw (fun z => ∃ c ∈ cs, residual (P (project c)) (low c) (high c) z = 0)
      (copies := 1) (by decide) (by decide) (by simpa using space.cardZ)
      (by simpa using count) abort
    intro raw hr z hz ok
    have branch := tail raw hr z hz
    generalize next raw = leaf at branch ⊢
    cases branch with
    | reject => exact .reject _
    | @proceed cols _ claims batchTree =>
      apply batch_safe space.wca space.card space.distinct space.size space.nonzero
        (cs := List.ofFn cols) (by rw [List.length_ofFn]) _ _ batchTree
      · intro c hc
        obtain ⟨i,rfl⟩ := List.mem_ofFn.mp hc
        exact claims.valid i
      · intro listed
        obtain ⟨c,member,zero⟩ := claims_lift space.size claims listed
        exact ok ⟨c,(all c).mpr member,zero⟩

/-- Relation-specific premises. A false statement supplies a violating row
for each candidate. At that row one independent coordinate has nonzero
coefficient. The numerator width concerns arbitrary candidates, including
ones outside the honest trace-mask degree range. -/
structure FalseAir (coins D : List K) (row : Row K) (vectors : List A) (m : Nat)
    (P : A → Row K → K → K) where
  card : vectors.length = Game.k * m
  copies : 0 < m
  h : Row K → K
  root : ∀ r, Candidate D row r → h r ^ 65536 = 1
  lines : ∀ r, Candidate D row r → CoordinateLines coins vectors m (fun a => P a r (h r))
  width : ∀ a r, Candidate D row r → Represented 327680 (P a r)

/-- The dummy tape may select a different prover and row word in each branch. -/
inductive AlphaTree (coins zs D : List K) : History → Prop where
  | reject : AlphaTree coins zs D (.stop false)
  | draw {A : Type} {row : Row K} {vectors : List A} {m : Nat} {P : A → Row K → K → K}
      (air : FalseAir coins D row vectors m P) (draw : Draw vectors)
      {next : List Nat → History}
      (abort : ∀ raw ∈ draw.tapes, draw.decode raw = none → next raw = .stop false)
      (tail : ∀ raw ∈ draw.tapes, ∀ a, draw.decode raw = some a →
        PointTree coins zs D row (P a) (next raw)) :
      AlphaTree coins zs D (draw.ask next)

theorem alpha_safe {coins zs D : List K} (space : ChallengeSpace coins zs D)
    {t : History} (tree : AlphaTree coins zs D t) : Safe t (Game.costs.drop 1) := by
  cases tree with
  | reject => exact .reject _
  | @draw A row vectors m P air draw next abort tail =>
    obtain ⟨cs,small,all⟩ := catalog space.size space.distinct row
    have count := alpha_count space.nd vectors cs small m (fun r a => P a r (air.h r))
      (fun r hr => air.lines r ((all _).mp hr))
    apply decoded_step draw (fun a => ∃ r ∈ cs, P a r (air.h r) = 0)
      (count := 12) (denominator := Game.k) (rest := Game.costs.drop 2)
      (by decide) air.copies air.card count abort
    intro raw hr a ha good
    apply point_safe space (air.width a) _ (tail raw hr a ha)
    intro r h
    exact ⟨air.h r,air.root r h,fun z => good ⟨r,(all _).mpr h,z⟩⟩

/-- The complete ten-tape probability bound, conditional on the stated
profile, external agreement result, field draws and AIR/word semantics. -/
theorem q77_interactive {coins zs D : List K} (space : ChallengeSpace coins zs D)
    {dummy : List (List Nat)} (positive : 0 < dummy.length) {next : List Nat → History}
    (tree : ∀ raw ∈ dummy, AlphaTree coins zs D (next raw)) :
    Game.prob (.read dummy positive next) < 1/2^198 := by
  apply Game.interactive
  change Safe _ ((0:Rat) :: Game.costs.drop 1)
  apply Safe.step (bad := fun _ => false)
  · simp
  · exact fun raw hr _ => alpha_safe space (tree raw hr)

end
end Fastpq.Security
