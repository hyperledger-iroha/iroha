import FastpqPaymentAuthorization
import FastpqRoutedDebit
import FastpqRouteHint
import FastpqGrantRendering

/-! The ordinary signed transfer supplies the principal and event key. The
ambient route supplies the scope. The statement supplies the debit path.
A single dictionary lookup joins them. The theorem distinguishes the
pre-admission and post-creation permission iterators.
TODO: derive the ledger view, admission effects, dictionary construction,
successful serialization and runtime calls from the native trace. -/

namespace Fastpq.Security.RoutedPayment
open TransferPolicy (Asset Allowed)
open GrantLookup (Reads Key world ensure)
open GrantRendering (Parameters render)
open ResolvedAuthority (Leg Hint resolve)
open TransactionAuth (actorId)
open AuthenticatedExecution (Evidence)
open FieldRealization FixedAirInputs
open NoritoProof (Bytes)
open ChargedSelection (context)
open PaymentChildren (decoder)
open ComputedPayment (budget)
set_option maxHeartbeats 1300000
set_option maxRecDepth 12288
noncomputable section

/-- Each state supplies its own account and role iterators. Admission
includes the control, custody and receiver gates outside the source model. -/
structure View where
  params : Parameters
  before : RouteHint.State
  after : RouteHint.State
  prior : Reads
  fresh : Reads
  common : Bool
  admit : Asset → Option Bool

def leg (v : View) (d : Evidence) : Leg :=
  RouteHint.leg v.before v.after
    ⟨⟨world (render v.params) v.prior,false,d.action.source,
      RouteHint.snapshot v.before d.action.source⟩,.ambient,v.common,false,none,
      v.admit,RouteHint.snapshot v.after d.action.source,false,none,false⟩

def select (v : View) (d : Evidence) :=
  RoutedDebit.run (leg v d) (.typed (.exactUser (actorId d.tx.payload.authority)))
    (world (render v.params) v.fresh)

def active (v : View) (created : Bool) := if created then v.fresh else v.prior

def holding (x : PayloadWire.Fields) (k : Asset) : Key :=
  ⟨x.call.source,x.call.definition,k.scope⟩

private theorem recover {x : PayloadWire.Fields} {k : Asset}
    (a : k.account = (TransferWire.project x.call).source.account)
    (b : k.definition = (TransferWire.project x.call).source.definition) :
    (holding x k).project = k := by
  exact (Asset.mk.injEq ..).mpr ⟨a.symm,b.symm,rfl⟩

/-- The choice of scope comes from the route. For an explicit scope the
final key is exactly the key signed in the transaction. -/
structure Authorized (v : View) (x : PayloadWire.Fields) (final : Asset)
    (created : Bool) : Prop where
  source : (holding x final).project = final
  fixed : x.call.scope ≠ none → final = (TransferWire.project x.call).source
  checks : ∃ old picked h,
    resolve (RouteHint.snapshot v.before (TransferWire.project x.call).source)
      (TransferWire.project x.call).source none = some old ∧
    RouteHint.transfer v.before (TransferWire.project x.call).source = some h ∧
    resolve (RouteHint.snapshot v.before (TransferWire.project x.call).source)
      (TransferWire.project x.call).source h = some picked ∧
    (ensure (render v.params) v.prior x.authority (holding x old)).pass = true ∧
    (ensure (render v.params) v.prior x.authority (holding x picked)).pass = true ∧
    v.admit picked = some created ∧
    RouteHint.Final v.after (TransferWire.project x.call).source picked created final
  permission : (ensure (render v.params) (active v created) x.authority (holding x final)).pass = true

theorem allowed {v x k created} (ok : Authorized v x k created) :
    Allowed (world (render v.params) (active v created)) (actorId x.authority) k := by
  have grant := (GrantRendering.allowed_iff ..).mp ok.permission
  rw [ok.source] at grant
  exact grant

theorem choices {v x k created} (ok : Authorized v x k created)
    (coherent : RouteHint.route v.before = v.before.world) :
    ∃ old picked, v.admit picked = some created ∧
      (picked = old ∨ RouteHint.Rehint v.before (TransferWire.project x.call).source old picked) ∧
      (ensure (render v.params) v.prior x.authority (holding x picked)).pass = true := by
  obtain ⟨old,picked,_,r,t,s,_,p,a,_⟩ := ok.checks
  exact ⟨old,picked,a,RouteHint.choices coherent r t s,p⟩

private theorem last {v : View} {d : Evidence} {picked k : Asset} {created : Bool}
    (f : ResolvedAuthority.finish (leg v d)
      (ResolvedAuthority.retain (leg v d).mode created picked) = some k) :
    RouteHint.Final v.after d.action.source picked created k := by
  cases created <;> cases gate : RouteHint.globalRoute v.after d.action.source <;>
    cases read : RouteHint.transfer v.after d.action.source <;>
    simp [leg,RouteHint.leg,ResolvedAuthority.finish,ResolvedAuthority.retain,
      RouteHint.Final,gate,read] at f ⊢ <;> exact f

theorem authorized {v : View} {d : Evidence} {x : PayloadWire.Fields} {k : Asset}
    (signer : x.authority = d.tx.payload.authority)
    (action : TransferWire.project x.call = d.action)
    (ok : (select v d).1 = some k) :
    ∃ created, Authorized v x k created := by
  have user : ResolvedAuthority.Entry.check
      (.typed (.exactUser (actorId d.tx.payload.authority))) =
      some (.exactUser (actorId d.tx.payload.authority)) := rfl
  obtain ⟨old,h,picked,created,b,i,s,p,a,f,late⟩ := (RoutedDebit.user_iff user).mp ok
  obtain ⟨_,debit,kind,r,first⟩ := (ResolvedAuthority.checked_iff ..).mp b
  rw [user] at kind
  cases kind
  obtain ⟨oa,od,_⟩ := ResolvedAuthority.identity r
  obtain ⟨pa,pd,_⟩ := ResolvedAuthority.identity s
  obtain ⟨ka,kd,fixed⟩ := RoutedDebit.final_identity user ok
  have named : (TransferWire.project x.call).source = (leg v d).ctx.event :=
    congrArg TransactionAuth.Transfer.source action
  have original := recover (x := x) (oa.trans (congrArg Asset.account named.symm))
    (od.trans (congrArg Asset.definition named.symm))
  have selected := recover (x := x) (pa.trans (congrArg Asset.account named.symm))
    (pd.trans (congrArg Asset.definition named.symm))
  have final := recover (x := x) (ka.trans (congrArg Asset.account named.symm))
    (kd.trans (congrArg Asset.definition named.symm))
  refine ⟨created,final,?_,?_,?_⟩
  · intro explicit
    rw [named]
    exact fixed (by rw [← named]; exact explicit)
  · refine ⟨old,picked,h,?_,?_,?_,?_,?_,a,?_⟩
    · rw [named]; exact r
    · rw [named]; exact i
    · rw [named]; exact s
    · rw [GrantRendering.allowed_iff,original,signer]
      exact first
    · rw [GrantRendering.allowed_iff,selected,signer]
      exact p
    · rw [named]
      exact last f
  · rw [GrantRendering.allowed_iff,final,signer]
    cases created <;> exact late

/-- Build the ordinary gate from the route, the two-lookup match and the
executed entry. The permission comes from the routed token checks. -/
theorem gate {v x k created} {request : TransferAdmission.Request} {src : StatementBinding.Source}
    (ok : Authorized v x k created)
    (reads : request.world = world (render v.params) (active v created))
    (signer : request.actor = actorId x.authority)
    (debit : request.key (src.fixed.statement.updates 0).path = some k)
    (matched : TransferAdmission.Matched request src)
    (applied : EffectExecution.applyEntry request.before request.entry =
      some (TransferAdmission.afterState request)) :
    TransferAdmission.gate request src = true := by
  have fields := matched
  obtain ⟨_,_,stmt,_,_,_,source,_⟩ := fields
  rw [stmt] at debit
  have eq := Option.some.inj (source.symm.trans debit)
  apply (TransferAdmission.gate_iff ..).mpr
  refine ⟨?_,matched,applied⟩
  rw [reads,signer,eq]
  exact allowed ok

/-- The resolved holding and the submitted debit refer to the same
dictionary entry. The route has its own reads and need not assume the
permission used by the independent admission gate. -/
theorem submitted {σ : Type} (v : Verifier.Profile Base Extension) (p : Bytes)
    (h : StatementVerifier.Program) (code : RustLib.Failure → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) (q : IteratorExecution.Request) (calls : Oracle.Table)
    {cfg ptr s state d} {view : View} {k : Asset}
    (ok : ChargedSelection.execute v p h code f (decoder (budget cfg) ptr s)
      q calls = some (d,state))
    (route : (select view d).1 = some k)
    (debit : q.ctx.request.key (q.candidate.source.fixed.statement.updates 0).path = some k) :
    ∃ a t x created, IteratorExecution.Verified v p h code f q calls a t d state ∧
      PaymentEvidence.Bound (budget cfg) ptr s (context a t) q.signedBytes d ∧
      PaymentAuthorization.AtPaths q.ctx.request q.candidate.source.fixed.statement d ∧
      PayloadWire.Valid x ∧ d.tx.payloadBytes = PayloadWire.encode x ∧
      x.authority = d.tx.payload.authority ∧ TransferWire.project x.call = d.action ∧
      k = q.ctx.request.source ∧ Authorized view x q.ctx.request.source created ∧
      Allowed (world (render view.params) (active view created))
        q.ctx.request.actor q.ctx.request.source ∧
      d.ordinal.toNat = q.position ∧ LocatedPayment.EveryWitness v h q a t d := by
  obtain ⟨a,t,_,verified,bound,paths,pos,wit,_⟩ :=
    PaymentAuthorization.submitted v p h code f q calls ok
  change PaymentAuthorization.AtPaths a.input.ctx.request _ d at paths
  rw [verified.ctx] at paths
  obtain ⟨_,x,_,_,parse,proj,body,_⟩ := bound.trace
  obtain ⟨_,valid,raw⟩ := PayloadWire.parse_iff.mp parse
  have signer : x.authority = d.tx.payload.authority :=
    congrArg TransactionAuth.Payload.authority proj
  have ins := paths.instruction
  rw [← proj] at ins
  have act : TransferWire.project x.call = d.action :=
    TransactionAuth.Instruction.transfer.inj (List.cons.inj ins).1
  have same := Option.some.inj (debit.symm.trans paths.debit)
  subst k
  obtain ⟨created,checked⟩ := authorized signer act route
  refine ⟨a,t,x,created,verified,bound,paths,valid,body.symm.trans raw,signer,act,rfl,
    checked,?_,pos,wit⟩
  rw [← paths.actor,← signer]
  exact allowed checked

end
end Fastpq.Security.RoutedPayment
