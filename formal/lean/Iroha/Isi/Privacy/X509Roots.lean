import Iroha.Isi.Privacy.X509Records

/-! Root planning uses the pending-adjusted admission cap. Reading an existing authoritative CA
history uses the current policy limit and checks every retained row against the latest head. -/
namespace Iroha.Isi.Privacy.X509

/-- Projection of non-CA provenance. `identity` distinguishes different source values on exact
equality. Each constructor contributes its nonzero digest, height and parent fields. The three
proof-managed variants also carry their protocol and (for successors) their two output counts. -/
structure OtherProv where
  identity : Nat
  nonzeroFields : List Nat
  pool : Option (Protocol × Option (Nat × Nat))
  deriving DecidableEq, Inhabited

def OtherProv.valid (p : OtherProv) : Bool :=
  p.nonzeroFields.all (· != 0) && p.pool.all fun (protocol, counts) =>
    [.fcmp, .ivm, .masp].contains protocol &&
    counts.all (fun (ins, outs) => withinCaps [ins, outs] protocol.ceilings)

inductive Prov where
  | ca (digest height : Nat) (key : RootKey) (record : Record)
  | other (p : OtherProv)
  deriving DecidableEq

structure Root where
  epoch : Nat
  value : Nat
  prov : Prov
  deriving DecidableEq

structure Head extends Root where
  anchor : Option (Nat × Nat)
  count : Nat
  deriving DecidableEq

def caKey (a epoch root : Nat) : RootKey := ⟨⟨.x509, .anchor a, .ca⟩, epoch, root⟩

def Prov.valid (c : Crypto) : Prov → Bool
  | .other p => p.valid
  | .ca d h k r =>
    match r.content with
    | .anchor v => d != 0 && k.valid && r.valid c && r.active &&
        k == caKey r.anchorId v.rootEpoch v.root && h != 0
    | _ => false

def Head.valid (c : Crypto) (h : Head) : Bool :=
  h.count != 0 && decide (h.count ≤ u32Max) && h.epoch != 0 && h.value != 0 &&
  h.prov.valid c && h.anchor.all (fun (e,v) => e != 0 && v != 0 && decide (e < h.epoch))

structure State where
  ctx : BlockCtx
  timestampMs : Nat
  policy : Consensus.Policy
  budget : Budget
  rows : List Cell
  heads : Nat → Option Head
  /-- The CA namespace/role range in ascending epoch and root order, as returned by BTreeMap. -/
  history : Nat → List Root

def rootOf (c : Crypto) (s : State) (r : Record) (a : Anchor) : Root :=
  ⟨a.rootEpoch, a.root, .ca ((c.publicationHash r.anchorId a.rootEpoch a.root).getD 0)
    s.ctx.height (caKey r.anchorId a.rootEpoch a.root) r⟩

def pruneCount (s : State) (id : Nat) := (s.history id).length + 1 - s.policy.retention

def plannedHead (s : State) (id : Nat) (new : Root) : Head :=
  let removed := (s.history id).take (pruneCount s id)
  let old := s.heads id
  let anchor := (removed.getLast?.map (fun r => (r.epoch, r.value))).orElse (fun _ => old.bind Head.anchor)
  ⟨new, anchor, ((old.map Head.count).getD 0)+1-removed.length⟩

def appendChecks (c : Crypto) (s : State) (r : Record) (a : Anchor) : List (Bool × Err) :=
  let rows := s.history r.anchorId
  let head := s.heads r.anchorId
  let new := rootOf c s r a
  let rem := rows.take (pruneCount s r.anchorId)
  [(r.anchorId != 0, .malformed), ((caKey r.anchorId a.rootEpoch a.root).valid, .malformed),
   ((c.publicationHash r.anchorId a.rootEpoch a.root).isSome, .malformed),
   (new.prov.valid c, .malformed)] ++
  (match head with
   | none => [(a.rootEpoch == 1, .policy), (rows.isEmpty, .policy)]
   | some h => [(h.valid c, .policy), (decide (h.epoch < u64Max), .arithmetic),
     (a.rootEpoch == h.epoch+1, .policy),
     ((caKey r.anchorId h.epoch h.value).valid, .malformed),
     ((rows.find? (fun e => e.epoch == h.epoch && e.value == h.value)).map Root.prov == some h.prov, .policy)]) ++
  [(s.policy.retention != 0, .policy),
   (!rows.any (fun e => e.epoch == a.rootEpoch && e.value == a.root), .alreadyExists),
   (!rows.any (fun e => e.epoch == a.rootEpoch), .policy),
   (rows.all (fun e => decide (e.epoch < a.rootEpoch)), .policy),
   (decide (rows.length + 1 ≤ u64Max), .arithmetic),
   (rem.getLast?.all (fun e => e.epoch != 0 && e.value != 0), .policy),
   (head.isSome || rem.isEmpty, .policy),
   ((plannedHead s r.anchorId new).valid c, .policy)]

def State.append (s : State) (c : Crypto) (r : Record) (v : Anchor) : State :=
  let id := r.anchorId
  let new := rootOf c s r v
  {s with heads := putRow s.heads id (some (plannedHead s id new))
          history := putRow s.history id ((s.history id).drop (pruneCount s id) ++ [new])}

def currentRoot (c : Crypto) (s : State) (r : Record) : Bool :=
  let cap := s.policy.current.retainedRootCount
  let rows := s.history r.anchorId
  match r.content, s.heads r.anchorId with
  | .anchor a, some h => cap != 0 && r.anchorId != 0 && h.valid c &&
      decide (rows.length ≤ cap) && rows.all (fun row =>
        let key := caKey r.anchorId row.epoch row.value
        key.valid && row.prov.valid c && match row.prov with
          | .ca d _ actual _ => actual == key && c.publicationHash r.anchorId row.epoch row.value == some d
          | .other _ => false) &&
      rows.head?.any (fun first => first.epoch == ((h.anchor.map Prod.fst).getD 0)+1) &&
      (rows.zip (rows.drop 1)).all (fun (x,y) => y.epoch == x.epoch+1) &&
      h.count == rows.length && rows.getLast? == some h.toRoot &&
      h.value == a.root && h.epoch == a.rootEpoch && match h.prov with
      | .ca _ _ _ record => record == r
      | .other _ => false
  | _, _ => false

end Iroha.Isi.Privacy.X509
