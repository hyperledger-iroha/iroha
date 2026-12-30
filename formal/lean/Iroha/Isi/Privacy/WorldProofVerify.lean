import Iroha.Isi.Privacy.WorldProofHistory
import Iroha.Isi.Privacy.WorldKeyValidation

/-! Generic VerifyProof. Completed negative verification is a successful instruction with a
Rejected registry entry. The ordered bounds, registration, active index, schema and duplicate
checks precede verification. Proof-result and pruning events and local latency are omitted. -/
namespace Iroha.Isi.Privacy.WorldProofs
open WorldChecks WorldKeys

structure Envelope where
  engine : Engine
  circuit : String
  vkHash : Digest
  publicInputs : List UInt8
  proof : List UInt8
  aux : List UInt8
  deriving Inhabited

structure Attachment where
  backend : String
  proofBackend : String
  bytes : List UInt8
  ref : KeyId
  /-- These two optional fields are not used in verification. The envelope hash appears in events. -/
  vkCommitment : Option Digest
  envelopeHash : Option Digest

structure Verification extends Verifier where
  /-- Outer none is an unfinished local decode; inner none is a completed invalid encoding. -/
  decode : List UInt8 → Option (Option Envelope)
  decodeStarkProof : List UInt8 → Option (Nat × List UInt8)
  schemaBytes : String → List UInt8
  hashBytes : List UInt8 → Digest
  hashProof : String → List UInt8 → Digest
  /-- Unfinished local proof work has no verdict. -/
  verifies : String → List UInt8 → KeyBox → Option Bool

def pid (v : Verification) (x : Attachment) : ProofId := (x.backend,v.hashProof x.proofBackend x.bytes)
def decoded (v : Verification) (x : Attachment) : Option (Option Envelope) :=
  if (engine x.proofBackend).isSome then v.decode x.bytes else some none

def quotaChecks (q : Quota) (bytes : Nat) : Checks :=
  let calls := q.calls + 1
  let ops := q.ops + 1
  let txBytes := q.bytes + bytes
  [(q.maxProofSize == 0 || decide (bytes ≤ q.maxProofSize),.policy),
   (decide (ops < 2^32),.arithmetic), (decide (calls < 2^32),.arithmetic),
   (q.maxTxCalls == 0 || decide (calls ≤ q.maxTxCalls),.policy),
   (decide (q.blockCalls + calls < 2^32),.arithmetic),
   (q.maxBlockCalls == 0 || decide (q.blockCalls + calls ≤ q.maxBlockCalls),.policy),
   (decide (q.blockOps + ops < 2^32),.arithmetic),
   (q.maxBlockOps == 0 || decide (q.blockOps + ops ≤ q.maxBlockOps),.policy),
   (decide (bytes < 2^64),.arithmetic), (decide (txBytes < 2^64),.arithmetic),
   (decide (q.blockBytes + txBytes < 2^64),.arithmetic),
   (q.maxBlockBytes == 0 || decide (q.blockBytes + txBytes ≤ q.maxBlockBytes),.policy)]

def charge (q : Quota) (bytes : Nat) := {q with calls := q.calls+1, ops := q.ops+1, bytes := q.bytes+bytes}

/-- `normalize_stark_fri_circuit_id`, as characters. -/
def normalize (b id : String) : Option (List Char) := do
  guard (portableField id && !reservedPrivacy id && id != b)
  match Text.after id.toList b with
  | some (':' :: _) => some id.toList
  | some ('/' :: t) => some (b.toList ++ ':' :: t)
  | _ => some (b.toList ++ ':' :: id.toList)

def circuitMatch (b l r : String) :=
  portableField l && !reservedPrivacy l && portableField r && !reservedPrivacy r &&
  if engine b == some .native then l == r && nativePair b l
  else if b == stark then (match normalize b l, normalize b r with
    | some a,some d => a == d
    | _,_ => l == r)
  else false

def envelopeChecks (maxBytes : Nat) (e : Envelope) : Checks :=
  [(portableField e.circuit && !reservedPrivacy e.circuit,.malformed), (e.vkHash != 0,.verification),
   (!e.publicInputs.isEmpty,.malformed), (decide (e.publicInputs.length ≤ 2^20),.malformed),
   (e.publicInputs.any (· != 0),.malformed), (!e.proof.isEmpty,.malformed),
   (decide (e.proof.length ≤ maxBytes),.malformed), (e.proof.any (· != 0),.malformed), (e.aux.isEmpty,.malformed)]

def verdict (v : Verification) (x : Attachment) (s : State) : Option Bool :=
  let e := (decoded v x).join.getD default
  let lim := s.limits e.engine
  let k := ((s.registry.keys x.ref).getD default).key.getD default
  let permitted := lim.enabled && decide (x.bytes.length ≤ lim.envelopeBytes) &&
    (envelopeChecks lim.proofBytes e).all Prod.fst &&
    match e.engine with
    | .native => nativePair x.backend e.circuit && e.publicInputs == v.schemaBytes e.circuit
    | .stark =>
      portableField e.circuit && !reservedPrivacy e.circuit && !reservedStark e.circuit &&
      ((Text.after e.circuit.toList stark).bind (Text.after · ":")).any portableText &&
      (v.decodeStarkProof e.proof).any (fun (ver,inner) =>
        ver == 1 && !inner.isEmpty && decide (inner.length ≤ lim.proofBytes))
  if permitted then v.verifies x.backend x.bytes k else some false

def verifyChecks (v : Verification) (x : Attachment) (w : World State) : Checks :=
  let s := w.fam
  let env := decoded v x
  let e := env.join.getD default
  let row := (s.registry.keys x.ref).getD default
  let key := row.key.getD default
  [(env.isSome,.closed), (x.backend == x.proofBackend,.policy), (x.ref.backend == x.backend,.policy),
   ((engine x.backend).isSome,.malformed), (env.join.isSome,.malformed),
   (admitted x.backend e.circuit,.malformed), (engine x.backend == some e.engine,.policy)] ++
  quotaChecks s.quota x.bytes.length ++
  [((s.registry.keys x.ref).isSome,.notFound), (row.activeAt s.height,.policy), (row.gas.isSome,.policy),
   (s.registry.circuits (row.circuit,row.version) == some x.ref,.policy)] ++
  envelopeChecks (64*2^20) e ++
  [(engine x.backend == some row.engine,.policy), (circuitMatch x.backend row.circuit e.circuit,.policy),
   (row.schema == 0 || v.hashBytes e.publicInputs == row.schema,.verification),
   (e.vkHash == row.commitment,.verification), ((s.proofs.get? (pid v x)).isNone,.alreadyExists),
   (x.backend != stark || (s.limits .stark).enabled,.policy)] ++
  commonChecks v.toVerifier x.ref row ++
  [(row.key.isSome,.notFound), (v.hashKey key == row.commitment,.verification),
   (key.backend == x.backend,.policy), ((verdict v x s).isSome,.closed)] ++ quotaChecks s.quota x.bytes.length

/-- Scan a bounded prefix of complete ZK1 sections. Each successful step consumes ≥8 bytes. -/
def scanTags : Nat → List UInt8 → List Tag
  | 0,_ => []
  | n+1, a::b::c::d::j::k::l::m::tail =>
    let len := j.toNat + k.toNat*256 + l.toNat*65536 + m.toNat*16777216
    if len ≤ tail.length then [a,b,c,d] :: scanTags n (tail.drop len) else []
  | _+1,_ => []
def proofTags (bs : List UInt8) : List Tag :=
  if bs.take 4 == [90,75,49,0] && bs.length ≥ 8 then
    ((scanTags (bs.length / 8) (bs.drop 4)).mergeSort (fun a b => compare a b != .gt)).eraseDups
  else []

def recorded (v : Verification) (x : Attachment) (w : World State) : State :=
  let s := w.fam
  let id := pid v x
  let status := if verdict v x s == some true then ProofStatus.verified else .rejected
  let r : ProofRow := ⟨some x.ref,(s.registry.keys x.ref).map Record.commitment,status,some s.height,none⟩
  let tags := proofTags x.bytes
  let indexed := if tags.isEmpty then s else
    {s with tags := overwrite s.tags id (some tags),
            byTag := tags.foldl (fun ix t => overwrite ix (t,id) true) s.byTag}
  let saved := {indexed with
    proofs := s.proofs.insert id r
    byStatus := overwrite s.byStatus (status,id) true
    quota := charge s.quota x.bytes.length}
  pruneBackend saved x.backend

def verify (v : Verification) (_authority : AccountId) (x : Attachment) : Prog State Unit :=
  applyTables (verifyChecks v x) (recorded v x)

theorem verify_ok (v a x) (w w' : World State) : (verify v a x).run w = .ok ((),w') ↔
    Pass (verifyChecks v x w) ∧ w' = {w with fam := recorded v x w} := tables_ok _ _ _ _
theorem verify_permissionless (v a x) (w : World State) (h : Pass (verifyChecks v x w)) :
    ∃ w', (verify v a x).run w = .ok ((),w') := ⟨_, (verify_ok _ _ _ _ _).mpr ⟨h,rfl⟩⟩
theorem verify_effects (v a x) : (verify v a x).Within Effects.tables := tables_within _ _
theorem verify_new_id (v a x) (w w' : World State) (h : (verify v a x).run w = .ok ((),w')) :
    (w.fam.proofs.get? (pid v x)).isNone := ((verify_ok _ _ _ _ _).mp h).1
      ((w.fam.proofs.get? (pid v x)).isNone,.alreadyExists) (by simp [verifyChecks])

/-- Exact dependency audit: changing only the bound in an existing registry row cannot
change a single generic proof admission check, including the verdict-completion check. -/
theorem registry_limit_independent (v : Verification) (x : Attachment) (w : World State)
    (r : Record) (found : w.fam.registry.keys x.ref = some r) (limit : UInt32) :
    let keys := overwrite w.fam.registry.keys x.ref (some {r with maxProofBytes := limit})
    let changed := {w with fam := {w.fam with registry := {w.fam.registry with keys}}}
    verifyChecks v x changed = verifyChecks v x w := by
  simp [verifyChecks,verdict,found,overwrite,commonChecks,curve,inlineValid,Record.activeAt]

private theorem removal_quota (s : State) (rs : List ProofId) : (rs.foldl removeRow s).quota = s.quota := by
  induction rs generalizing s with
  | nil => rfl
  | cons x xs ih => exact ih (removeRow s x)
private theorem backend_quota (s : State) (b : String) : (pruneBackend s b).quota = s.quota := removal_quota _ _
private theorem backends_quota (s : State) (bs : List String) : (bs.foldl pruneBackend s).quota = s.quota := by
  induction bs generalizing s with
  | nil => rfl
  | cons x xs ih => exact (ih (pruneBackend s x)).trans (backend_quota s x)
theorem verify_charged (v a x) (w w' : World State) (h : (verify v a x).run w = .ok ((),w')) :
    w'.fam.quota = charge w.fam.quota x.bytes.length := by
  obtain ⟨_,rfl⟩ := (verify_ok _ _ _ _ _).mp h
  simp only [recorded,backend_quota]

/-- Count exactly how many completed verifications are accepted on a path of VerifyProof and
PruneProofs instructions. Rejected proof verdicts count toward the quota as well. -/
inductive Reachable (initial : World State) : Nat → World State → Prop
  | start : Reachable initial 0 initial
  | record {n s t} (prior : Reachable initial n s) (v a x) (h : (verify v a x).run s = .ok ((),t)) :
    Reachable initial (n+1) t
  | trim {n s t} (prior : Reachable initial n s) (a b) (h : (prune a b).run s = .ok ((),t)) :
    Reachable initial n t

theorem verified_calls_reachable {s t n} (h : Reachable s n t) :
    t.fam.quota.calls = s.fam.quota.calls + n := by
  induction h with
  | start => rfl
  | record _ v a x h ih => rw [verify_charged _ _ _ _ _ h]; simp [charge,ih,Nat.add_assoc]
  | trim _ a b h ih =>
    obtain rfl := (prune_ok _ _ _ _).mp h
    simpa only [pruned,backends_quota] using ih

isi "iroha.instruction.v1::zk::VerifyProof" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for zk::VerifyProof {",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_proof_attachment<'a>(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn resolve_vk_commitment(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_open_verify_envelope_metadata(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_unique_proof(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn verify_proof_backend(",
    "crates/iroha_core_zk/src/lib.rs::pub fn verify_backend_with_timing_guardrails(",
    "crates/iroha_core/src/state.rs::fn confidential_usage_after(",
    "crates/iroha_core/src/state.rs::fn register_confidential_usage(",
    "crates/iroha_core/src/state.rs::fn insert_proof_record(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn index_proof_tags(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn zk1_list_tags(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn enforce_proof_history_cap(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn proof_retention_removals(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn prune_proof_entries("]
  model := verify
  characterization := [verify_ok]
  authority := [verify_permissionless]
  effects := [verify_effects]
  invariant := [verify_new_id,verify_charged]

end Iroha.Isi.Privacy.WorldProofs
