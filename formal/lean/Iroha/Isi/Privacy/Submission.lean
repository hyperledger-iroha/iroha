import Iroha.Isi.Privacy.Governance

/-! Common direct signed submission and verifier envelope. The enclosing instruction
specializes the statement type, protocol count checks, trusted state and effect execution.
No callback or nested instruction can consume the signed occurrence. -/
namespace Iroha.Isi.Privacy.Submission

structure Artifacts where
  parameter : Nat
  parameterDigest : Nat
  verifier : Nat
  schema : Nat
  manifest : Nat
  deriving DecidableEq, Inhabited

def Artifacts.valid (a : Artifacts) : Bool :=
  a.parameter != 0 && a.parameterDigest != 0 && a.verifier != 0 && a.schema != 0 && a.manifest != 0

structure Context where
  network : Nat
  index : Nat
  intent : Nat
  artifacts : Artifacts
  deriving DecidableEq, Inhabited

inductive Suite | stark | bootle | ams | pgc | veRange | vega | jindo | pasta | fcmp
  deriving DecidableEq, Inhabited

def suite : Protocol → Suite
  | .ace | .x509 | .ivm | .masp => .stark
  | .bootle => .bootle | .ams => .ams | .pgc => .pgc | .veRange => .veRange | .vega => .vega
  | .jindo => .jindo | .orchard | .ironwood => .pasta | .fcmp => .fcmp

structure Envelope (α : Type) where
  protocol : Protocol
  system : Suite
  engine : Suite
  artifacts : Artifacts
  statementDigest : Nat
  ctx : Context
  statement : α
  proofProtocol : Protocol
  proof : List UInt8

structure Crypto (α : Type) where
  signedHash : Envelope α → Option Nat
  frame : Envelope α → Option Nat
  statementHash : Context → α → Option Nat
  statementBytes : Context → α → Option Nat
  /-- Compiled parameter material and its five canonical artifact identities. -/
  profile : Protocol → Option Artifacts

structure Source where
  signer : AccountId
  transaction : Nat
  entrypoint : Nat
  callHash : Nat
  entryIndex : Nat
  instructionIndex : Nat

structure Binding where
  digest : Nat
  submissionHash : Nat
  consumed : Bool
  source : Option Source

structure State where
  ctx : BlockCtx
  network : Nat
  genesis : Option Nat
  storage : StorageSelection
  policies : Protocol → Option ProtocolPolicy
  consensus : Consensus.Policy
  budget : Budget
  binding : Option Binding
  triggerDepth : Nat
  transaction : Option Nat
  entrypoint : Option Nat
  callHash : Option Nat
  entryIndex : Option Nat
  directIndex : Option Nat

def direct (s : State) (a : AccountId) (src : Source) : Bool :=
  s.triggerDepth == 0 && a == src.signer && s.transaction == some src.transaction &&
  s.entrypoint == some src.entrypoint && s.callHash == some src.callHash &&
  s.entryIndex == some src.entryIndex && s.directIndex == some src.instructionIndex

def bound (s : State) (a : AccountId) (intent : Nat) (signedHash : Option Nat) : Bool :=
  s.binding.any fun b => b.digest == intent && signedHash == some b.submissionHash &&
    !b.consumed && b.source.any (direct s a)

/-- Ordered checks in prepare_original, resolve_admitted_privacy_protocol_v1 and the
common beginning of execute_after_admission. AMS has its additional action tag inside its
own closed typed proof, before entering an AMS state loader. -/
def preflight (p : Protocol) (c : Crypto α) (a : AccountId) (e : Envelope α) (s : State) : List (Bool × Err) :=
  let bytes := c.frame e
  [((c.signedHash e).isSome, .malformed), (bytes.isSome && decide (bytes.getD 0 ≤ u64Max), .malformed),
   ([e.protocol,p,e.proofProtocol].all (fun tag => tag != .ironwood || s.storage.ironwood), .policy),
   (e.protocol != .x509, .policy), (bound s a e.ctx.intent (c.signedHash e), .unauthorized),
   (s.budget.admits (bytes.getD 0), .policy),
   (admitted (fun tag => (c.profile tag).isSome) s.policies e.protocol s.ctx.height, .closed),
   (s.genesis.isSome, .notFound), (p == e.protocol && e.proofProtocol == e.protocol, .malformed)]

def currentLimits (s : State) (p : Protocol) :=
  ((s.policies p).getD (.initial p)).current

/-- The role-specific protocol limit and statement checks are supplied as explicit lists by
each caller. The native proof predicate comes after this header and proof-size validation. -/
def verifierChecks (p : Protocol) (c : Crypto α) (e : Envelope α) (s : State)
    (protocolChecks bodyChecks : List (Bool × Err)) : List (Bool × Err) :=
  let limits := s.consensus.current
  let bytes := c.frame e
  let statementBytes := c.statementBytes e.ctx e.statement
  [(e.system == suite p && e.engine == suite p && c.profile p == some e.artifacts, .verification)] ++
  protocolChecks ++ [(Consensus.valid limits, .policy),
   (e.artifacts.valid && e.statementDigest != 0 && e.ctx.artifacts == e.artifacts, .malformed),
   (e.ctx.network != 0 && decide (e.ctx.index < limits.maxActionsPerTx) && e.ctx.intent != 0, .malformed)] ++
  bodyChecks ++ [(statementBytes.any (fun n => decide (n ≤ limits.maxStatementBytesPerTx)), .policy),
   (!e.proof.isEmpty && e.proof.any (· != 0) && decide (e.proof.length ≤ limits.maxProofBytesPerAction), .policy),
   (c.statementHash e.ctx e.statement == some e.statementDigest, .verification),
   (bytes.any (fun n => decide (n ≤ limits.maxActionBytes ∧ n ≤ limits.maxBytesPerTx)), .policy),
   (s.genesis != some 0 && s.genesis == some s.network && e.ctx.network == s.network &&
      e.ctx.index == s.budget.txActions, .verification)]

/-- Writes common to a successful instruction. The intent bit and direct index belong to the
transaction overlay, and the charged bytes are the canonical envelope length. -/
def charge (s : State) (bytes : Nat) : State :=
  {s with binding := s.binding.map fun b => {b with consumed := true}, directIndex := none,
          budget := s.budget.charge bytes}

theorem bound_source {s : State} {a : AccountId} {intent : Nat} {sig : Option Nat}
    (h : bound s a intent sig = true) :
    ∃ b src, s.binding = some b ∧ b.source = some src ∧ b.consumed = false ∧
      a = src.signer ∧ s.directIndex = some src.instructionIndex := by
  cases hb : s.binding with
  | none => simp [bound,hb] at h
  | some b =>
    cases hs : b.source with
    | none => simp [bound,hb,hs] at h
    | some src =>
      simp [bound,hb,hs,direct] at h
      exact ⟨b,src,rfl,hs,h.1.2,h.2.1.1.1.1.1.2,h.2.2⟩

theorem charge_no_replay (s : State) (bytes : Nat) (a : AccountId) (intent : Nat) (sig : Option Nat) :
    bound (charge s bytes) a intent sig = false := by
  cases hb : s.binding <;> simp [bound,charge,hb]

end Iroha.Isi.Privacy.Submission
