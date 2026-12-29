import BundlePayment
import FastpqIteratorBatch

/-! A single selected effect, starting with the outer wire, the signed
transaction bytes and an ordered publication history. The statement and
the starting world are typed. The submitter may choose any layout meeting
the allocation contract. No successful preparation is assumed. -/
namespace Fastpq.Security.IteratorPayment
open FieldRealization FixedAirInputs VerifierSchedule
open StatementVerifier (Program pub)
open ConcreteAir (Op Sheet)
open Verified (profile scale scale_sq)
open IteratorAdmission (Prepared prepare submission memory)
open AuthenticatedExecution (Evidence)
open scoped Classical
noncomputable section
set_option maxHeartbeats 2600000
set_option maxRecDepth 16384

structure Input where
  request : IteratorAdmission.Input
  frame : PaymentDecision.Frame

variable (p : NoritoProof.Bytes) (h : Program) (sheet : Sheet) {ops : List Op}
  {σ : Type} (f : VerifierReport.Event → σ) (raw : RustLib.Failure → Fin 13 → Nat)

def selected (i : Input) (t : Prepared) : BundlePayment.Input :=
  let u := i.request
  let c := BundleSelection.canonical (IteratorAdmission.context u t)
  ⟨⟨(submission u t,u.limits),u.signedBytes,c,i.frame⟩,t.args,memory u t.wire,u.slide,u.mapped⟩

/-- Failed preparation needs a total query address in the game. It has no
accepting branch. The projection lemma below excludes this case. -/
def project (i : Input) : BundlePayment.Input :=
  selected i ((prepare i.request).getD
    ⟨[],LedgerHistory.index [],⟨[],[]⟩,⟨0,0,0,0,0⟩⟩)

def admit (i : Input) (calls : Oracle.Table) := do
  let t ← prepare i.request
  BundlePayment.admit p h f raw .effect (selected i t) calls

def Bound (i : Input) (calls : Oracle.Table) (d : Evidence) :=
  ∃ t, prepare i.request = some t ∧ IteratorAdmission.Bound i.request t d ∧
    project i = selected i t ∧
    ∃ bs receipt, t.wire.frames[i.request.position]? = some bs ∧
      Implementation.decision profile p h
        (BundleAdmission.submission (submission i.request t) bs i.request.limits) calls = some receipt

theorem projected {i : Input} {calls d} (ok : admit p h f raw i calls = some d) :
    Bound p h i calls d ∧ BundlePayment.admit p h f raw .effect (project i) calls = some d := by
  obtain ⟨t,prepared,pass⟩ := Option.bind_eq_some_iff.mp ok
  have same : project i = selected i t := by rw [project,prepared];rfl
  obtain ⟨gate,bs,l,receipt,entry,decision⟩ :=
    (BundleAdmission.exact_gate profile p h (submission i.request t) calls raw f .effect
      i.request.slide t.args (memory i.request t.wire)
      (BundleSelection.canonical (IteratorAdmission.context i.request t)) i.request.signedBytes
      i.request.mapped d).mp pass
  have b := IteratorAdmission.bound prepared gate
  obtain ⟨frame,atIndex,read⟩ := b.proof
  obtain ⟨rfl,rfl⟩ := Prod.mk.inj (Option.some.inj (entry.symm.trans read))
  exact ⟨⟨t,prepared,b,same,bs,receipt,atIndex,decision⟩,by rw [same];exact pass⟩

def Authorized (i : Input) (calls : Oracle.Table) (d : Evidence) :=
  Bound p h i calls d ∧ ManifestPayment.Authorized (project i).payment d

theorem authorized {i : Input} {calls d} (ok : admit p h f raw i calls = some d) :
    Authorized p h i calls d := by
  obtain ⟨b,pass⟩ := projected p h f raw ok
  obtain ⟨_,t,decision⟩ := BundlePayment.projected p h f raw .effect pass
  exact ⟨b,(ManifestPayment.authorized p h decision).1⟩

def Corresponds (i : Input) (d : Evidence) (cols : LedgerRows.Columns) :=
  let a := (project i).payment
  BlockReader.Corresponds a.ctx.origin a.ctx.text i.request.signedBytes d
    i.request.ctx.request profile h.code sheet a.item.1.source cols

theorem witness {i : Input} {calls d cols} (ok : admit p h f raw i calls = some d)
    (w : LedgerRows.Witness profile h.code sheet i.request.candidate.source.fixed.statement cols) :
    Authorized p h i calls d ∧ Corresponds h sheet i d cols := by
  have pass := (projected p h f raw ok).2
  exact ⟨authorized p h f raw ok,(BundlePayment.witness p h sheet f raw .effect pass w).2⟩

/-- The ordered loop supplies the same successful single-call check and
the returned root at the exact ordinal. -/
theorem batch_admitted {i : Input} (env : IteratorBatch.Environment i.request) {calls d s}
    (ok : IteratorBatch.execute profile p h raw f i.request env calls = some (d,s)) :
    admit p h f raw i calls = some d ∧
    ∃ t, IteratorBatch.Verified profile p h raw f i.request env calls t d s := by
  obtain ⟨t,b⟩ := IteratorBatch.verified profile p h raw f i.request env calls ok
  refine ⟨?_,t,b⟩
  rw [admit,b.prepared]
  exact b.admitted

theorem batch_witness {i : Input} (env : IteratorBatch.Environment i.request) {calls d s cols}
    (ok : IteratorBatch.execute profile p h raw f i.request env calls = some (d,s))
    (w : LedgerRows.Witness profile h.code sheet i.request.candidate.source.fixed.statement cols) :
    Authorized p h i calls d ∧ Corresponds h sheet i d cols ∧
      ∃ t, IteratorBatch.Verified profile p h raw f i.request env calls t d s := by
  obtain ⟨accepted,b⟩ := batch_admitted p h f raw (i := i) env ok
  obtain ⟨auth,rows⟩ := witness p h sheet f raw (i := i) accepted w
  exact ⟨auth,rows,b⟩

def wins (i : Input) (calls : Oracle.Table) :=
  ∃ d, admit p h f raw i calls = some d ∧
    ¬ (Authorized p h i calls d ∧ ∃ cols, Corresponds h sheet i d cols)

theorem subset (i : Input) (calls : Oracle.Table) :
    wins p h sheet f raw i calls → BundlePayment.wins p h sheet f raw .effect (project i) calls := by
  rintro ⟨d,ok,no⟩
  obtain ⟨b,pass⟩ := projected p h f raw ok
  exact ⟨d,pass,fun ⟨auth,w⟩ => no ⟨⟨b,auth⟩,w⟩⟩

variable (submit : Nat → Oracle.Table → Input)

def play : {t : Nat} → ReceiptGame.Player t → Oracle.Table → Game.Tree Nat
  | _, .finish w, d =>
    let i := submit w d
    let calls := ByteVerifier.calls profile (pub p h)
      (Implementation.request p (Machine.project (BundlePayment.project .effect (project i)).item)) d
    .stop (decide (wins p h sheet f raw i calls))
  | _, .read a next, d =>
    if found : a ∈ d.map Prod.fst then
      play (next (Classical.choose (List.mem_map.mp found)).2) d
    else .read (alphabet.values a) (DeepClassical.positive a)
      (fun y => play (next y) ((a,y)::d))

theorem play_le {t : Nat} (player : ReceiptGame.Player t) (d : Oracle.Table) :
    Game.prob (play p h sheet f raw submit player d) ≤
    Game.prob (BundlePayment.play p h sheet f raw .effect (fun w c => project (submit w c)) player d) := by
  induction player generalizing d with
  | finish w =>
    rw [play,BundlePayment.play]
    apply AdmittedGame.stop
    exact subset p h sheet f raw _ _
  | read a next ih =>
    rw [play,BundlePayment.play]
    split
    · exact ih _ _
    · exact AdmittedGame.read _ _ _ _ (fun y => ih y _)

theorem classical (loaded : ConcreteAir.load ops sheet = some h)
    (player : ReceiptGame.Player (2^40)) :
    Game.prob (play p h sheet f raw submit player []) < 1/2^157 :=
  lt_of_le_of_lt (play_le p h sheet f raw submit player [])
    (BundlePayment.classical p h sheet f raw .effect _ loaded player)

open Purified

theorem quantum (loaded : ConcreteAir.load ops sheet = some h) (input : Nat → Input)
    {logs : Nat → Log alphabet} {bs : List (Outcome ℝ logs)}
    (run : Circuit (q77 scale scale_sq) (2^40)
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq))))) :
    readWork (fun w => decide (wins p h sheet f raw (input w) (logs w).calls))
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq)))) ≤
      (1:ℝ)/2^114 := by
  refine le_trans (AdmittedGame.measure _ _ _ ?_)
    (BundlePayment.quantum p h sheet f raw .effect loaded (fun w => project (input w)) run)
  intro w
  rw [decide_eq_true_eq,decide_eq_true_eq]
  exact subset p h sheet f raw _ _

end
end Fastpq.Security.IteratorPayment

#check Fastpq.Security.IteratorPayment.projected
#print axioms Fastpq.Security.IteratorPayment.projected
#check Fastpq.Security.IteratorPayment.authorized
#print axioms Fastpq.Security.IteratorPayment.authorized
#check Fastpq.Security.IteratorPayment.witness
#print axioms Fastpq.Security.IteratorPayment.witness
#check Fastpq.Security.IteratorPayment.batch_admitted
#print axioms Fastpq.Security.IteratorPayment.batch_admitted
#check Fastpq.Security.IteratorPayment.batch_witness
#print axioms Fastpq.Security.IteratorPayment.batch_witness
#check Fastpq.Security.IteratorPayment.subset
#print axioms Fastpq.Security.IteratorPayment.subset
#check Fastpq.Security.IteratorPayment.play_le
#print axioms Fastpq.Security.IteratorPayment.play_le
#check Fastpq.Security.IteratorPayment.classical
#print axioms Fastpq.Security.IteratorPayment.classical
#check Fastpq.Security.IteratorPayment.quantum
#print axioms Fastpq.Security.IteratorPayment.quantum
