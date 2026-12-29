import Sumeragi.Committee
import Sumeragi.Signer

/-!
# Agreement for Sumeragi certificates (§7.5)

All events and certificates are interpreted under one authenticated instance, epoch,
height, and committee. A verified aggregate is represented by the original signed
messages from exactly its bitmap's signers (signature unforgeability). Histories allow
arbitrary interleaving, equivocation by faulty keys, and late discovery of certificates.
-/

namespace Sumeragi

/-- Local histories of all keys in a single signing context. -/
structure History (_C : Committee) where
  events : Nat → Nat → Event

/-- Each key in one exact quorum authenticated the specified message. -/
def Certified {C : Committee} (H : History C) (e : Event) : Prop :=
  ∃ Q : Quorum C, ∀ p ∈ Q, ∃ t, H.events p t = e

def PrepareQC {C : Committee} (H : History C) (v : Nat) (x : Value) : Prop :=
  Certified H (.prepare v x)

def CommitQC {C : Committee} (H : History C) (v : Nat) (x : Value) : Prop :=
  Certified H (.commit v x)

/-- Conditions checked for a TC at view `w`. Each signer authenticates its optional
view. The attachment has exactly the maximum signed view, and supplies an independently
verified PrepareQC there. A signer authenticates the view, not the attachment value. -/
structure TimeoutCert {C : Committee} (H : History C) (w : Nat) where
  signers : Quorum C
  reported : Nat → Option Nat
  high : Option (Nat × Value)
  signed : ∀ p ∈ signers, ∃ t, H.events p t = .timeout w (reported p)
  bounded : ∀ p ∈ signers, Signer.rank (reported p) ≤ w + 1
  upper : ∀ p ∈ signers, Signer.rank (reported p) ≤ Signer.rank (high.map Prod.fst)
  attained : ∃ p ∈ signers, Signer.rank (high.map Prod.fst) = Signer.rank (reported p)
  checked : ∀ v x, high = some (v, x) → PrepareQC H v x

namespace TimeoutExclusion
variable {C : Committee} {H : History C}

/-- A verified TC with its original view. Authentication includes the maximum
reported PrepareQC and its exact signing context. -/
structure Evidence (H : History C) where
  view : Nat
  tc : TimeoutCert H view

def Evidence.block (a : Evidence H) : Option Nat :=
  a.tc.high.map (fun q => q.2.blockHash)

/-- The witness must cover the actual certified view. Distinct results for the
same block, or distinct encodings of a certificate, do not suffice. -/
def Evidence.Covers (a : Evidence H) (u b : Nat) : Prop :=
  u ≤ a.view ∧ a.block ≠ some b

def Override (H : History C) (e u b : Nat) : Prop :=
  ∃ a : Evidence H, a.view ≤ e ∧ a.Covers u b

end TimeoutExclusion

/-- S2–S5 and the verifier interface for one context. At positive views
the preceding TC is mandatory. An honest Prepare binds its high's block
and result unless another checked TC excludes that high. -/
structure HonestRules {C : Committee} (H : History C) : Prop where
  signing : ∀ p, C.Honest p → Signer.Follows (H.events p)
  learned : ∀ p, C.Honest p → ∀ t v x, H.events p t = .learn v x → PrepareQC H v x
  justified : ∀ p, C.Honest p → ∀ t w x, H.events p t = .prepare (w+1) x →
    ∃ tc : TimeoutCert H w, ∀ u y, tc.high = some (u, y) →
      x = y ∨ TimeoutExclusion.Override H w u y.blockHash

variable {C : Committee} {H : History C} {v w : Nat} {x y : Value}

theorem PrepareQC.honestVote (qc : PrepareQC H v x) :
    ∃ p, C.Honest p ∧ ∃ t, H.events p t = .prepare v x := by
  obtain ⟨Q, signed⟩ := qc
  obtain ⟨p, hp, honest⟩ := Q.honestSigner
  exact ⟨p, honest, signed p hp⟩

/-- §7.5 Lemma 1 for Prepare. Different signer subsets still agree. -/
theorem prepareAgreementFromSigning
    (signing : ∀ p, C.Honest p → Signer.Follows (H.events p))
    (first : PrepareQC H v x) (second : PrepareQC H v y) : x = y := by
  obtain ⟨Q, left⟩ := first
  obtain ⟨R, right⟩ := second
  obtain ⟨p, hp, hr, honest⟩ := Q.honestIntersection R
  obtain ⟨i, hi⟩ := left p hp
  obtain ⟨j, hj⟩ := right p hr
  exact Signer.prepareUnique (signing p honest) hi hj

/-- A CommitQC has an honest committer whose lock came from a checked PrepareQC. -/
theorem CommitQC.prepareFromSigning
    (signing : ∀ p, C.Honest p → Signer.Follows (H.events p))
    (learned : ∀ p, C.Honest p → ∀ t v x, H.events p t = .learn v x → PrepareQC H v x) (qc : CommitQC H v x) :
    PrepareQC H v x := by
  obtain ⟨Q, signed⟩ := qc
  obtain ⟨p, hp, honest⟩ := Q.honestSigner
  obtain ⟨t, he⟩ := signed p hp
  have allowed := signing p honest t
  rw [he] at allowed
  obtain ⟨i, _, acquired⟩ := Signer.lockLearned allowed.2
  exact learned p honest i v x acquired

/-- §7.5 Lemma 3. Every TC at or after a commit carries a genuine PrepareQC
between the commit view and the TC view, regardless of when either QC arrives. -/
theorem TimeoutCert.carriedFromSigning
    (signing : ∀ p, C.Honest p → Signer.Follows (H.events p)) (tc : TimeoutCert H w)
    (commit : CommitQC H v x) (afterCommit : v ≤ w) :
    ∃ u y, tc.high = some (u, y) ∧ v ≤ u ∧ u ≤ w ∧ PrepareQC H u y := by
  obtain ⟨Q, signed⟩ := commit
  obtain ⟨p, hp, ht, honest⟩ := Q.honestIntersection tc.signers
  obtain ⟨i, hi⟩ := signed p hp
  obtain ⟨j, hj⟩ := tc.signed p ht
  have carry := Signer.commitTimeoutCarry (signing p honest) hi hj afterCommit
  have lower := Nat.le_trans carry (tc.upper p ht)
  obtain ⟨m, hm, attains⟩ := tc.attained
  have upper := Nat.le_trans (Nat.le_of_eq attains) (tc.bounded m hm)
  cases hq : tc.high with
  | none => simp [hq, Signer.rank] at lower
  | some pair =>
    obtain ⟨u, y⟩ := pair
    simp [hq, Signer.rank] at lower upper
    exact ⟨u, y, rfl, lower, upper, tc.checked u y hq⟩

theorem prepareAgreement (rules : HonestRules H)
    (first : PrepareQC H v x) (second : PrepareQC H v y) : x = y :=
  prepareAgreementFromSigning rules.signing first second

theorem CommitQC.honestPrepare (rules : HonestRules H) (qc : CommitQC H v x) :
    PrepareQC H v x :=
  CommitQC.prepareFromSigning rules.signing rules.learned qc

theorem TimeoutCert.seesCommit (rules : HonestRules H) (tc : TimeoutCert H w)
    (commit : CommitQC H v x) (afterCommit : v ≤ w) :
    ∃ u y, tc.high = some (u, y) ∧ v ≤ u ∧ u ≤ w ∧ PrepareQC H u y :=
  TimeoutCert.carriedFromSigning rules.signing tc commit afterCommit

/-- A previous commit forces the entire certified value in every later
PrepareQC. Both T's high and W's high lie strictly below the new Prepare
view, so the two uses of induction do not presuppose agreement. -/
theorem preparedAfterCommit (r : HonestRules H) (commit : CommitQC H v x)
    (le : v ≤ w) (prepare : PrepareQC H w y) : x = y := by
  induction w using Nat.strongRecOn generalizing y with
  | ind w ih =>
    by_cases same : v = w
    · subst w
      exact prepareAgreementFromSigning r.signing
        (commit.prepareFromSigning r.signing r.learned) prepare
    cases w with
    | zero => omega
    | succ e =>
      obtain ⟨p, honest, t, signed⟩ := prepare.honestVote
      obtain ⟨tc, rule⟩ := r.justified p honest t e y signed
      obtain ⟨u, a, high, lower, upper, qc⟩ :=
        tc.carriedFromSigning r.signing commit (by omega)
      have forced := ih u (by omega) lower qc
      rcases rule u a high with eq | ⟨witness, bound, covers, other⟩
      · exact forced.trans eq.symm
      obtain ⟨j, b, attached, lo, hi, verified⟩ :=
        witness.tc.carriedFromSigning r.signing commit (Nat.le_trans lower covers)
      have matchHigh : b = a := (ih j (by omega) lo verified).symm.trans forced
      exact (other (by simp [TimeoutExclusion.Evidence.block, attached, matchHigh])).elim

/-- Agreement on both block hash and execution result for all CommitQCs at one height. -/
theorem agreement (rules : HonestRules H) (first : CommitQC H v x)
    (second : CommitQC H w y) : x = y := by
  rcases Nat.le_total v w with le | le
  · exact preparedAfterCommit rules first le (second.honestPrepare rules)
  · exact (preparedAfterCommit rules second le (first.honestPrepare rules)).symm

end Sumeragi
