import ConstructedPayment
import FastpqManifestIdentity
import FastpqStrictSource

/-! A submitted payment uses the strict Rust key predicate and recomputes
the complete ordinary source manifest. The failure event includes missing
authentication, ledger authority, writes or a corresponding AIR witness.
Authentication and the write computation already follow from the payment
check alone. The probability argument concerns the remaining witness. -/
namespace Fastpq.Security.ManifestPayment
open FieldRealization FixedAirInputs VerifierSchedule
open StatementVerifier (Program pub)
open ConcreteAir (Op Sheet)
open Verified (profile scale scale_sq)
open CheckedPayment (Input)
open AuthenticatedExecution (Evidence)
open scoped Classical
noncomputable section
set_option maxHeartbeats 2600000
set_option maxRecDepth 16384

variable (p : NoritoProof.Bytes) (h : Program) (sheet : Sheet) {ops : List Op}

def install (a : Input) : Input := {a with ctx := ManifestEvidence.install a.ctx}

def execute (a : Input) (calls : Oracle.Table) := do
  let d ← StrictSource.admit (install a).ctx a.signed a.item.1.source
  let t ← ConstructedPayment.report p h a calls
  return (d,t)

theorem exact_result (a : Input) (calls : Oracle.Table) :
    execute p h a calls = ConstructedPayment.execute p h (install a) calls := by
  rw [execute,StrictSource.admit_eq,ConstructedPayment.execute,FiatPoint.admit_eq]
  rfl

theorem checked {a : Input} {calls d t} (ok : execute p h a calls = some (d,t)) :
    PaymentInput.admit (ManifestEvidence.install a.ctx) a.signed a.item.1.source = some d ∧
    ConstructedPayment.report p h a calls = some t := by
  rw [exact_result,ConstructedPayment.exact_result] at ok
  obtain ⟨u,input,next⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨v,result,eq⟩ := Option.map_eq_some_iff.mp next
  obtain ⟨rfl,rfl⟩ := Prod.mk.inj eq
  exact ⟨input,result⟩

def Authorized (a : Input) (d : Evidence) :=
  ManifestEvidence.Bound a.ctx a.signed d ∧
  (∃ e, SignedWire.decode a.signed = some e ∧ d.tx.payloadBytes = e.payload ∧
    d.tx.signature = e.signature ∧ d.tx.witness = .ed25519 e.key ∧
    StrictSource.strict e.key = true ∧ StrictSource.verifyEd e.key
      (HashWriter.new PaymentDigest.payment e.payload) e.signature = true) ∧
  TransferPolicy.Allowed a.ctx.request.world a.ctx.request.actor a.ctx.request.source ∧
  ValidationFee.Admitted a.ctx.origin.origin.funded.fees d.tx ∧
  EffectExecution.applyEntry a.ctx.request.before a.ctx.request.entry =
    some (TransferAdmission.afterState a.ctx.request)

theorem authorized {a : Input} {calls d t} (ok : execute p h a calls = some (d,t)) :
    Authorized a d ∧
    BlockReader.admitted a.ctx.origin a.ctx.text a.signed d a.ctx.request a.item.1.source := by
  have auth := (checked p h ok).1
  have g := ((PaymentInput.exact_gate ..).mp auth).2
  obtain ⟨policy,_,writes⟩ := (TransferAdmission.gate_iff ..).mp
    ((Bool.and_eq_true ..).mp g.2.2.1.1.2).2
  have strict := StrictSource.signed ((StrictSource.admit_eq ..).trans auth)
  exact ⟨⟨ManifestEvidence.bound auth,strict,policy,
    (ValidationFee.admit_iff ..).mp g.2.2.2.2,writes⟩,g⟩

theorem manifest {a : Input} {calls d t} (ok : execute p h a calls = some (d,t))
    {src n inv k r} (offered : a.ctx.capture.manifestBytes = ManifestCodec.complete src n inv k r) :
    src = a.ctx.block.source ∧ n.toNat = a.ctx.archive.inventory.length ∧
    inv = ManifestCodec.inventory a.ctx.archive.inventory ∧
    k.toNat = a.ctx.archive.leaves.length ∧ ManifestCodec.tree a.ctx.archive.leaves = some r :=
  ManifestIdentity.stored_frame (authorized p h ok).1.1 offered

theorem witness {a : Input} {calls d t cols} (ok : execute p h a calls = some (d,t))
    (w : LedgerRows.Witness profile h.code sheet a.item.1.source.fixed.statement cols) :
    Authorized a d ∧ BlockReader.Corresponds a.ctx.origin a.ctx.text a.signed d a.ctx.request
      profile h.code sheet a.item.1.source cols := by
  obtain ⟨good,gate⟩ := authorized p h ok
  exact ⟨good,BlockReader.every_witness.mp ⟨gate,w⟩⟩

theorem returned {a : Input} {calls d t} (small : p.length < 2^60)
    (ok : execute p h a calls = some (d,t)) :
    let u := Machine.project a.item
    ∃ proof, NoritoScope.decode u.env (Implementation.wire p u) = some proof ∧
      RetainedPayment.execute p h (ConstructedPayment.prepared p (install a)) LocalLayout.address
        (LocalReceipt.owner p u LocalLayout.blocks LocalLayout.address proof) calls =
          some (d,LocalReceipt.views p u LocalLayout.blocks LocalLayout.address proof,t) := by
  rw [exact_result] at ok
  obtain ⟨proof,wire,_,result⟩ := ConstructedPayment.returned _ _ _ small ok
  exact ⟨proof,wire,result⟩

def wins (a : Input) (calls : Oracle.Table) :=
  ∃ d t, execute p h a calls = some (d,t) ∧
    ¬ (Authorized a d ∧ ∃ cols, BlockReader.Corresponds a.ctx.origin a.ctx.text a.signed
      d a.ctx.request profile h.code sheet a.item.1.source cols)

variable {σ : Type} (f : VerifierReport.Event → σ) (raw : RustLib.Failure → Fin 13 → Nat)

theorem subset (a : Input) (calls : Oracle.Table) :
    wins p h sheet a calls → Machine.wins p h sheet f raw .effect a.item calls := by
  rintro ⟨d,t,result,no⟩
  obtain ⟨good,gate⟩ := authorized p h result
  have accepted := (checked p h result).2
  change (Implementation.decision profile p h (Machine.project a.item) calls).map
    (Codegen.result profile p h (Machine.project a.item) calls) = some t at accepted
  refine ⟨fun sat => no ⟨good,(BlockReader.pointwise gate).mp sat⟩,?_⟩
  rw [Link.mir_eq,Codegen.mir_eq]
  change (Implementation.decision profile p h (Machine.project a.item) calls).isSome = true
  cases eq : Implementation.decision profile p h (Machine.project a.item) calls with
  | none => rw [eq] at accepted; cases accepted
  | some _ => rfl

variable (submit : Nat → Oracle.Table → Input)

def play : {t : Nat} → ReceiptGame.Player t → Oracle.Table → Game.Tree Nat
  | _, .finish w, d =>
    let a := submit w d
    let calls := ByteVerifier.calls profile (pub p h) (Implementation.request p (Machine.project a.item)) d
    .stop (decide (wins p h sheet a calls))
  | _, .read a next, d =>
    if found : a ∈ d.map Prod.fst then
      play (next (Classical.choose (List.mem_map.mp found)).2) d
    else .read (alphabet.values a) (DeepClassical.positive a)
      (fun y => play (next y) ((a,y)::d))

theorem play_le {t : Nat} (player : ReceiptGame.Player t) (d : Oracle.Table) :
    Game.prob (play p h sheet submit player d) ≤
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

include f raw

theorem classical (loaded : ConcreteAir.load ops sheet = some h)
    (player : ReceiptGame.Player (2^40)) :
    Game.prob (play p h sheet submit player []) < 1/2^157 := by
  exact lt_of_le_of_lt (play_le p h sheet f raw submit player [])
    (Machine.classical p h sheet f raw .effect _ loaded player)

open Purified

theorem quantum (loaded : ConcreteAir.load ops sheet = some h) (input : Nat → Input)
    {logs : Nat → Log alphabet} {bs : List (Outcome ℝ logs)}
    (run : Circuit (q77 scale scale_sq) (2^40)
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq))))) :
    readWork (fun w => decide (wins p h sheet (input w) (logs w).calls))
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq)))) ≤
      (1:ℝ)/2^114 := by
  refine le_trans (AdmittedGame.measure _ _ _ ?_)
    (Machine.quantum p h sheet f raw .effect loaded (fun w => (input w).item) run)
  intro w
  rw [decide_eq_true_eq,decide_eq_true_eq]
  exact subset p h sheet f raw _ _

end
end Fastpq.Security.ManifestPayment

#check Fastpq.Security.ManifestPayment.exact_result
#print axioms Fastpq.Security.ManifestPayment.exact_result
#check Fastpq.Security.ManifestPayment.checked
#print axioms Fastpq.Security.ManifestPayment.checked
#check Fastpq.Security.ManifestPayment.authorized
#print axioms Fastpq.Security.ManifestPayment.authorized
#check Fastpq.Security.ManifestPayment.manifest
#print axioms Fastpq.Security.ManifestPayment.manifest
#check Fastpq.Security.ManifestPayment.witness
#print axioms Fastpq.Security.ManifestPayment.witness
#check Fastpq.Security.ManifestPayment.returned
#print axioms Fastpq.Security.ManifestPayment.returned
#check Fastpq.Security.ManifestPayment.subset
#print axioms Fastpq.Security.ManifestPayment.subset
#check Fastpq.Security.ManifestPayment.play_le
#print axioms Fastpq.Security.ManifestPayment.play_le
#check Fastpq.Security.ManifestPayment.classical
#print axioms Fastpq.Security.ManifestPayment.classical
#check Fastpq.Security.ManifestPayment.quantum
#print axioms Fastpq.Security.ManifestPayment.quantum
