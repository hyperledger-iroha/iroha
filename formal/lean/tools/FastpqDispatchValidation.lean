import FastpqDispatchReceipt

/-! Bare External validation for the authority-paid transfer. Admission
checks the limits and bound Ed25519 key before inspecting a receipt.
Only the signed envelope can supply the step S cache key. A miss runs
verification on the payload. The remaining checks still run on a hit.

TODO: derive the runtime policy and codec observations from the host,
and refine the issuance of batch receipts to the block validator. -/

-- Rust: crates/iroha_core/src/tx.rs::fn validate_entrypoint_with_signature_check(
-- Rust: crates/iroha_core/src/tx.rs::fn verify_signature_for_check(
-- Rust: crates/iroha_core/src/tx.rs::pub(crate) fn validate_with_now_and_signature_check(
-- Rust: crates/iroha_core/src/tx.rs::pub(crate) fn ensure_admission_limits(
-- Rust: crates/iroha_core/src/block.rs::pub(crate) struct VerifiedSignature(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn signed_message_hash<
-- Rust: crates/iroha_core/src/tx.rs::pub(crate) fn signature_admission_failure(
namespace Fastpq.Security.DispatchValidation
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open SignedWire (Envelope)
open AuthenticatedExecution (Evidence)
open DispatchReceipt (Codec Refusal key lookup fits)
open PaymentDigest (payment)
open TransactionAuth (Signed Environment Transfer)
set_option maxRecDepth 8192
set_option maxHeartbeats 1200000
noncomputable section

inductive Decision where
  | reused
  | verified
  | rejected
  | deferred
  deriving DecidableEq

def passed : Decision → Bool
  | .verified | .reused => true
  | _ => false

def equation (e : Envelope) : Bool :=
  StrictSource.verifyEd e.key (HashWriter.new payment e.payload) e.signature

def refuse : Refusal → Decision
  | .local => .deferred
  | .invalid => .rejected

/-- The second traversal runs only after the receipt lookup misses or
when there is no ticket. It has its own encoding budget and result. -/
structure Mode where
  receipt : Codec
  payload : Except Refusal Unit

def direct (m : Mode) (e : Envelope) : Decision :=
  match m.payload with
  | .error err => refuse err
  | .ok () => if equation e then .verified else .rejected

theorem notReused (m e) : direct m e ≠ .reused := by
  cases status : m.payload with
  | error err => cases err <;> simp [direct,status,refuse]
  | ok u => cases u; simp [direct,status]; split <;> simp

theorem directValid {m e} (accepted : passed (direct m e) = true) :
    equation e = true := by
  cases status : m.payload with
  | error err => cases err <;> simp [direct,status,refuse,passed] at accepted
  | ok u =>
    cases u
    cases good : equation e <;> simp [direct,status,good,passed] at accepted ⊢

def signature (m : Mode) (e : Envelope) : Option Hash → Decision
  | none => direct m e
  | some ticket =>
    match lookup m.receipt e with
    | .error err => refuse err
    | .ok actual => if ticket = actual then .reused else direct m e

/-- The bare path can need a second encoding. Its error is relevant
only when a receipt was requested and scratch did not supply the key. -/
def readable (m : Mode) (raw : Bytes) (ticket : Option Hash) : Prop :=
  ticket = none ∨ fits m.receipt raw = true ∨ m.receipt.stream = .ok ()

def ready (m : Mode) (raw : Bytes) (ticket : Option Hash) : Prop :=
  readable m raw ticket ∧ (ticket = some (key raw) ∨ m.payload = .ok ())

theorem missing (m : Mode) (e : Envelope) : signature m e none = direct m e := rfl

theorem presented {raw e} (wire : SignedWire.decode raw = some e) (m : Mode)
    (ticket : Hash) :
    signature m e (some ticket) =
      if fits m.receipt raw then (if ticket = key raw then .reused else direct m e) else
        match m.receipt.stream with
        | .error err => refuse err
        | .ok () => if ticket = key raw then .reused else direct m e := by
  rw [signature,DispatchReceipt.lookup_eq wire]
  cases fits m.receipt raw <;> cases m.receipt.stream with
  | ok u => cases u; rfl
  | error _ => rfl

theorem used {raw e} (wire : SignedWire.decode raw = some e) (m : Mode)
    (ticket : Option Hash) :
    signature m e ticket = .reused ↔
      ticket = some (key raw) ∧ ready m raw ticket := by
  cases ticket with
  | none => simp [missing,notReused]
  | some k =>
    rw [presented wire]
    by_cases same : k = key raw
    · subst k
      cases fit : fits m.receipt raw <;> cases status : m.receipt.stream with
      | ok u => cases u; simp [ready,readable,fit,status]
      | error err => cases err <;> simp [ready,readable,fit,status,refuse]
    · cases fit : fits m.receipt raw <;> cases status : m.receipt.stream with
      | ok u => cases u; simp [notReused,same]
      | error err => cases err <;> simp [notReused,same,refuse]

theorem denied {raw e} (wire : SignedWire.decode raw = some e)
    {m : Mode} (miss : fits m.receipt raw = false) {err} (refused : m.receipt.stream = .error err)
    (ticket : Hash) : signature m e (some ticket) = refuse err := by
  rw [presented wire,miss,refused]; rfl

theorem fallback {raw e m ticket} (wire : SignedWire.decode raw = some e)
    (can : readable m raw ticket) (miss : ticket ≠ some (key raw)) :
    signature m e ticket = direct m e := by
  cases ticket with
  | none => exact missing ..
  | some k =>
    rw [presented wire]
    have diff : k ≠ key raw := fun h => miss (congrArg some h)
    unfold readable at can
    rcases can with nope | fit | streamed
    · cases nope
    · simp [fit,diff]
    · cases fits m.receipt raw <;> simp [streamed,diff]

theorem payloadDenied {raw e m ticket err} (wire : SignedWire.decode raw = some e)
    (can : readable m raw ticket) (miss : ticket ≠ some (key raw))
    (failed : m.payload = .error err) : signature m e ticket = refuse err := by
  rw [fallback wire can miss,direct,failed]

theorem verified {raw e} (wire : SignedWire.decode raw = some e) (m : Mode)
    (ticket : Option Hash) (valid : equation e = true) :
    passed (signature m e ticket) = true ↔ ready m raw ticket := by
  by_cases can : readable m raw ticket
  · by_cases same : ticket = some (key raw)
    · have ok : ready m raw ticket := ⟨can,.inl same⟩
      rw [(used wire m ticket).mpr ⟨same,ok⟩]
      exact iff_of_true rfl ok
    · rw [fallback wire can same]
      cases status : m.payload with
      | ok u => cases u; simp [direct,status,valid,passed,ready,can]
      | error err => cases err <;> simp [direct,status,refuse,passed,ready,can,same]
  · have no : ¬ ready m raw ticket := fun h => can h.1
    have supplied : ticket ≠ none := fun h => can (.inl h)
    obtain ⟨h,rfl⟩ := Option.ne_none_iff_exists'.mp supplied
    have miss : fits m.receipt raw = false := Bool.eq_false_iff.mpr fun h => can (.inr (.inl h))
    cases status : m.receipt.stream with
    | ok u => cases u; exact False.elim (can (.inr (.inr status)))
    | error err =>
      rw [denied wire miss status h]
      cases err <;> simp [refuse,passed,no]

/-- A ticket for a valid wire. This does not assert issuance. Only the
particular submitted pair needs the stated envelope-binding premise. -/
def ValidTicket (original : Bytes) (ticket : Hash) : Prop :=
  ∃ e, SignedWire.decode original = some e ∧ equation e = true ∧ ticket = key original

theorem authentic {raw original e m ticket}
    (wire : SignedWire.decode raw = some e) (fromBlock : ValidTicket original ticket)
    (binding : key original = key raw → original = raw)
    (success : passed (signature m e (some ticket)) = true) : equation e = true := by
  by_cases hit : signature m e (some ticket) = .reused
  · obtain ⟨other,source,valid,issued⟩ := fromBlock
    have same := Option.some.inj (((used wire m _).mp hit).1)
    rw [binding (issued.symm.trans same),wire] at source
    rw [Option.some.inj source]; exact valid
  · cases recorded : lookup m.receipt e with
    | error err =>
      cases err <;> simp [signature,recorded,refuse,passed] at success
    | ok actual =>
      by_cases ok : ticket = actual
      · exact False.elim (hit (by simp [signature,recorded,ok]))
      · exact directValid (m := m) (by simpa [signature,recorded,ok] using success)

def pre (env : Environment) (tx : Signed) (network : Hash) (e : Envelope) :=
  (tx.payload.metadata.lookup "sumeragi_heartbeat").isNone &&
  decide (tx.payload.domain = some network) && TransactionAuth.time env tx.payload &&
  TransactionAuth.charges none tx.payload.charges &&
  decide (0 < env.maxSignatures) &&
  (env.frameSize tx).any (fun n => decide (n ≤ env.maxTxBytes.toNat)) &&
  decide (tx.witness = .ed25519 e.key) && tx.bundle.isNone &&
  decide (tx.payload.authority[0] = 4) && decide (e.key.length = 32) &&
  e.key.any (fun b => decide (b ≠ 0)) &&
  decide (TransactionAuth.accountBytes env e.key = tx.payload.authority.toList) &&
  env.allowedEd && env.implementedEd && decide (env.decodeEd e.key = some e.key)

def optional (required : Bool) (v : Option (Option UInt64)) :=
  v.any fun observed => !required || observed.isSome

def post (env : Environment) (tx : Signed) :=
  tx.payload.attachments.isNone &&
  optional env.requireHeight (TransactionAuth.field env tx.payload "expires_at_height") &&
  optional env.requireSequence (TransactionAuth.field env tx.payload "tx_sequence") &&
  tx.payload.metadata.all (fun v => (env.depth v.2).any (fun n => decide (n ≤ env.maxDepth))) &&
  decide (0 < tx.payload.instructions.length) &&
  decide (tx.payload.instructions.length ≤ env.maxInstructions)

def check (env : Environment) (tx : Signed) (network : Hash) (e : Envelope)
    (m : Mode) (ticket : Option Hash) : Decision :=
  if pre env tx network e then
    let result := signature m e ticket
    if passed result && !post env tx then .rejected else result
  else .rejected

theorem before (env tx net e) (no : pre env tx net e = false) (m ticket) :
    check env tx net e m ticket = .rejected := by simp [check,no]

theorem after (env tx net e m ticket) (ok : pre env tx net e = true)
    (no : post env tx = false) (hit : signature m e ticket = .reused) :
    check env tx net e m ticket = .rejected := by simp [check,ok,no,hit,passed]

theorem guards {env tx network entry actor action e}
    (auth : TransactionAuth.Authenticated env tx network entry actor action)
    (witness : tx.witness = .ed25519 e.key) :
    pre env tx network e = true ∧ post env tx = true := by
  obtain ⟨domain,clock,ttl,positive,ordered,_,forbidden,depth,canonical,signed,attachment,
    single,_,_,fresh,_⟩ := auth
  obtain ⟨_,_,_,lengths,count,limit⟩ := canonical
  obtain ⟨k,bound,tag,noBundle,len,nz,id,allowed,implemented,decoded,_⟩ := signed
  rw [witness] at bound
  obtain rfl := TransactionAuth.Witness.ed25519.inj bound
  have retired := forbidden "sumeragi_heartbeat" (by simp [TransactionAuth.forbidden])
  have deadline := (TransactionAuth.time_iff ..).mpr ⟨clock,ttl⟩
  have fees := (TransactionAuth.charges_iff none tx.payload.charges).mpr
    ⟨positive,by simp,ordered⟩
  constructor
  · simp only [pre,Bool.and_eq_true,Option.any_eq_true,List.any_eq_true,decide_eq_true_eq,
      and_assoc]
    exact ⟨by rw [retired]; rfl,domain,deadline,fees,count,lengths,witness,
      by rw [noBundle]; rfl,tag,len,nz,id,allowed,implemented,decoded⟩
  · obtain ⟨_,expiry,seq,supplied,condition⟩ := fresh
    have height : optional env.requireHeight
        (TransactionAuth.field env tx.payload "expires_at_height") = true := by
      rcases expiry with ⟨absent,h⟩ | ⟨n,present,_⟩
      · simp [optional,absent,h]
      · simp [optional,present]
    have number : optional env.requireSequence
        (TransactionAuth.field env tx.payload "tx_sequence") = true := by
      rcases condition with off | ⟨n,present,_⟩
      · simp [optional,supplied,off]
      · simp [optional,supplied,present]
    simp only [post,attachment,height,number,single,Bool.and_eq_true,List.all_eq_true,
      Option.any_eq_true,decide_eq_true_eq]
    simpa using And.intro depth (show 1 ≤ env.maxInstructions by omega)

def policy (c : PaymentInput.Context) (raw : Bytes) (d : Evidence) :=
  Payment.environment raw (PaymentOrigin.environment (BlockReader.specialize c.origin) d.env)

def Approved (c : PaymentInput.Context) (raw : Bytes) (d : Evidence) (e : Envelope) : Prop :=
  let env := policy c raw d
  let net := d.block.source.network
  pre env d.tx net e = true ∧ post env d.tx = true ∧
  d.tx.payload.createdMs < (BlockReader.specialize c.origin).funded.fees.timeMs ∧
  ValidTicket raw (key raw) ∧
  ∀ m ticket,
    let result := check env d.tx net e m ticket
    (passed result = true ↔ ready m raw ticket) ∧
    (result = .reused ↔ ticket = some (key raw) ∧ ready m raw ticket) ∧
    (∀ err, readable m raw ticket → ticket ≠ some (key raw) →
      m.payload = .error err → result = refuse err) ∧
    (∀ h err, ticket = some h → fits m.receipt raw = false → m.receipt.stream = .error err → result = refuse err)

theorem checked {env tx network e} (a : pre env tx network e = true) (b : post env tx = true)
    (m ticket) : check env tx network e m ticket = signature m e ticket := by
  simp [check,a,b]

/-- Recover both sides of signature checking from the original charged
input. A reusable receipt never supplies the signature premise here. -/
theorem approved {r} {c : PaymentInput.Context} {raw d src e}
    (admission : BlockReader.admitted c.origin c.text raw d c.request src)
    (charged : ChargedPayment.Authenticated r c raw d)
    (wire : SignedWire.decode raw = some e) : Approved c raw d e := by
  obtain ⟨ee,_,read,_,_,witness,_,eq⟩ := charged.recovered
  cases Option.some.inj (wire.symm.trans read.wire)
  have prep := ((Bool.and_eq_true ..).mp admission.2.2.1.1.2).1
  obtain ⟨_,_,_,_,_,_,auth,_⟩ := (AuthenticatedExecution.prepared_iff ..).mp prep
  have auth' : TransactionAuth.Authenticated (policy c raw d) d.tx d.block.source.network
      d.origin.leaf.entry.hash c.request.actor d.action := auth
  obtain ⟨left,right⟩ := guards (e := e) auth' witness
  have good : equation e = true := eq
  have earlier := (PaymentOrigin.facts admission.2).2.2.2.1
  refine ⟨left,right,earlier,⟨e,wire,good,rfl⟩,?_⟩
  intro m ticket
  dsimp only
  rw [checked left right]
  refine ⟨verified wire m ticket good,used wire m ticket,?_,?_⟩
  · exact fun _ can miss failure => payloadDenied wire can miss failure
  · intro h err presentedTicket miss failure
    rw [presentedTicket]
    exact denied wire miss failure h

#print axioms notReused
#print axioms directValid
#print axioms fallback
#print axioms payloadDenied
#print axioms checked
#print axioms approved
#print axioms missing
#print axioms presented
#print axioms used
#print axioms denied
#print axioms verified
#print axioms authentic
#print axioms before
#print axioms after
#print axioms guards
end
end Fastpq.Security.DispatchValidation
