import FastpqPlanPayment
import FastpqFundedAuthority

/-! The external transaction sets both ISI views of the call hash.
Preparation may charge a fee, flush maintenance entries and reserve
another transfer. These operations preserve the call and authority
function. The final staged occurrence carries the hash of the external
payload, the signed actor's digest and the exact principal delta.
TODO: refine the executor, identity memo and prepared digest cache from
native memory, together with the remaining transcript codec operations. -/
-- Rust: crates/iroha_core/src/executor.rs::pub fn execute_transaction(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn compute_entrypoint_hash(
-- Rust: crates/iroha_core/src/state/prepared_transfer_transcript.rs::fn prepare_transfer_occurrence(
-- Rust: crates/iroha_core/src/state/prepared_transfer_transcript.rs::pub(crate) fn apply_with_prepared_transfer_transcripts<T>(
-- Rust: crates/iroha_core/src/fastpq/transfer_digest_plan/accounts.rs::pub(crate) fn authority_digest(
namespace Fastpq.Security.ExecutorEntry
open Iroha Iroha.Isi.Asset Iroha.Isi.Asset.Numeric
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open AuthenticatedExecution (Evidence)
open PlanPayment (Record)
set_option maxHeartbeats 1700000
set_option maxRecDepth 8192

/-- State shared by both the registered transfer and its nested movements. -/
def binding (s : Transcript.State) := (s.call,s.codec.authority)

def key (w : W) := (w.fam.callHash,binding w.fam.transcript)

def Keeps (p : Prog State α) :=
  ∀ {w v x}, p.run w = .ok (x,v) → key v = key w

theorem followed {p : Prog State α} {f : α → Prog State β}
    (h : Keeps p) (k : ∀ x, Keeps (f x)) : Keeps (p >>= f) := by
  intro w v x ok
  obtain ⟨a,_,one,two⟩ := bind_ok_iff.mp ok
  exact (k a two).trans (h one)

theorem read_key (f : W → Except Err α) : Keeps (read f) := by
  intro w v x ok
  exact congrArg key (read_ok.mp ok).2

theorem settled (k : AssetKey) : Keeps (settle k) := by
  intro w v x ok
  rw [settle,Prog.run_lift] at ok
  dsimp only [maintenanceLens] at ok
  cases step : (Maintenance.settle k).run ⟨w.ledger,w.authz,w.fam.maintenance⟩ with
  | error _ => simp [step] at ok
  | ok pair =>
    rcases pair with ⟨⟨⟩,m⟩
    simp only [step,Except.ok.injEq,Prod.mk.injEq] at ok
    rw [← ok.2]
    rfl

private theorem bind_ok {r : Except Err α} {f : α → Except Err β} {x : β} :
    (r >>= f) = .ok x ↔ ∃ y, r = .ok y ∧ f y = .ok x := by
  cases r <;> simp [Bind.bind,Except.bind]

theorem observed (k : AssetKey) : Keeps (observe k) := by
  intro w v x ok
  cases x
  obtain ⟨s,done,rfl⟩ := mutate_ok.mp ok
  obtain ⟨r,_,tail⟩ := bind_ok.mp done
  cases r with
  | none => cases tail; rfl
  | some r =>
    obtain ⟨_,_,rest⟩ := bind_ok.mp tail
    split at rest
    · cases rest; rfl
    · simp only [bind_ok,Pure.pure,Except.pure,Except.ok.injEq] at rest
      repeat' obtain ⟨_,_,rest⟩ := rest
      rfl

theorem controlled (k : AssetKey) (r : Controls.Record) : Keeps (updateControl k r) := by
  intro w v x ok
  cases x
  obtain ⟨_,_,seen,rest⟩ := bind_ok_iff.mp ok
  obtain ⟨_,rfl⟩ := view_ok_iff.mp seen
  obtain ⟨_,_,one,two⟩ := bind_ok_iff.mp rest
  obtain ⟨s,done,rfl⟩ := mutate_ok.mp two
  obtain ⟨_,_,eq⟩ := bind_ok.mp done
  cases eq
  have h := settled _ one
  exact h

theorem touched (u : RetailDay.UsageUpdate) : Keeps (putRetail u) := by
  intro w v x ok
  cases x
  obtain ⟨s,done,rfl⟩ := mutate_ok.mp ok
  obtain ⟨_,_,eq⟩ := bind_ok.mp done
  cases eq
  rfl

theorem marked (p : Plan) : Keeps (recordPayment p) := by
  intro w v x ok
  cases x
  obtain ⟨s,done,rfl⟩ := mutate_ok.mp ok
  obtain ⟨_,_,eq⟩ := bind_ok.mp done
  cases eq
  rfl

theorem unchanged (x : α) : Keeps (pure x) := by
  intro w v _ ok
  exact congrArg key (pure_ok_iff.mp ok).2

theorem persisted (p : Plan) : Keeps (persistPlan p) := by
  unfold persistPlan
  cases p.controlAfter <;> cases p.retail
  all_goals first
    | apply unchanged
    | apply touched
    | apply followed
  all_goals first | apply unchanged | apply controlled | intro _; first | apply unchanged | apply touched

theorem seen_key : Keeps (view : Prog State W) := by
  intro w v x ok
  exact congrArg key (view_ok_iff.mp ok).2

theorem result_key (r : Except Err α) : Keeps (readResult (σ := State) r) := by
  intro w v x ok
  exact congrArg key (readResult_ok.mp ok).2

theorem require_key (c : Bool) (e : Err) : Keeps (require (σ := State) c e) := by
  intro w v x ok
  exact congrArg key (require_ok_iff.mp ok).2

theorem ledger_key (e : LedgerEvent) : Keeps (ledger (σ := State) e) := by
  intro w v x ok
  obtain ⟨_,_,rfl⟩ := ledger_ok_iff.mp ok
  rfl

theorem changed_key (f : State → State)
    (same : ∀ s, (f s).callHash = s.callHash ∧ binding (f s).transcript = binding s.transcript) :
    Keeps (modifyFam f) := by
  intro w v x ok
  cases modifyFam_ok_iff.mp ok
  exact (Prod.mk.injEq ..).mpr (same w.fam)

theorem indices (l : Ledger) (p : Plan) (rows : List Uid.Usage) :
    Keeps (modifyFam (applyIndices l p rows)) := by
  apply changed_key
  intro f
  unfold applyIndices
  split <;> exact ⟨rfl,rfl⟩

theorem principal_key (p : Plan) : Keeps (principal p) := by
  unfold principal
  refine followed seen_key fun w => followed (result_key _) fun rows =>
    followed (require_key _ _) fun _ => followed (ledger_key (.move _ _ _)) fun _ =>
    followed (indices w.ledger p rows) fun _ =>
    followed (observed p.source) fun _ => ?_
  split <;> first | apply observed | apply unchanged

theorem applied (p : Plan) : Keeps (applyPlan p false) := by
  intro w v x ok
  cases x
  obtain ⟨u,_,_,_,r,h₁,h₂,paid,save⟩ := applyPlan_window ok
  have first : key u = key w := by
    unfold Recorded at r
    split at r
    · exact marked p r
    · exact unchanged _ r
  exact (persisted _ save).trans ((principal_key _ paid).trans
    ((settled _ h₂).trans ((settled _ h₁).trans first)))

theorem debited (k : AssetKey) (q : Nat) : Keeps (debit k q) := by
  unfold debit
  apply followed (read_key _)
  intro src
  apply followed (settled src)
  intro _
  apply followed (read_key _)
  intro amount
  apply followed seen_key
  intro w
  apply followed (ledger_key (.burn src q))
  intro _
  exact followed (changed_key (fun f => holdIndex f w.ledger src true amount)
    (fun _ => ⟨rfl,rfl⟩)) (fun _ => observed src)

theorem burned (a : AccountId) (s : AssetKey) (q : Nat) : Keeps (feeBurn a s q) := by
  unfold feeBurn
  refine followed (read_key _) fun _ => followed (settled _) fun _ =>
    followed (read_key _) fun control => followed (debited _ _) fun _ => ?_
  cases control <;> first | apply unchanged | apply controlled

theorem prepared {a s t q b recv act purpose w p v}
    (keep : Keeps recv) (ok : Prepared a s t q b recv act purpose w p v) : key v = key w := by
  obtain ⟨_,_,_,_,_,hook,_,one,two,_⟩ := ok
  exact (settled _ two).trans ((settled _ one).trans (keep hook))

open Transcript (stage reserveOccurrence mkOcc)

theorem staged (s : Transcript.State) (p : Transcript.Prepared) :
    binding (stage s p) = binding s := by
  cases p with
  | none => rfl
  | some pair => cases pair; rfl

theorem reserved {s c o z} (ok : reserveOccurrence s c o = .ok z) :
    binding z = binding s := by
  obtain ⟨_,_,eq⟩ := bind_ok.mp ok
  cases eq; rfl

theorem singleton {s a call d z occ}
    (ok : Transcript.prepare s a call [d] = .ok (z,occ)) :
    binding z = binding s ∧ ∃ c, Transcript.capture s call = .ok c ∧
      occ = some (mkOcc s.codec a call [d],c) := by
  simp only [Transcript.prepare,List.isEmpty_cons,Bool.false_eq_true,↓reduceIte,
    bind_ok,Pure.pure,Except.pure,Except.ok.injEq,Prod.mk.injEq] at ok
  first
  | obtain ⟨c,get,_,saved,rfl,rfl⟩ := ok
    exact ⟨reserved saved,c,get,rfl⟩
  | obtain ⟨_,_,c,get,_,saved,rfl,rfl⟩ := ok
    exact ⟨reserved saved,c,get,rfl⟩

theorem flushed {s fees z} (ok : Transcript.flushState s fees = .ok z) :
    binding z = binding s := by
  induction fees generalizing s with
  | nil => cases ok; rfl
  | cons x xs ih =>
    unfold Transcript.flushState at ok
    rw [List.foldlM_cons] at ok
    obtain ⟨u,h,rest⟩ := bind_ok.mp ok
    obtain ⟨⟨m,p⟩,prep,eq⟩ := bind_ok.mp h
    cases eq
    exact (ih rest).trans ((staged _ _).trans (singleton prep).1)

theorem wrapped {a h w v} {p : Plan} (ok : Transcript.Wrapped transcriptLens maintenanceLens a h
    [p.toTranscript] (applyPlan p false) w () v) : key v = key w := by
  obtain ⟨f,t,o,u,flush,prep,body,rfl⟩ := ok
  have left := flushed flush
  have right := (singleton prep).1
  have mid := applied p body
  change (u.fam.callHash,binding u.fam.transcript) = (w.fam.callHash,binding t) at mid
  change binding t = binding f at right
  change (u.fam.callHash,binding (stage u.fam.transcript o)) = _
  rw [staged,mid,right,left]
  rfl

theorem fee_move (a d : AccountId) (s t : AssetKey) (q : Nat) :
    Keeps (feeTransfer a d s t q) := by
  intro w v x ok
  cases x
  obtain ⟨_,_,bound,h₁⟩ := bind_ok_iff.mp ok
  obtain ⟨_,_,source,h₂⟩ := bind_ok_iff.mp h₁
  obtain ⟨p,_,prep,h₃⟩ := bind_ok_iff.mp h₂
  obtain ⟨_,_,seen,body⟩ := bind_ok_iff.mp h₃
  have keep := prepared (read_key _) ((prepare_ok ..).mp prep)
  have save := wrapped ((Transcript.wrap_ok ..).mp body)
  exact save.trans ((seen_key seen).trans (keep.trans
    ((read_key _ source).trans (read_key _ bound))))

theorem charged (a d : AccountId) (f : Admission.Fee) : Keeps (charge a d f) := by
  unfold charge
  apply followed (read_key _)
  intro keys
  cases keys.2 <;> first | apply burned | apply fee_move

theorem received (a : AccountId) (t : AssetKey) (q : Nat) : Keeps (ordinaryReceive a t q) := by
  intro w v x ok
  cases x
  unfold ordinaryReceive admit at ok
  rw [Admission.exec_ok_iff] at ok
  split at ok
  · exact congrArg key ok
  · obtain ⟨p,m,_,fee,_,rfl⟩ := ok
    have keep : key m = key w := by
      cases opt : p.fee with
      | none => rw [opt] at fee; exact congrArg key fee
      | some f => rw [opt] at fee; exact charged _ _ f fee
    exact keep

def entry (payload : Bytes) : Hash := HashWriter.new PaymentDigest.payment
  (TransactionAuth.external payload)

def index (h : Hash) := StatementBinding.name h.toList

/-- Both typed views read tx_call_hash. Use the same actor digest for
the singleton transcript and quantity paths. Other actors retain their
own lookup, including treasury calls during admission. Failed decoding
leaves no call for the payment handler. -/
def enter (w : W) (raw : Bytes) : W :=
  let call := (SignedWire.decode raw).map fun e => index (entry e.payload)
  let actor := (FundedSelection.fields raw).map PlanPayment.subject
  let t := w.fam.transcript
  let authority := fun (a : AccountId) =>
    if actor = some a then index (FundedAuthority.authority a.id) else t.codec.authority a
  {w with fam := {w.fam with
    callHash := call
    transcript := {t with call := call, codec := {t.codec with authority := authority}}}}

theorem index_injective : Function.Injective index := by
  intro x y h
  exact Vector.toList_inj.mp (StatementBinding.name_eq h)

/-- Identity in both fields comes from the same payload. The context's
account is recovered from that payload and checked against the signed
transaction in admission. -/
def Initialized (w : W) (h : Hash) (actor : AccountId) (authority : Hash) :=
  w.fam.callHash = some (index h) ∧
  w.fam.transcript.call = some (index h) ∧
  w.fam.transcript.codec.authority actor = index authority

theorem kept {w v h actor authority} (same : key v = key w)
    (start : Initialized w h actor authority) : Initialized v h actor authority := by
  have hc := Prod.mk.inj same
  have ht := Prod.mk.inj hc.2
  exact ⟨hc.1.trans start.1,ht.1.trans start.2.1,
    (congrFun ht.2 actor).trans start.2.2⟩

/-- The wrapped handler successfully reserves and stages a singleton.
The final occurrence contains the exact delta and both identity fields. -/
def Published (v : W) (h authority : Hash) (p : Plan) :=
  ∃ prior o, v.fam.transcript.pending = prior ++ [o] ∧
    o.call = index h ∧ o.authorityDigest = index authority ∧
    o.deltas = [p.toTranscript]

theorem published {w v a h u} {p : Plan}
    (start : Initialized w h a u)
    (ok : Transcript.Wrapped transcriptLens maintenanceLens a (index h)
      [p.toTranscript] (applyPlan p false) w () v) :
    Published v h u p := by
  obtain ⟨f,t,o,m,flush,prep,_,rfl⟩ := ok
  have same : binding f = binding w.fam.transcript := flushed flush
  obtain ⟨_,c,_,rfl⟩ := singleton prep
  refine ⟨m.fam.transcript.pending,mkOcc f.codec a (index h) [p.toTranscript],
    rfl,rfl,?_,rfl⟩
  exact (congrFun (Prod.mk.inj same).2 a).trans start.2.2

/-- The actual signed handler returns this plan and final world. Its
reservation and callback read the identity computed from the same wire. -/
structure Bound (w : W) (raw : Bytes) (r : Record) (d : Evidence) (h : Hash) : Prop where
  digest : entry d.tx.payloadBytes = h
  actor : d.tx.payload.authority = r.message.authority
  action : d.action = TransferWire.project r.message.call
  entered : Initialized (enter w raw) h (LedgerPayment.actor d)
    (FundedAuthority.digest d.tx.payload.authority)
  registered : (Transfer.exec (LedgerPayment.actor d) (LedgerPayment.source d)
    (LedgerPayment.receiver d) d.action.quantity).run (enter w raw) = .ok ((),r.finalWorld)
  principal : ∃ m,
    Initialized m h (LedgerPayment.actor d) (FundedAuthority.digest d.tx.payload.authority) ∧
    Prepared (LedgerPayment.actor d) (LedgerPayment.source d)
      ⟨LedgerPayment.receiver d,(LedgerPayment.source d).definition,.global⟩ d.action.quantity true
      (ordinaryReceive (LedgerPayment.actor d)
        ⟨LedgerPayment.receiver d,(LedgerPayment.source d).definition,.global⟩ d.action.quantity)
      .payment none (enter w raw) r.plan m ∧
    Transcript.Wrapped transcriptLens maintenanceLens (LedgerPayment.actor d) (index h)
      [r.plan.toTranscript] (applyPlan r.plan false) m () r.finalWorld
  final : Initialized r.finalWorld h (LedgerPayment.actor d)
    (FundedAuthority.digest d.tx.payload.authority)
  staged : Published r.finalWorld h (FundedAuthority.digest d.tx.payload.authority) r.plan

theorem bound {q c w r d h}
    (made : PlanPayment.Generated q c (enter w q.signedBytes) r)
    (auth : PaymentInput.Authenticated (PlanPayment.request q c r).ctx q.signedBytes d)
    (seen : FundedSelection.Observed (PlanPayment.request q c r) d)
    (target : q.ctx.selection.tape.entry.hash = h) :
    Bound w q.signedBytes r d h := by
  obtain ⟨e,decoded,bytes,_,_,_,_,hashed,_⟩ := auth
  have digest : entry e.payload = h := hashed.trans target
  have actor := FundedSelection.decoded seen made.wire
  obtain ⟨who,src,dst,qty⟩ := PlanPayment.same_call made seen
  have init : Initialized (enter w q.signedBytes) h (LedgerPayment.actor d)
      (FundedAuthority.digest d.tx.payload.authority) := by
    simp only [Initialized,enter,decoded,made.wire,Option.map_some,digest,← who,↓reduceIte,
      LedgerPayment.actor,FundedAuthority.actor,and_self]
  have ran : (TransferBridge.inspect (LedgerPayment.actor d) (LedgerPayment.source d)
      (LedgerPayment.receiver d) d.action.quantity).run (enter w q.signedBytes) =
      .ok (r.plan,r.finalWorld) := by
    rw [who,src,dst,qty]
    exact made.handler
  obtain ⟨_,m,_,_,prep,call,wrappedOk⟩ := (TransferBridge.inspect_ok ..).mp ran
  have before := kept (prepared (received _ _ _) prep) init
  rw [before.1] at call
  cases Except.ok.inj call
  exact ⟨bytes ▸ digest,actor.1,actor.2,init,(TransferBridge.faithful ..).mpr ⟨_,ran⟩,
    ⟨m,before,prep,wrappedOk⟩,kept (wrapped wrappedOk) before,published before wrappedOk⟩

end Fastpq.Security.ExecutorEntry
