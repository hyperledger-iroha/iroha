import PlanPublication
import FastpqDispatchMemcmpSelection
import FastpqDispatchNetwork
import FastpqDispatchRetention
import FastpqDispatchQuarantine

/-! Carry the selected external input, its prepared owner, the Network
index and the signed bytes into the proof for one transfer. The selector
receives the two digest returns, uses the platform comparison and returns
the direct origin to the same meter. Both ledger updates belong to the
statement of the supplied AIR witness.

TODO: derive the host's policy, shared Rust borrow, worker and codec
observations, preserved State ranges and process maps from the daemon. -/
namespace Fastpq.Security.PlanComparison
open DispatchNetwork (Borrow current)
open ChargedSelection (context)
open DispatchCopy (Bytes word)
open DispatchGuards (Trace)
open DispatchJournal (journal)
open DispatchOriginLayout (unpack read write)
open DispatchProvenance (Returned Run)
open DispatchHandoff (Words)
open DispatchScope (State)
open PlanBounds (Input CoreInput Captured execute)
open AuthenticatedExecution (Evidence)
open StatementVerifier (Program)
open ConcreteAir (Sheet)
open Verified (profile)
set_option maxHeartbeats 800000
set_option maxRecDepth 16384

/-- Use the External borrow from the recovered slot. Step the four
MIR rows up to ExecutionFeeInput::new. Its reference argument is
passed in X0 under the development arm64 convention. -/
def prepare (wire : NoritoProof.Bytes) (owner state first : Nat)
    (initial : DispatchConstructor.Cpu) : Option DispatchConstructor.Cpu := do
  let tx ← PaymentInput.extract wire
  let s : DispatchFeeMir.Source := ⟨owner,tx,first⟩
  let env := DispatchFeeMir.write (DispatchFeeMir.write (fun _ _ => none)
    "external" 1 (.external s)) "external" 2 (.state state)
  let args ← (DispatchFeeMir.before.take 4).foldlM DispatchFeeMir.step env
  let .tx arg ← args "fee_input" 1 | none
  return DispatchConstructor.put initial 0 arg.owner

theorem prepared {wire : NoritoProof.Bytes} {d : Evidence}
    (signed : PaymentInput.extract wire = some d.tx)
    (single : d.tx.payload.instructions = [.transfer d.action])
    (ptr state first : Nat) (initial : DispatchConstructor.Cpu) :
    let s : DispatchFeeMir.Source := ⟨ptr,d.tx,first⟩
    prepare wire ptr state first initial = some (DispatchConstructor.put initial 0 ptr) ∧
    ∃ env, DispatchFeeMir.execute s state = some env ∧
      env "signed" 55 = some (.fee s) ∧ env "signed" 63 = some (.tx s) ∧
      env "validate" 5 = some (.tx s) ∧ env "body" 6 = some (.tx s) ∧
      env "meter" 4 = some (.fee s) ∧ env "meter" 13 = some (.tx s) ∧
      DispatchFeeMir.finish env = some (DispatchFeeMir.target s state) := by
  refine ⟨?_,DispatchFeeMir.projected (d := d) _ _ single⟩
  rw [prepare,signed]
  rfl

/-- The entry index and the transaction pointer come from the selected
block slot. The instruction ordinal inside this transaction is zero. -/
def Bound (i : Input) (d : Evidence) (owner : Borrow) : Prop :=
  let c := current d
  ∀ {σ : Type} (s : State σ) init (initial : DispatchConstructor.Cpu),
    let ctor := DispatchConstructor.put initial 0 owner.ptr.toNat
    DispatchConstructor.Layout ctor →
    ∀ r l t u, DispatchLifecycle.Layout r l t u → DispatchMeter.Input d r →
    r 3 = ctor.reg 8 →
    DispatchGuardFrame.Protected ctor (r 1) →
    DispatchNetwork.Frame d s ctor.mem (r 1) →
    DispatchDigest.Protected ctor (r 1) →
    DispatchSlot.Layout ctor.mem (ctor.reg 0) (r 4) 1 →
    DispatchProvenance.Apart (r 1) (journal ctor.mem (r 1)) (l+608+6452) →
    DispatchProvenance.Apart (r 1) (journal ctor.mem (r 1)) (l+608+9360) →
    ∀ (a stack scratch : Words) (privateStack lifeStack : Bytes) (spill stale : Nat)
      (noise : Nat → Words) (caller slots : Words) (z profile : Bool),
      let m := (DispatchConstructor.returned init ctor).mem
      prepare i.request.signedBytes owner.ptr.toNat (r 1) (r 4) initial = some ctor ∧
      DispatchConstructor.heap init ctor (r 3) = owner.ptr.toNat ∧
      (DispatchConstructor.inspect init ctor).reg 0 = owner.ptr.toNat ∧
      (∃ env, let src : DispatchFeeMir.Source := ⟨owner.ptr.toNat,d.tx,r 4⟩
              DispatchFeeMir.execute src (r 1) = some env ∧
              env "meter" 13 = some (.tx src) ∧
              DispatchFeeMir.finish env = some (DispatchFeeMir.target src (r 1))) ∧
      DispatchNetwork.Stored ctor.mem (r 1) owner.index (owner.entry d.env) ∧
      word ctor.mem (r 1+328) = d.origin.leaf.entryIndex.toNat ∧
      journal m (r 1) = journal ctor.mem (r 1) ∧
      ∃ out o x,
        let result := write m (l+608+6452) out
        let arg := write result (l+608+9360) out
        Trace d l (ctor.reg 0) r a stack scratch m privateStack spill stale out x ∧
        (∀ _frame : DispatchCache.Layout (ctor.reg 0) (l+176),
          DispatchLookup.Cases d.tx.payloadBytes (ctor.reg 0) (l+176)) ∧
        o = .directNetworkInstruction 0 ∧
        DispatchMemcmpSelection.Selected d c l owner.ptr.toNat r a stack m privateStack stale out ∧
        Returned d s c l (r 1) (ctor.reg 0) (r 4) m privateStack spill stale out o ∧
        DispatchMeter.Metered d r (l+608) a stack (word m) scratch result x ∧
        DispatchOrigin.Delivered i.request.signedBytes d r (l+608) a stack (word m) scratch result x (ctor.reg 0) ∧
        unpack (x.slot 9360) (x.slot 9368) = out ∧ read arg (x.reg 1) = out ∧
        Run i.request.signedBytes d i.initial i.record.finalWorld s r l t u x arg lifeStack out o scratch noise caller slots z profile

theorem bound {i : Input} {d : Evidence} {owner : Borrow}
    (run : PlanPublication.Bound i d)
    (signed : PaymentInput.extract i.request.signedBytes = some d.tx)
    (single : d.tx.payload.instructions = [.transfer d.action])
    (idx : owner.index = d.origin.leaf.entryIndex.toUInt64)
    (bytes : d.tx.payloadBytes = owner.envelope.payload) : Bound i d owner := by
  intro σ s init initial ctor ok r l t u frame input fee protect net intact layout first second
    a stack scratch privateStack lifeStack spill stale noise caller slots z profile
  obtain ⟨made,env,executed,_,_,_,_,_,read,final⟩ :=
    prepared signed single owner.ptr.toNat (r 1) (r 4) initial
  have same : ctor.reg 0 = owner.ptr.toNat := rfl
  obtain ⟨_,_,_,_,stored,_,loaded⟩ := DispatchConstructor.verified init ctor ok
  have key : owner.entry d.env = DispatchOrigin.digest d := by
    unfold DispatchOrigin.digest; rw [bytes]; rfl
  obtain ⟨before,during,prior,last⟩ := net.stores
  rw [← idx,← key] at prior
  have stores := DispatchNetwork.preserved (DispatchNetwork.writer idx bytes prior) last
  obtain ⟨view,flags,_,pos⟩ := DispatchNetwork.fields net
  obtain ⟨addr,out,o,x,trace,cases,sel,returned,rest⟩ :=
    run s (current d) init ctor ok r l t u frame input fee protect flags intact view layout
      first second a stack scratch privateStack lifeStack spill stale noise caller slots z profile
  have cmp := DispatchMemcmpSelection.selected trace (DispatchDigest.fields init ok intact view) sel
  rw [same] at cmp
  refine ⟨made,?_,loaded.trans same,⟨env,executed,read,final⟩,?_,pos,addr,out,o,x,trace,cases,
    DispatchNetwork.direct net returned.2.2.2.2.1,cmp,returned,rest⟩
  · rw [fee,stored,same]
  · rw [idx,key]
    exact stores

/-- The witness fixes a slot in the recovered block, including its signed
envelope. The prepared-owner ordinal counts only the relevant inputs. -/
def External (i : Input) (c : PaymentInput.Context) (d : Evidence) : Prop :=
  let pos := d.origin.leaf.entryIndex.toNat
  let wire := i.request.signedBytes
  ∃ b x inc, c.origin.material d.block.hash = some b ∧
    b.slots[pos]? = some ⟨.external x.ptr wire,x.lane,x.space⟩ ∧
    b.owners[BlockReader.ordinal b pos]? = some (some x.ptr) ∧
    b.gates[BlockReader.ordinal b pos]? = some (x.ptr,some (40 + (wire.length-1))) ∧
    b.lanes.lookup x.lane = some (some inc) ∧
    x.index = d.origin.leaf.entryIndex.toUInt64 ∧ x.wire = wire ∧
    SignedWire.decode wire = some x.envelope ∧
    d.tx.payloadBytes = x.envelope.payload ∧ d.tx.signature = x.envelope.signature ∧
    d.tx.witness = .ed25519 x.envelope.key ∧ d.tx.payload.instructions = [.transfer d.action] ∧
    x.entry d.env = DispatchOrigin.digest d ∧
    d.origin.tape.entry = ⟨x.entry d.env,.executionCall,some (x.lane,inc),x.space⟩ ∧
    (∀ verdict earlier, verdict pos = true → pos ∉ earlier →
      DispatchNetwork.attempt b (DispatchNetwork.consume (DispatchNetwork.freeze b verdict) earlier)
        d.origin.leaf.entryIndex = some x) ∧
    DispatchAdmission.Selected c d wire b x ∧
    DispatchRetention.Retained c d wire b x ∧
    DispatchQuarantine.Decision c d wire b x ∧ Bound i d x

theorem external {i : Input} {d : Evidence} {c : PaymentInput.Context} {r src}
    (run : PlanPublication.Bound i d)
    (signed : PaymentInput.extract i.request.signedBytes = some d.tx)
    (pos : BlockReader.Position c.origin i.request.signedBytes d)
    (admitted : BlockReader.admitted c.origin c.text i.request.signedBytes d c.request src)
    (auth : ChargedPayment.Authenticated r c i.request.signedBytes d) : External i c d := by
  obtain ⟨b,x,inc,src,slot,owner,gate,lane,index,wire,decoded,payload,sig,witness,single,
    key,tape,execute⟩ := DispatchNetwork.located pos auth.signed
  have selected := DispatchAdmission.selected admitted auth signed decoded slot index wire execute
  exact ⟨b,x,inc,src,slot,owner,gate,lane,index,wire,decoded,payload,sig,witness,single,
    key,tape,execute,selected,DispatchRetention.retained admitted src slot selected,
    DispatchQuarantine.decision key signed decoded slot selected,
    bound run signed single index payload⟩

theorem captured_witness (p : NoritoProof.Bytes) (h : Program) (sheet : Sheet)
    {σ : Type} (f : VerifierReport.Event → σ) (raw : RustLib.Failure → Fin 13 → Nat)
    {i : CoreInput} {calls d s cols}
    (ok : execute p h f raw i.source.archive.tape.payment calls = some (d,s))
    (air : LedgerRows.Witness profile h.code sheet i.request.candidate.source.fixed.statement cols) :
    Captured p h f raw i calls d s ∧
      BudgetPayment.Authorized p h f raw (PlanBounds.project i.source.archive.tape.payment) calls d s ∧
      BudgetPayment.Corresponds p h sheet f raw (PlanBounds.project i.source.archive.tape.payment) calls d s cols ∧
      DispatchNetwork.Layout ∧
      ∃ a t, let pay := (PlanBounds.project i.source.archive.tape.payment).payment
             PaymentExecution.Bound profile p h raw f pay calls a t d s ∧
             BlockReader.Corresponds (context a t).origin (context a t).text pay.request.signedBytes d
               (context a t).request profile h.code sheet
               (IteratorAdmission.submission a.input t).source cols ∧
             External i.source.archive.tape.payment (context a t) d := by
  obtain ⟨cap,auth,corr,ran⟩ := PlanPublication.captured_witness p h sheet f raw (i := i) ok air
  let item := i.source.archive.tape.payment
  have seen := FundedSelection.observed profile p h raw f calls
    (q := PlanPayment.request item.request item.census item.record) (cfg := item.budget)
    (ptr := item.ptr) (tls := item.tls) ok
  obtain ⟨a,t,charged,rows⟩ := corr
  exact ⟨cap,auth,⟨a,t,charged,rows⟩,DispatchNetwork.layout,a,t,charged,rows,
    external ran seen.signed rows.2.2 (BlockReader.every_witness.mpr rows).1
      charged.payment.authenticated⟩

#print axioms prepared
#print axioms bound
#print axioms external
#print axioms captured_witness
end Fastpq.Security.PlanComparison
