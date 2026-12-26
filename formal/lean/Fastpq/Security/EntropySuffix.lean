import Fastpq.Security.EntropyProgram

/-! Fresh random words after a variable number of rejection attempts.
Count a joint observation of the returned pads and the next n words
starting at the actual cursor. The product on the right is derived
from the single input stream, even for tests of the masks and suffix
together. No unused trials are discarded by the sampler. -/

-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn sample_base(
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn sample(plan:
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<

namespace Fastpq.Security.EntropyProgram
open Lean.Grind QuerySampler FixedView Sampling HybridAbort SimulatorLaw
open ProverCoins (parse unpack population)
noncomputable section

private theorem fixed (m n : Nat) (v : Tape → Nat) :
    tally (rawTapes (m+n)) (fun raw => v (raw.take n)) =
      (rawTapes m).length * tally (rawTapes n) v := by
  induction n generalizing v with
  | zero =>
    simp only [Nat.add_zero,List.take_zero,tally_const]
    simp [rawTapes,tapes]
  | succ n ih =>
    unfold rawTapes
    rw [← Nat.add_assoc,Tapes.tally_tapes,Tapes.tally_tapes _ n,
      ← tally_scale]
    apply tally_congr
    intro x _
    simp only [List.take_succ_cons]
    exact ih (fun xs => v (x::xs))

/-- Continue at the first unread word, with no gap up to the attempt
limit. Every score in this module is zero if no pads were returned. -/
private def consume (m n : Nat) (v : Tape → Tape → Nat) (raw : Tape) : Nat :=
  ((fill (base attempts) m raw).map fun (xs,t) => v xs (t.take n)).getD 0

private def next (a m n : Nat) (v : Tape → Tape → Nat) (raw : Tape) : Nat :=
  match base a raw with
  | none => 0
  | some (x,t) => consume m n (fun xs => v (x::xs)) t

private theorem split (m n : Nat) (v : Tape → Tape → Nat) :
    consume (m+1) n v = next attempts m n v := by
  funext raw
  unfold consume next
  rw [fill]
  cases base attempts raw with
  | none => rfl
  | some pair =>
    obtain ⟨x,r⟩ := pair
    simp only [bind,Option.bind,consume]
    cases fill (base attempts) m r <;> rfl

private def integrate (n : Nat) (v : Tape → Tape → Nat) (xs : Tape) (_ : Tape) :=
  tally (rawTapes n) (v xs)

private theorem free (m n k : Nat) (ok : 5*m ≤ k) (v : Tape → Tape → Nat) :
    tally (rawTapes (k+n)) (consume m n v) =
      tally (rawTapes k) (consume m 0 (integrate n v)) := by
  induction m generalizing k v with
  | zero =>
    change tally (rawTapes (k+n)) (fun xs => v [] (xs.take n)) =
      tally (rawTapes k) (fun _ => tally (rawTapes n) (v []))
    rw [fixed,tally_const]
  | succ m ih =>
    rw [split,split]
    have step (a : Nat) (l : Nat) (budget : a + 5*m ≤ l) :
        tally (rawTapes (l+n)) (next a m n v) =
          tally (rawTapes l) (next a m 0 (integrate n v)) := by
      induction a generalizing l with
      | zero =>
        have stop (j : Nat) (w : Tape → Tape → Nat) : next 0 m j w = fun _ => 0 := by
          funext xs; rfl
        rw [stop,stop,tally_const,tally_const,Nat.mul_zero,Nat.mul_zero]
      | succ a recurse =>
        cases l with
        | zero => omega
        | succ l =>
          unfold rawTapes
          rw [Nat.succ_add,Tapes.tally_tapes,Tapes.tally_tapes _ l]
          apply tally_congr
          intro x _
          by_cases small : x < 18446744069414584321
          · have yes (j : Nat) (w : Tape → Tape → Nat) :
                (fun t => next (a+1) m j w (x::t)) =
                  consume m j (fun xs => w (x::xs)) := by
              funext t; simp only [next,base,small,if_true]
            rw [yes,yes]
            exact ih l (by omega) (fun xs => v (x::xs))
          · have no (j : Nat) (w : Tape → Tape → Nat) :
                (fun t => next (a+1) m j w (x::t)) = next a m j w := by
              funext t; simp only [next,base,if_neg small]
            rw [no,no]
            exact recurse l (by omega)
    exact step attempts k (by rw [dimensions.2.2.2.1]; omega)

/-- Count every joint observation of the accepted coordinates and the next
n words by summing over two independent populations with the exact number
of successful rejection histories as a multiplier. -/
theorem joint_coordinates (m n : Nat) (v : Tape → Tape → Nat) :
    tally (rawTapes (5*m+n)) (fun raw =>
      ((fill (base attempts) m raw).map fun (xs,t) => v xs (t.take n)).getD 0) =
    (Tapes.copies modulus rejected 5 1)^m *
      tally (tapes (List.range modulus) m) (fun xs => tally (rawTapes n) (v xs)) := by
  change tally (rawTapes (5*m+n)) (consume m n v) = _
  rw [free _ _ _ (Nat.le_refl _)]
  have counted := stream_count m 0 (fun xs => tally (rawTapes n) (v xs))
  rw [Nat.add_zero,Nat.pow_zero,Nat.one_mul] at counted
  rw [← counted]
  apply tally_congr
  intro raw _
  rw [← discard]
  unfold consume
  cases fill (base attempts) m raw <;> rfl

variable {B K : Type} [Field B] [Field K]

/-- The producer may give its RNG directly to a continuation. Its next n
successful word reads are fresh even after conditioning on the returned
triple of masks. The calculation uses one independently sampled stream. -/
theorem joint (g : K) (n : Nat) (v : Coins B K → Tape → Nat) :
    tally (rawTapes (5*maskCount+n)) (fun raw =>
      ((sample raw).map fun (b,t) => v (b.coins g) (t.take n)).getD 0) =
    (Tapes.copies modulus rejected 5 1)^maskCount *
      tally (population g) (fun c => tally (rawTapes n) (v c)) := by
  rw [population,tally_map,
    ← joint_coordinates maskCount n (fun xs => v (unpack g (parse maskCount xs)))]
  apply tally_congr
  intro raw _
  have h : (sample raw).map (fun (b,t) => (b.words,t)) =
      fill (base attempts) maskCount raw := by
    rw [← dimensions.1]
    exact flat _ _ _ _
  rw [← h]
  cases ok : sample raw with
  | none => rfl
  | some pair =>
    obtain ⟨b,t⟩ := pair
    simp only [Option.map_some,Option.getD_some,indexing g ok]

end
end Fastpq.Security.EntropyProgram
