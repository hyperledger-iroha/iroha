import FastpqIteratorCached
import FastpqRoutedPayment

/-! Put the two pointer writes and the admitted payment on the same process
map. The loader installs the provider, then resolves both lazy bindings.
The input writes may not occupy the caller's pointer slots. Placement
already gives separation from the provider and from the chosen scratch area.
TODO: derive the input reservation and call conventions from the host. -/
namespace Fastpq.Security.BoundPayment
open IteratorAdmission (Input Prepared memory)
open IteratorLink (External)
open IteratorMapping (Process)
open IteratorFlat (Bank)
open IteratorFixups (File Imports Installed)
open IteratorPlacement (Warm Published cold)
open IteratorProcess (word)
open IteratorMemory (writes record buf)
open ProcessPlacement (Placed Geometry base pick scratch)
open ProcessContinuity (mounted)
open AuthenticatedExecution (Evidence)
open NoritoProof (Bytes)
open ComputedPayment (budget)
open PaymentChildren (decoder)
set_option maxHeartbeats 1600000
set_option maxRecDepth 12288
noncomputable section

/-- Disjointness stated on the raw input allocations and their initial
bytes. In particular it does not assume the value of either pointer. -/
structure Reserved (u : Input) (t : Prepared) : Prop where
  empty : ∀ x i, i < 8 → u.initial (IteratorPlacement.slot u.slide x+i) = none
  separate : ∀ x w, w ∈ writes u.layout t.wire.frames u.limits →
    ReturnBytes.Apart (IteratorPlacement.slot u.slide x) 8 w.addr w.data.length

variable {u : Input} {t : Prepared} {sp b : Nat}

theorem selected_record (live : u.position < t.wire.frames.length) :
    ∃ w ∈ writes u.layout t.wire.frames u.limits,
      w.addr = IteratorProcess.frame u ∧ w.data.length = 24 := by
  let bs := t.wire.frames[u.position]
  refine ⟨record (IteratorProcess.frame u) (buf u.layout u.position bs),?_,rfl,rfl⟩
  apply List.mem_cons_of_mem
  apply List.mem_cons_of_mem
  apply List.mem_cons_of_mem
  apply List.mem_flatMap.mpr
  refine ⟨(bs,u.position),?_,.head _⟩
  exact List.mem_iff_getElem.mpr ⟨u.position,by simp [live],by simp [bs]⟩

theorem untouched (reserve : Reserved u t) (live : u.position < t.wire.frames.length)
    (whereSp : Placed u t sp) (m : Process) (fill : Bank) (x : External) (b : Nat) :
    word (mounted m b sp (sp+112) u t fill) (IteratorPlacement.slot u.slide x) = word m (IteratorPlacement.slot u.slide x) := by
  apply IteratorProcess.untouched
  intro i hi
  have clear : memory u t.wire (IteratorPlacement.slot u.slide x+i) = none := by
    unfold memory IteratorMemory.install
    rw [IteratorMemory.untouched _ _ _ (by
      intro w hw
      have sep := reserve.separate x w hw
      unfold ReturnBytes.Apart at sep
      omega)]
    exact reserve.empty x i hi
  obtain ⟨w,mem,addr,width⟩ := selected_record live
  have sep := reserve.separate x w mem
  unfold ReturnBytes.Apart at sep
  rw [addr,width] at sep
  have frame : ¬(IteratorProcess.frame u ≤ IteratorPlacement.slot u.slide x+i ∧
      IteratorPlacement.slot u.slide x+i < IteratorProcess.frame u+24) := by omega
  have stack : ¬((sp ≤ IteratorPlacement.slot u.slide x+i ∧ IteratorPlacement.slot u.slide x+i < sp+112) ∨
      (sp+112 ≤ IteratorPlacement.slot u.slide x+i ∧ IteratorPlacement.slot u.slide x+i < sp+112+24)) := by
    have away := whereSp.caller
    have size := (IteratorPlacement.segment x).2
    unfold ReturnBytes.Apart at away
    unfold IteratorPlacement.slot
    omega
  simp [mounted,IteratorProcess.mount,stack,frame,clear]

/-- The second store preserves the first target. The mounted input and
scratch bytes preserve both, for either binding order. -/
theorem targets {file : File} {prior orig m next : Process} {links : Imports}
    {r q : Native.Abi.Relation} {x y : External}
    (atBase : Placed u t b) (whereSp : Placed u t sp)
    (reserve : Reserved u t) (prep : IteratorAdmission.prepare u = some t)
    (space : ProcessContinuity.Space u t b sp (sp+112))
    (image : Installed file prior b links orig) (diff : y ≠ x)
    (first : Published u.slide b r x orig (cold u.slide orig) m)
    (second : Published u.slide b q y orig m next) (fill : Bank)
    (fits : ∀ k, fill k < 2^64) :
    ∀ z, Warm u.slide b (mounted next b sp (sp+112) u t fill) z := by
  have linked := (IteratorPlacement.mapped atBase image second.slots).1
  have keep : MappedSelection.Changes b
      (IteratorMapping.load (IteratorFixups.raw file) prior b) next :=
    fun p c lo hi hit prot => (IteratorPlacement.preserved atBase second.slots p lo hi).trans
      (image.changes p c lo hi hit prot)
  have agree := (ProcessContinuity.installed keep prep space atBase.separate fill fits).1
  rw [MappedSelection.resolved atBase.image keep,← MappedSelection.resolved atBase.image agree] at linked
  intro z
  apply IteratorPlacement.warm linked
  rw [untouched reserve (IteratorAdmission.issued prep).live whereSp]
  have both : z = x ∨ z = y := by
    cases x <;> cases y <;> cases z <;> first | contradiction | exact Or.inl rfl | exact Or.inr rfl
  rcases both with rfl|rfl
  · exact (second.other _ (Ne.symm diff)).trans first.read
  · exact second.read

open FieldRealization FixedAirInputs
open IteratorExecution (Request)
open ProcessPlacement (relocate)

variable {σ : Type} (v : Verifier.Profile Base Extension) (p : Bytes)
  (h : StatementVerifier.Program) (raw : RustLib.Failure → Fin 13 → Nat)
  (f : VerifierReport.Event → σ) (q : Request) (calls : Oracle.Table)
  (file : File) (prior : Process) (links : Imports)
  {a : IteratorExecution.Prepared} {d : Evidence} {state : BundleWork.State}

/-- The byte map after both writes supplies the iterator entries. The
initial register bank and the caller's resume operation remain arbitrary
within the width conditions used by the interpreter. -/
def Running (a : IteratorExecution.Prepared) (t : Prepared) (b : Nat)
    (last : Process) (state : BundleWork.State) :=
  let sp := scratch a.input t b
  Placed a.input t sp ∧
  ∀ fill regs : Bank, (∀ k, fill k < 2^64) → regs 29 < 2^64 →
    ∀ caller : ProcessContinuity.Caller,
      let m := mounted last b sp (sp+112) a.input t fill
      (∀ z, Warm a.input.slide b m z) ∧
      a.env.resolver = IteratorMapping.resolver m b ∧ ProcessContinuity.Agrees a.input t m ∧
      IteratorCached.run v raw f b sp (sp+112) a.input t
        (IteratorBatch.contextAt p h a.input a.env calls t.wire)
        state caller t.wire.frames.length 0 m regs BundleWork.initial

def Loaded (a : IteratorExecution.Prepared) (t : Prepared)
    (d : Evidence) (state : BundleWork.State) (b : Nat) : Prop :=
  ∃ place : Placed a.input t b, ∃ moved orig,
    IteratorExecution.Verified v p h raw f (relocate q place.image) calls moved t d state ∧
    moved.input = a.input ∧ moved.owners = a.owners ∧ moved.env.provider = b ∧
    Installed file prior b links orig ∧
    ∀ (r s : Native.Abi.Relation) (x y : External), y ≠ x →
      ∃ mid last, Published moved.input.slide b r x orig (cold moved.input.slide orig) mid ∧
        Published moved.input.slide b s y orig mid last ∧
        Running v p h raw f calls moved t b last state

theorem placed (checked : IteratorFixups.accepts file = true)
    (real : ProcessPlacement.Realized v p h raw f q calls a t d state b)
    (reserve : Reserved a.input t) : Loaded v p h raw f q calls file prior links a t d state b := by
  obtain ⟨place,moved,_,verified,input,owners,_,provider,_,whereSp,space,all⟩ := real
  obtain ⟨orig,image⟩ := IteratorFixups.initialized checked place.image prior links
  refine ⟨place,moved,orig,verified,input,owners,provider,image,?_⟩
  have actual : Placed moved.input t b := input.symm ▸ place
  have reserved : Reserved moved.input t := input.symm ▸ reserve
  intro r s x y diff
  obtain ⟨mid,last,one,two,_,same,_⟩ := IteratorPlacement.pair actual image r s x y diff
  refine ⟨mid,last,one,two,whereSp,?_⟩
  intro fill regs fits fp caller
  have keep : MappedSelection.Changes b
      (IteratorMapping.load (IteratorFixups.raw file) prior b) last :=
    fun p c lo hi hit prot => (same p lo hi).trans (image.changes p c lo hi hit prot)
  have warm := targets actual whereSp reserved verified.batch.prepared space image diff one two fill fits
  obtain ⟨names,agree,run⟩ := all _ _ last keep _ _ space fill regs fits fp caller
  exact ⟨warm,names,agree,IteratorCached.cached whereSp warm run⟩

/-- Keep the signed payload, effect index and all witnesses fixed when
selecting a provider location and publishing both lazy pointers. -/
theorem submitted {cfg ptr tls} {view : RoutedPayment.View} {k : TransferPolicy.Asset}
    (ok : ChargedSelection.execute v p h raw f (decoder (budget cfg) ptr tls)
      q calls = some (d,state))
    (route : (RoutedPayment.select view d).1 = some k)
    (debit : q.ctx.request.key (q.candidate.source.fixed.statement.updates 0).path = some k)
    (checked : IteratorFixups.accepts file = true) :
    ∃ a t x created, IteratorExecution.Verified v p h raw f q calls a t d state ∧
      PaymentEvidence.Bound (budget cfg) ptr tls (ChargedSelection.context a t) q.signedBytes d ∧
      PaymentAuthorization.AtPaths q.ctx.request q.candidate.source.fixed.statement d ∧
      PayloadWire.Valid x ∧ d.tx.payloadBytes = PayloadWire.encode x ∧
      x.authority = d.tx.payload.authority ∧ TransferWire.project x.call = d.action ∧
      k = q.ctx.request.source ∧ RoutedPayment.Authorized view x k created ∧
      d.ordinal.toNat = q.position ∧ LocatedPayment.EveryWitness v h q a t d ∧
      pick a.input t 0 ≤ 130 ∧
      (Reserved a.input t →
        Loaded v p h raw f q calls file prior links a t d state (base (pick a.input t 0))) := by
  obtain ⟨a,t,x,created,verified,bound,paths,valid,body,signer,act,same,auth,_,pos,wit⟩ :=
    RoutedPayment.submitted v p h raw f q calls ok route debit
  have shape := ProcessPlacement.geometry v p h raw f q calls verified
  obtain ⟨_,cap,place⟩ := ProcessPlacement.selected shape 0 (by decide)
  subst k
  exact ⟨a,t,x,created,verified,bound,paths,valid,body,signer,act,rfl,auth,pos,wit,cap,
    placed v p h raw f q calls file prior links checked
      (ProcessPlacement.realized v p h raw f q calls verified place)⟩

end
end Fastpq.Security.BoundPayment
