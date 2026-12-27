import Machine
import Fastpq.Security.AdmittedGame

/-! Restrict the linked effect experiment to a resolved transfer that
passes the independent ledger check. A bad outcome has no corresponding
authorized execution witness for that exact submission. -/

namespace Fastpq.Security.Authorized
open FieldRealization FixedAirInputs VerifierSchedule
open StatementVerifier (Program pub)
open ConcreteAir (Op Sheet)
open Verified (profile scale scale_sq)
open scoped Classical
noncomputable section

structure Input where
  item : Machine.Input
  request : TransferAdmission.Request
  shift : Int

variable (p : NoritoProof.Bytes) (h : Program) (sheet : Sheet) {σ : Type}
  (f : VerifierReport.Event → σ) (raw : RustLib.Failure → Fin 13 → Nat)
  {ops : List Op}

def wins (a : Input) (calls : Oracle.Table) :=
  TransferAdmission.gate a.request a.item.1.source = true ∧
  (¬ ∃ r, TransferAdmission.Corresponds a.request profile h.code sheet a.item.1.source r) ∧
  Link.Live.accepts profile p h a.item.1 calls a.item.2 raw f .effect a.shift = true

theorem subset (a : Input) (calls : Oracle.Table) :
    wins p h sheet f raw a calls → Machine.wins p h sheet f raw .effect a.item calls := by
  rintro ⟨g,no,ok⟩
  rw [Link.Live.accepts_eq] at ok
  exact ⟨fun sat => no ((TransferAdmission.pointwise g).mp sat),ok⟩

variable (submit : Nat → Oracle.Table → Input)

def play : {t : Nat} → ReceiptGame.Player t → Oracle.Table → Game.Tree Nat
  | _, .finish w, d =>
    let a := submit w d
    let calls := ByteVerifier.calls profile (pub p h) (Implementation.request p (Machine.project a.item)) d
    .stop (decide (wins p h sheet f raw a calls))
  | _, .read a next, d =>
    if found : a ∈ d.map Prod.fst then
      play (next (Classical.choose (List.mem_map.mp found)).2) d
    else .read (alphabet.values a) (DeepClassical.positive a)
      (fun y => play (next y) ((a,y)::d))

theorem play_le {t : Nat} (player : ReceiptGame.Player t) (d : Oracle.Table) :
    Game.prob (play p h sheet f raw submit player d) ≤
      Game.prob (Machine.play p h sheet f raw .effect (fun w c => (submit w c).item) player d) := by
  induction player generalizing d with
  | finish w =>
    rw [play,Machine.play]
    apply AdmittedGame.stop
    exact subset p h sheet f raw _ _
  | read a next ih =>
    rw [play,Machine.play]
    split
    · exact ih _ _
    · exact AdmittedGame.read _ _ _ _ (fun y => ih y _)

theorem classical (loaded : ConcreteAir.load ops sheet = some h)
    (player : ReceiptGame.Player (2^40)) :
    Game.prob (play p h sheet f raw submit player []) < 1/2^157 := by
  exact lt_of_le_of_lt (play_le p h sheet f raw submit player [])
    (Machine.classical p h sheet f raw .effect _ loaded player)

open Purified

theorem quantum (loaded : ConcreteAir.load ops sheet = some h) (input : Nat → Input)
    {logs : Nat → Log alphabet} {bs : List (Outcome ℝ logs)}
    (run : Circuit (q77 scale scale_sq) (2^40)
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq))))) :
    readWork (fun w => decide (wins p h sheet f raw (input w) (logs w).calls))
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq)))) ≤
      (1:ℝ)/2^114 := by
  refine le_trans (AdmittedGame.measure _ _ _ ?_)
    (Machine.quantum p h sheet f raw .effect loaded (fun w => (input w).item) run)
  intro w
  rw [decide_eq_true_eq,decide_eq_true_eq]
  exact subset p h sheet f raw _ _

end
end Fastpq.Security.Authorized

open Fastpq.Security
#check Authorized.classical
#print axioms Authorized.classical
#check Authorized.quantum
#print axioms Authorized.quantum
