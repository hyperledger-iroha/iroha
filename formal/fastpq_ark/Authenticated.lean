import Machine
import Fastpq.Security.Payment

/-! Restrict the linked effect experiment to an authenticated transfer
selected from the captured block. The decoder must complete its field
visits. A bad outcome lacks a corresponding authenticated execution
witness for that exact submission. -/

namespace Fastpq.Security.Authenticated
open FieldRealization FixedAirInputs VerifierSchedule
open StatementVerifier (Program pub)
open ConcreteAir (Op Sheet)
open Verified (profile scale scale_sq)
open scoped Classical
noncomputable section

structure Input where
  item : Machine.Input
  request : TransferAdmission.Request
  shift : UInt64
  signed : NoritoProof.Bytes
  text : Payment.Text
  evidence : AuthenticatedExecution.Evidence
  resources : NativeAdmission.Resources NoritoProof.Bytes

variable (p : NoritoProof.Bytes) (h : Program) (sheet : Sheet) {σ : Type}
  (f : VerifierReport.Event → σ) (raw : RustLib.Failure → Fin 13 → Nat)
  {ops : List Op}

def wins (a : Input) (calls : Oracle.Table) :=
  Link.NativeLoading.placement a.shift ∧
  Payment.admitted a.text a.signed a.evidence a.request a.item.1.source ∧
  (¬ ∃ r, Payment.Corresponds a.text a.signed a.evidence a.request profile h.code sheet a.item.1.source r) ∧
  a.item.1.env = Runtime.environment a.resources.thread a.resources.layout
    a.resources.archive a.resources.metered ∧
  (Link.LoadedImage.accepts profile p h a.item.1 calls a.item.2 raw f .effect a.shift = true ∧
    ∃ d, NoritoScope.decode a.item.1.env
      (Implementation.wire p (Codegen.submitted a.item.1 a.item.2)) = some d ∧
      Runtime.Vec.available a.resources.alloc 0 (Runtime.Vec.requests a.resources.layout d) = true ∧
      NativeAdmission.finished a.resources.read 0 (Runtime.Vec.requests a.resources.layout d) = true)

theorem resource_event (a : Input) (calls : Oracle.Table) :
    wins p h sheet f raw a calls ↔ Link.NativeLoading.placement a.shift ∧
    Payment.admitted a.text a.signed a.evidence a.request a.item.1.source ∧
    (¬ ∃ r, Payment.Corresponds a.text a.signed a.evidence a.request profile h.code sheet a.item.1.source r) ∧
    Payment.completed profile p h a.item.1 calls a.item.2 a.resources := by
  rw [Payment.completed_iff]
  unfold wins
  refine and_congr_right fun _ => and_congr_right fun _ => and_congr_right fun _ => ?_
  constructor
  · rintro ⟨env,ok⟩
    exact ⟨env,(NativeAdmission.decision_iff profile p h a.item.1 calls a.item.2 raw f .effect
      a.shift a.resources.read a.resources.alloc a.resources.thread a.resources.layout
      a.resources.archive a.resources.start a.resources.metered env).mp ok⟩
  · exact fun ok => ⟨ok.1,NativeAdmission.loaded profile p h a.item.1 calls a.item.2 raw f
      .effect a.shift a.resources ok⟩

theorem subset (a : Input) (calls : Oracle.Table) :
    wins p h sheet f raw a calls → Machine.wins p h sheet f raw .effect a.item calls := by
  rintro ⟨_,g,no,_,ok,_⟩
  rw [Link.LoadedImage.accepts_eq] at ok
  exact ⟨fun sat => no ((Payment.pointwise g).mp sat),ok⟩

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
end Fastpq.Security.Authenticated

open Fastpq.Security
#check Authenticated.resource_event
#print axioms Authenticated.resource_event
#check Authenticated.classical
#print axioms Authenticated.classical
#check Authenticated.quantum
#print axioms Authenticated.quantum
