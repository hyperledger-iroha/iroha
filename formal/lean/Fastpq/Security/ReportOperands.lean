import Fastpq.Security.ReportVerifier
import Fastpq.Security.ReportInputs

/-! Marshal the two successful tuples, the slice length, the terminal
vector length and the four digest limbs. All unrelated fields of the
decoded object and caller may vary. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct DeepProof {

namespace Fastpq.Security.ReportOperands
open ReportMachine ReportInputs FieldRealization FixedAirInputs VerifierSchedule
open Codegen (radix)
open BodyArguments (Inputs)
noncomputable section
set_option maxRecDepth 8192
set_option maxHeartbeats 3000000

def prepare (x : Inputs UInt64) (a : Args) : Inputs UInt64 :=
  {x with length := a.bytes.toUInt64
          decoded := fun
            | 29 => a.terminal.toUInt64
            | 30 => a.root.toUInt64
            | 31 => (a.root/radix).toUInt64
            | 32 => (a.root/radix/radix).toUInt64
            | 33 => (a.root/radix/radix/radix).toUInt64
            | i => x.decoded i}

def counts (a : Args) : Counts :=
  ⟨a.firstLeaves.toUInt64,a.firstParents.toUInt64,a.folds.toUInt64,
    a.friLeaves.toUInt64,a.friParents.toUInt64⟩

theorem digest (n : Nat) (small : n < 256^32) :
    pack n.toUInt64 (pack (n/radix).toUInt64
      (pack (n/radix/radix).toUInt64 (pack (n/radix/radix/radix).toUInt64 0))) = n := by
  have high : n/radix/radix/radix < radix := by simp only [radix] at *; omega
  change n%radix + radix*(n/radix%radix + radix*(n/radix/radix%radix +
    radix*(n/radix/radix/radix%radix + radix*0))) = n
  rw [Nat.mul_zero,Nat.add_zero,Nat.mod_eq_of_lt high,Nat.mod_add_div,Nat.mod_add_div,Nat.mod_add_div]

theorem narrow (n : Nat) (small : n < 2^64) : n.toUInt64.toNat = n :=
  Nat.mod_eq_of_lt small

theorem exact_args (x : Inputs UInt64) (a : Args) (small : a.root < 256^32)
    (sizes : ∀ n ∈ [a.bytes,a.terminal,a.firstLeaves,a.firstParents,a.folds,a.friLeaves,a.friParents],
      n < 2^64) : args (prepare x a) (counts a) = a := by
  simp only [List.forall_mem_cons] at sizes
  obtain ⟨lb,lt,ll,lp,lf,lfl,lfp,_⟩ := sizes
  change Args.mk (pack a.root.toUInt64 (pack (a.root/radix).toUInt64
    (pack (a.root/radix/radix).toUInt64 (pack (a.root/radix/radix/radix).toUInt64 0))))
    a.bytes.toUInt64.toNat a.terminal.toUInt64.toNat a.firstLeaves.toUInt64.toNat
    a.firstParents.toUInt64.toNat a.folds.toUInt64.toNat a.friLeaves.toUInt64.toNat
    a.friParents.toUInt64.toNat = a
  rw [digest _ small,narrow _ lb,narrow _ lt,narrow _ ll,narrow _ lp,narrow _ lf,
    narrow _ lfl,narrow _ lfp]

variable (v : Verifier.Profile Base Extension) (p : NoritoProof.Bytes)
  (h : StatementVerifier.Program) (a : Implementation.Submission) (log : Oracle.Table)
  {row : Nat} {q : Receipt}

theorem decision (x : Inputs UInt64)
    (ok : Implementation.decision v p h a log = some (row,q)) :
    let t := ReportVerifier.input v p h a log row q
    args (prepare x t) (counts t) = t := by
  have fit := (ReportBounds.widths v p h a log ok).1
  exact exact_args _ _ fit.rootWidth fit.inputs

end
end Fastpq.Security.ReportOperands
