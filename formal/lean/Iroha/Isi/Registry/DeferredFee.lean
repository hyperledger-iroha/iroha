import Iroha.Isi.Registry.PermissionFee
import Iroha.Isi.Registry.PermissionSpecial
import Iroha.Isi.Registry.MultisigTerminal

/-! Fee admission before multisig deferred execution. The source body carries canonical
ISI bytes. Extracting a typed Log and decoding its reviewed assessment are codec operations.
Selection, root scope, immutable contract binding, balance precision, marker multiplicity,
expiry and duplicate assessment guards are computed from the input tables. -/
namespace Iroha.Isi.Registry.DeferredFee
open Metadata
open Multisig (Bytes)
open Iroha.Isi.Finance.Oracle (Digest)
open Iroha.Isi.Finance.Oracle.Fee (Pricing validPricing)

structure Record where
  /-- The entire canonically decoded assessment, retained for equality on consumption. -/
  bytes : Bytes
  expiry : UInt64
  deriving DecidableEq

structure Codec where
  /-- Decode only typed Log; the first field is whether the decoded log level equals TRACE. -/
  asLog : Bytes → Option (Bool × String)
  /-- Decode lowercase canonical hex as a Norito retail assessment. -/
  assessment : String → Option Record

structure Tables where
  governance : Permissions.Fee.WorldView
  contracts : Permissions.Special
  code : Nat × Nat → Option Bytes
  aliases : Nat → Option Nat
  reverse : Nat → Option Nat
  network : Digest
  bound : Option Record
  markerPending : Bool

def assetChecks (t : Tables) (l : Ledger) (p : Pricing) : Guards :=
  let g := t.governance
  let prm := g.rows.parameters "sumeragi_npos_parameters"
  let xor := prm.bind (fun (name,bytes) => g.codec.networkXor name bytes)
  let d := p.custody.xor
  [(prm.isSome,.notFound),(xor.isSome,.malformed),(xor == some d,.policy),
   ((l.spec d).isSome,.notFound),((l.spec d).bind NumericSpec.scale == some 9 && !g.amx.restricted d,.policy)]

def contractChecks (t : Tables) (l : Ledger) (p : Pricing) : Guards :=
  let s := t.contracts
  let addr := p.custody.wrapper.address
  let hash := s.contracts.instances addr
  let ds := s.addressSpace addr
  let key := (ds.getD 0, hash.getD 0)
  let row := s.contracts.bindings addr
  let scope := ds.any s.scopeMatches
  [(hash.isSome,.notFound),(ds.isSome,.malformed),(scope,.policy),
   (scope,.policy),(row.isSome,.notFound),
   (row.any (fun b => b.subject == s.contracts.subjectId addr && b.lifecycle.valid &&
     b.lifecycle.active == hash && l.account b.subject),.policy),
   (scope,.policy),((s.catalog key).isSome,.notFound),(scope,.policy),((t.code key).isSome,.notFound),
   ((t.aliases addr).all (fun a => t.reverse a == some addr),.policy),
   ((s.baseline key).isSome,.policy),
   (row.any (fun b => b.subject == p.custody.treasury) && p.custody.treasury == p.treasury && p.custody.asset == p.asset,.policy),
   ((l.spec p.custody.asset).isSome,.notFound),
   ((l.spec p.custody.asset).bind NumericSpec.scale == some p.scale.toNat,.policy)]

def policyChecks (t : Tables) (l : Ledger) (height now : UInt64) : Guards :=
  match Permissions.Fee.validated t.governance l with
  | .error e => [(false,e)]
  | .ok none => []
  | .ok (some r) =>
    match r.pricing.reverse.find? (fun x => x.auth.enacted < height && x.policy.effective ≤ now) with
    | none => []
    | some entry =>
      let p := entry.policy
      [(validPricing p,.policy),(p.network == t.network,.policy)] ++ assetChecks t l p ++ contractChecks t l p

def markerPrefix := "iroha:retail_fee:assessment:v1:"

def parse (c : Codec) (raw : Bytes) : Except Err (Option Record) := do
  let some (trace,msg) := c.asLog raw | return none
  let some encoded := msg.dropPrefix? markerPrefix | return none
  if !trace then throw .policy
  let hex := encoded.toString
  if hex.isEmpty || msg.utf8ByteSize > 4096 || hex.utf8ByteSize % 2 != 0 ||
      !hex.toList.all (fun ch => ('0' ≤ ch && ch ≤ '9') || ('a' ≤ ch && ch ≤ 'f')) then throw .malformed
  let some record := c.assessment hex | throw .malformed
  return some record

def scan (c : Codec) (seen : Option Record) : List Bytes → Except Err (Option Record)
  | [] => .ok seen
  | b :: bs => do
    let some r ← parse c b | scan c seen bs
    if seen.isSome then throw .alreadyExists
    scan c (some r) bs

def markerChecks (c : Codec) (t : Tables) (now : UInt64) (body : List Bytes) : Guards :=
  match scan c none body with
  | .error e => [(false,e)]
  | .ok none => []
  | .ok (some r) =>
    [(now < r.expiry && r.expiry.toNat ≤ now.toNat + 60000,.policy),(t.bound.isNone,.alreadyExists)]

def bindMarker (c : Codec) (t : Tables) (body : List Bytes) : Tables :=
  match scan c none body with
  | .ok (some r) => {t with bound := some r, markerPending := true}
  | _ => t

def admit (c : Codec) (height now : UInt64) (body : List Bytes) : Prog Tables Unit :=
  update (fun w => policyChecks w.fam w.ledger height now ++ markerChecks c w.fam now body)
    (fun w => bindMarker c w.fam body)

theorem admit_ok (c height now body) (w v : World Tables) :
    (admit c height now body).run w = .ok ((),v) ↔
    (∀ g ∈ policyChecks w.fam w.ledger height now ++ markerChecks c w.fam now body, g.1 = true) ∧
    v = {w with fam := bindMarker c w.fam body} := update_ok .. 

theorem admit_within (c height now body) : (admit c height now body).Within Effects.tables := update_within _ _ 

theorem first_marker_only {c height now body w v r} (h : (admit c height now body).run w = .ok ((),v))
    (hr : scan c none body = .ok (some r)) :
    w.fam.bound = none ∧ v.fam.bound = some r ∧ v.fam.markerPending = true ∧
      now < r.expiry ∧ r.expiry.toNat ≤ now.toNat + 60000 := by
  obtain ⟨gs,rfl⟩ := (admit_ok ..).1 h
  have ha := gs (w.fam.bound.isNone,.alreadyExists) (by simp [markerChecks,hr])
  have hb := gs (now < r.expiry && r.expiry.toNat ≤ now.toNat + 60000,.policy) (by simp [markerChecks,hr])
  simpa [bindMarker,hr] using And.intro ha hb

end Iroha.Isi.Registry.DeferredFee
