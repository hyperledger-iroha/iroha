import Iroha.Isi.SorafsMarket.Common

/-!
# Stream-token signer custody: records and the bounded history reader

Canonical encodings, digests, handle grammar and enrollment signatures are opaque. Revisions, key
generations, key-use tombstones, ordinals, revocation flags and every index are exact.
-/

namespace Iroha.Isi.SorafsMarket.Token.Custody

/-- `SignerCustodyPolicyV1`. `scope` is chain, network and role; `ident` the remaining signer
identity; `terms` the attestation window and limits. -/
structure Policy where
  scope : Nat
  provider : Nat
  key : Nat
  keyRev : Nat
  polRev : Nat
  polDig : Nat
  handle : Nat
  ident : Nat
  aKey : Nat
  aKeyRev : Nat
  aPolRev : Nat
  aPolDig : Nat
  aIdent : Nat
  terms : Nat
  deriving DecidableEq, Repr

structure Anchor where
  height : Nat
  hash : Nat
  digest : Nat
  deriving DecidableEq, Repr

/-- `SignerCustodyActiveHeadV1`. -/
structure Active where
  digest : Nat
  seq : Nat
  anchor : Anchor
  keyRev : Nat
  polRev : Nat
  polDig : Nat
  deriving DecidableEq, Repr

/-- `SignerCustodyControlStateV1`. -/
structure Control where
  policy : Policy
  next : Nat
  pred : Nat
  head : Option Active
  sRev : Bool
  aRev : Bool
  deriving DecidableEq, Repr

/-- A decoded, signed enrollment record. -/
structure Enrollment where
  digest : Nat
  seq : Nat
  pred : Nat
  anchor : Anchor
  deriving DecidableEq, Repr

/-- `StreamTokenCustodyControlRecordV1`. -/
structure Rec where
  provider : Nat
  revision : Nat
  pred : Nat
  req : Nat
  height : Nat
  ordinal : Nat
  at_ : Nat
  by_ : AccountId
  state : Control
  enrollment : Option Enrollment
  deriving DecidableEq, Repr

/-- `StreamTokenCustodyControlIndexV1`. -/
structure Index where
  revision : Nat
  digest : Nat
  height : Nat
  ordinal : Nat
  deriving DecidableEq, Repr

/-- `SorafsStreamTokenCustodyActionV1`. -/
inductive Action where
  | configure (p : Policy)
  | enroll (e : Enrollment)
  | revoke (signer attester : Bool)
  deriving DecidableEq, Repr

structure Args where
  provider : Nat
  revision : Nat
  digest : Nat
  action : Action
  deriving DecidableEq, Repr

structure Opaque where
  /-- Chain, network and stream-token role of this State. -/
  scope : Nat
  /-- `SignerCustodyPolicyV1::validate`. -/
  policyOk : Policy → Bool
  digest : Rec → Nat
  /-- `stream_token_custody_request_digest_v1`. -/
  request : Args → AccountId → Nat
  /-- Block hash at a committed height. -/
  hash : Nat → Nat
  /-- Statement shape, validity window, trust terms and attestation signature. -/
  enrolled : Enrollment → Policy → Nat → Bool
  /-- A retained enrollment still binds the retained state. -/
  retained : Enrollment → Control → Bool

structure State where
  op : Opaque
  owners : Table Nat AccountId
  heads : Table Nat Index
  recs : Table (Nat × Nat) Rec
  heights : Table (Nat × Nat × Nat) Index
  /-- First use of a key: provider, signer side, key. -/
  keys : Table (Nat × Bool × Nat) Index

def Rec.index (r : Rec) (o : Opaque) : Index := ⟨r.revision, o.digest r, r.height, r.ordinal⟩

/-- `SignerCustodyControlStateV1::validate`. -/
def Control.valid (o : Opaque) (c : Control) : Bool :=
  o.policyOk c.policy && c.next != 0 && ((c.next == 1) == (c.pred == 0)) &&
  c.head.all (fun h => h.seq + 1 == c.next && decide (h.seq + 1 ≤ u64Max) && h.digest == c.pred &&
    h.anchor.height != 0 && h.anchor.hash != 0 && h.anchor.digest != 0 &&
    h.keyRev == c.policy.keyRev && h.polRev == c.policy.polRev && h.polDig == c.policy.polDig)

def scopeOk (o : Opaque) (c : Control) (p : Nat) : Bool :=
  c.policy.scope == o.scope && c.policy.provider == p && p != 0

/-- First-use evidence of one key. -/
def State.keyOk (s : State) (p : Nat) (r : Rec) (signer : Bool) (key rev : Nat)
    (sel : Policy → Nat × Nat) : Bool :=
  (s.keys.get (p, signer, key)).any (fun f => f.revision != 0 && decide (f.revision ≤ r.revision) &&
    (s.recs.get (p, f.revision)).any (fun o => o.state.valid s.op && o.provider == p &&
      o.index s.op == f && sel o.state.policy == (key, rev) && scopeOk s.op o.state p))

/-- `read_record`. -/
def State.record (s : State) (p rev : Nat) : Option Rec := do
  let r ← s.recs.get (p, rev)
  chk (r.state.valid s.op)
  chk (match r.enrollment, r.state.head with
    | none, none => true
    | some e, some _ => s.op.retained e r.state
    | _, _ => false)
  chk (r.provider == p && r.revision == rev && rev != 0 && decide (rev ≤ 8194) &&
    ((rev == 1) == (r.pred == 0)) && r.req != 0 &&
    r.state.head.all (fun h => decide (h.anchor.height < r.height)) && r.height != 0 && r.at_ != 0 &&
    decide (r.at_ < u64Max) && scopeOk s.op r.state p)
  chk (s.heights.get (p, r.height, r.ordinal) == some (r.index s.op))
  chk (s.keyOk p r true r.state.policy.key r.state.policy.keyRev (fun q => (q.key, q.keyRev)))
  chk (s.keyOk p r false r.state.policy.aKey r.state.policy.aKeyRev (fun q => (q.aKey, q.aKeyRev)))
  some r

/-- `adjacent`. -/
def adjacent (o : Opaque) (x y : Rec) : Bool :=
  decide (x.state.policy.keyRev ≤ y.state.policy.keyRev) &&
  decide (x.state.policy.polRev ≤ y.state.policy.polRev) &&
  decide (x.state.policy.aKeyRev ≤ y.state.policy.aKeyRev) &&
  decide (x.state.policy.aPolRev ≤ y.state.policy.aPolRev) &&
  decide (x.state.next ≤ y.state.next) && decide (y.state.next ≤ x.state.next + 1) &&
  !(x.state.sRev && !y.state.sRev && y.state.policy.keyRev == x.state.policy.keyRev) &&
  !(x.state.aRev && !y.state.aRev && y.state.policy.aKeyRev == x.state.policy.aKeyRev) &&
  x.revision + 1 == y.revision && y.pred == o.digest x && decide (x.height ≤ y.height) &&
  y.ordinal == (if x.height = y.height then x.ordinal + 1 else 0) && decide (x.at_ ≤ y.at_) &&
  (x.height != y.height || x.at_ == y.at_)

/-- Nothing of this provider is retained. -/
def State.vacant (s : State) (p : Nat) : Bool :=
  s.recs.all (·.1.1 != p) && s.heights.all (·.1.1 != p) && s.keys.all (·.1.1 != p)

/-- A predecessor exists and is adjacent. -/
def State.linked (s : State) (p : Nat) (r : Rec) : Bool :=
  if r.revision = 1 then r.ordinal == 0
  else (s.record p (r.revision - 1)).any (fun x => adjacent s.op x r)

/-- `read_active`: `some none` when the provider has no custody history. -/
def State.active (s : State) (p : Nat) : Option (Option Rec) :=
  match s.heads.get p with
  | none => if s.vacant p then some none else none
  | some h => do
    let r ← s.record p h.revision
    chk (r.index s.op == h)
    chk (s.linked p r)
    chk (s.recs.all (fun e => e.1.1 != p || decide (e.1.2 ≤ h.revision)))
    chk (s.heights.all (fun e => e.1.1 != p || decide (e.1.2.1 < h.height) ||
      e.1.2.1 == h.height && decide (e.1.2.2 ≤ h.ordinal)))
    some (some r)

/-- The newer of two indexed transitions. -/
def newer : Option Index → Option Index → Option Index
  | none, y => y
  | x, none => x
  | some x, some y =>
    if x.height < y.height ∨ (x.height = y.height ∧ x.ordinal ≤ y.ordinal) then some y else some x

/-- The newest indexed transition at or below a height. -/
def newest (p h : Nat) : Table (Nat × Nat × Nat) Index → Option Index
  | [] => none
  | (k, i) :: t => newer (if k.1 = p ∧ k.2.1 ≤ h then some i else none) (newest p h t)

def State.before (s : State) (p : Nat) (r : Rec) : Bool :=
  r.revision == 1 || (s.record p (r.revision - 1)).any (fun x => adjacent s.op x r)

def State.after (s : State) (p h : Nat) (r a : Rec) : Bool :=
  r.revision == a.revision ||
  (s.record p (r.revision + 1)).any (fun y => adjacent s.op r y && decide (h < y.height))

/-- `read_at`, when a control was already active at that height. -/
def State.at_ (s : State) (p h : Nat) : Option Rec := do
  let a ← (← s.active p)
  let i ← newest p h s.heights
  chk (decide (i.height ≤ h) && decide (i.revision ≤ a.revision))
  let r ← s.record p i.revision
  chk (r.index s.op == i)
  chk (s.before p r)
  chk (s.after p h r a)
  some r

end Iroha.Isi.SorafsMarket.Token.Custody
