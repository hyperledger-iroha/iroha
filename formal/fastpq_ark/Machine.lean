import Linked
import Fastpq.Security.CodegenVerifier
import Fastpq.Security.Linker

/-! Instantiate the two soundness games with the decision reconstructed
from the linked wrappers. Every adaptive submission can supply its own
caller limits. The callback body runs in the Rust library model. -/

namespace Fastpq.Security.Machine
open FieldRealization FixedAirInputs VerifierSchedule
open StatementVerifier (Program pub)
open Implementation (Submission)
open ConcreteAir (Op Sheet)
open Verified (profile scale scale_sq)
open scoped Classical
noncomputable section

abbrev Input := Submission × Codegen.Segment
def project (a : Input) := Codegen.submitted a.1 a.2

variable (p : NoritoProof.Bytes) (h : Program) (sheet : Sheet) {σ : Type}
  (f : VerifierReport.Event → σ) (raw : RustLib.Failure → Fin 13 → Nat)
  (r : Native.Abi.Relation) {ops : List Op}

def wins (a : Input) (calls : Oracle.Table) :=
  ¬ ConcreteAir.Pointwise profile h.code sheet a.1.source.fixed.statement ∧
    Codegen.accepts profile p h a.1 calls a.2 raw f (Link.program r) = true

theorem wins_iff (a : Input) (calls : Oracle.Table) :
    wins p h sheet f raw r a calls ↔ Linked.wins p h sheet f (project a) calls := by
  unfold wins Linked.wins
  rw [Link.program_eq, Codegen.accepts_iff]
  exact Iff.rfl

variable (submit : Nat → Oracle.Table → Input)

def play : {t : Nat} → ReceiptGame.Player t → Oracle.Table → Game.Tree Nat
  | _, .finish w, d =>
    let a := submit w d
    let calls := ByteVerifier.calls profile (pub p h) (Implementation.request p (project a)) d
    .stop (decide (wins p h sheet f raw r a calls))
  | _, .read a next, d =>
    if found : a ∈ d.map Prod.fst then
      play (next (Classical.choose (List.mem_map.mp found)).2) d
    else .read (alphabet.values a) (DeepClassical.positive a)
      (fun y => play (next y) ((a,y)::d))

theorem play_eq {t : Nat} (player : ReceiptGame.Player t) (d : Oracle.Table) :
    play p h sheet f raw r submit player d =
      Linked.play p h sheet f (fun w c => project (submit w c)) player d := by
  induction player generalizing d with
  | finish w =>
    rw [play,Linked.play]
    apply congrArg Game.Tree.stop
    apply Bool.eq_iff_iff.mpr
    rw [decide_eq_true_eq,decide_eq_true_eq]
    exact wins_iff p h sheet f raw r _ _
  | read a next ih =>
    rw [play,Linked.play]
    split
    · exact ih _ _
    · apply congrArg (Game.Tree.read (alphabet.values a) (DeepClassical.positive a))
      funext y
      exact ih y _

theorem classical (loaded : ConcreteAir.load ops sheet = some h)
    (player : ReceiptGame.Player (2^40)) :
    Game.prob (play p h sheet f raw r submit player []) < 1/2^157 := by
  rw [play_eq]
  exact Linked.classical _ _ _ _ _ loaded player

open Purified

theorem quantum (loaded : ConcreteAir.load ops sheet = some h) (input : Nat → Input)
    {logs : Nat → Log alphabet} {bs : List (Outcome ℝ logs)}
    (run : Circuit (q77 scale scale_sq) (2^40)
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq))))) :
    readWork (fun w => decide (wins p h sheet f raw r (input w) (logs w).calls))
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq)))) ≤
      (1:ℝ)/2^114 := by
  have eq : (fun w => decide (wins p h sheet f raw r (input w) (logs w).calls)) =
      (fun w => decide (Linked.wins p h sheet f (project (input w)) (logs w).calls)) := by
    funext w
    apply Bool.eq_iff_iff.mpr
    rw [decide_eq_true_eq,decide_eq_true_eq]
    exact wins_iff p h sheet f raw r _ _
  rw [eq]
  exact Linked.quantum p h sheet f loaded (fun w => project (input w)) run

end
end Fastpq.Security.Machine

open Fastpq.Security
#check Machine.classical
#print axioms Machine.classical
#check Machine.quantum
#print axioms Machine.quantum
