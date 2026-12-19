import Iroha.Isi.Privacy.Common

/-! Protocol policy rows, namespace compatibility and the root key grammar used by admission.
Digests and identifiers use their unsigned big-endian value, so zero and ordering are observable.
The hash/encoding implementation is supplied by each model as a fixed function of its preimage. -/

namespace Iroha.Isi.Privacy

inductive Protocol where
  | ace | pgc | veRange | ams | vega | x509 | jindo | bootle | orchard | ironwood | fcmp | ivm | masp
  deriving DecidableEq, Repr, Inhabited

/-- Components of the closed protocol-specific limits enum in wire order. -/
def Protocol.ceilings : Protocol → List Nat
  | .ace | .vega | .x509 | .bootle => []
  | .pgc => [64, 8]
  | .veRange => [8]
  | .ams => [8, 64]
  | .jindo => [4]
  | .orchard | .ironwood => [2]
  | .fcmp => [2, 4]
  | .ivm | .masp => [2, 2]

structure ProtocolLimits where
  protocol : Protocol
  values : List Nat
  deriving DecidableEq, Repr

def withinCaps : List Nat → List Nat → Bool
  | [], [] => true
  | x :: xs, cap :: caps => decide (0 < x ∧ x ≤ cap) && withinCaps xs caps
  | _, _ => false

def ProtocolLimits.valid (v : ProtocolLimits) : Bool :=
  withinCaps v.values v.protocol.ceilings && match v.protocol, v.values with
    | .pgc, [n, _] | .ams, [_, n] => [16, 32, 64].contains n
    | _, _ => true

structure Pending (α : Type) where
  scheduled : Nat
  effective : Nat
  next : α
  deriving DecidableEq, Repr

def Pending.future {α : Type} (u : Pending α) : Bool :=
  decide (0 < u.scheduled ∧ u.scheduled < u64Max ∧ u.scheduled < u.effective ∧ u.effective ≤ u64Max)

structure ProtocolPolicy where
  protocol : Protocol
  current : ProtocolLimits
  pending : Option (Pending ProtocolLimits)
  deriving DecidableEq, Repr

def ProtocolPolicy.initial (p : Protocol) : ProtocolPolicy := ⟨p, ⟨p, p.ceilings⟩, none⟩

def validUpdate (cur : ProtocolLimits) (u : Pending ProtocolLimits) : Bool :=
  u.future && cur.valid && u.next.valid && u.next.protocol == cur.protocol && u.next != cur

def ProtocolPolicy.validAt (row : ProtocolPolicy) (h : Nat) : Bool :=
  row.current.protocol == row.protocol && row.current.valid && match row.pending with
    | none => true
    | some u => validUpdate row.current u && decide (u.scheduled ≤ h ∧ h < u.effective)

/-- Profile construction can fail on cryptographic parameter or schema material. The selected
profile's limit vector is the compiled constant. ACE and Vega have no released engine.
The ZK-AMS receipt capability audit and the X509 joint security gate also refuse before policy. -/
def admitted (material : Protocol → Bool) (rows : Protocol → Option ProtocolPolicy)
    (p : Protocol) (height : Nat) : Bool :=
  !(p == .ace || p == .vega || p == .x509 || p == .ams) && material p &&
  let row := (rows p).getD (.initial p)
  row.protocol == p && row.validAt height && withinCaps row.current.values p.ceilings

/-- Physical storage descriptor preimages in the compiled release catalog. The four
components compare by their committed identities; the installed definition id is separate. -/
structure StorageContract where
  shape : Nat
  value : Nat
  projection : Nat
  initial : Nat
  deriving DecidableEq

/-- PRIVACY_FIELDS in runtime/ironwood.rs contains twelve physical namespaces: seven
privacy tables, four trigger tables and world.smart_contract_state. Each array position
represents that exact namespace in declaration order. -/
structure StorageSelection where
  expected : Fin 12 → StorageContract
  owners : Fin 12 → List (Nat × StorageContract)
  installed : List Nat

def StorageSelection.ironwood (s : StorageSelection) : Bool :=
  (List.finRange 12).all fun i =>
    match (s.owners i).filter (fun e => s.installed.contains e.1) with
    | [(_, contract)] => contract == s.expected i
    | _ => false

theorem StorageSelection.ironwood_owner {s : StorageSelection} (h : s.ironwood = true) (i : Fin 12) :
    ∃ id, ((s.owners i).filter fun e => s.installed.contains e.1) = [(id,s.expected i)] := by
  have hi := List.all_eq_true.mp h i (List.mem_finRange i)
  change (match (s.owners i).filter (fun e => s.installed.contains e.1) with
    | [(_, contract)] => contract == s.expected i | _ => false) = true at hi
  cases he : (s.owners i).filter (fun e => s.installed.contains e.1) with
  | nil => rw [he] at hi; contradiction
  | cons x xs =>
    obtain ⟨id,v⟩ := x
    cases xs with
    | nil =>
      rw [he] at hi
      have hv : v = s.expected i := beq_iff_eq.mp hi
      exact ⟨id,by rw [hv]⟩
    | cons => rw [he] at hi; contradiction

inductive NamespaceScope where
  | policy (id : Nat) | pool (id : Nat) | registry (issuer registry policy : Nat)
  | anchor (id : Nat) | anchorPolicy (anchor policy : Nat) | parameter (id : Nat)
  | issuerPolicy (issuer policy : Nat) | program (pool program : Nat)
  deriving DecidableEq, Repr

inductive RootRole where
  | pgc | registry | revocation | ca | note | output | program
  deriving DecidableEq, Repr

structure RootGroup where
  protocol : Protocol
  scope : NamespaceScope
  role : RootRole
  deriving DecidableEq, Repr

/-- Closed compatibility of the namespace, root role and all nonzero scope components. -/
def RootGroup.valid (g : RootGroup) : Bool :=
  match g.protocol, g.scope, g.role with
  | .pgc, .pool n, .pgc | .orchard, .pool n, .note | .ironwood, .pool n, .note
  | .masp, .pool n, .note | .fcmp, .pool n, .output | .x509, .anchor n, .ca => n != 0
  | .ivm, .program a b, .program | .bootle, .issuerPolicy a b, .revocation => a != 0 && b != 0
  | .ams, .registry a b c, .registry => a != 0 && b != 0 && c != 0
  | _, _, _ => false

structure RootKey where
  group : RootGroup
  epoch : Nat
  root : Nat
  deriving DecidableEq, Repr

def RootKey.valid (k : RootKey) : Bool :=
  k.group.valid && decide (0 < k.epoch ∧ k.epoch ≤ u64Max) && k.root != 0

def putRow {α β : Type} [DecidableEq α] (rows : α → β) (k : α) (v : β) : α → β :=
  fun i => if i = k then v else rows i

/-- Ordered error classes. This combinator expresses successive guard checks with a single
explicit publication point. No predecessor or successor world is supplied by the caller. -/
def checkAll {σ : Type} : List (Bool × Err) → Prog σ Unit
  | [] => pure ()
  | (ok, e) :: rest => do require ok e; checkAll rest

theorem checkAll_ok {σ : Type} (gs : List (Bool × Err)) (w w' : World σ) (u : Unit) :
    (checkAll gs).run w = .ok (u, w') ↔ (∀ g ∈ gs, g.1 = true) ∧ w' = w := by
  cases u
  induction gs generalizing w w' with
  | nil => simp only [checkAll, pure_ok_iff, true_and, List.not_mem_nil, false_implies, implies_true]
  | cons g rest ih =>
    rcases g with ⟨b,e⟩
    cases b <;> simp [checkAll, ih]

theorem checkAll_within {σ : Type} (gs : List (Bool × Err)) (c : Effects) :
    (checkAll (σ := σ) gs).Within c := by
  induction gs with
  | nil => exact Prog.Within.pure ()
  | cons g rest ih => exact Prog.Within.bind (Prog.Within.require _ _) (fun _ => ih)

def firstError (otherwise : Err) : List (Bool × Err) → Err
  | [] => otherwise
  | (valid, reason) :: more => if valid then firstError otherwise more else reason

theorem checks_then_fail {σ : Type} (gs : List (Bool × Err)) (e : Err) (w : World σ) :
    (do checkAll gs; fail e : Prog σ Unit).run w = .error (firstError e gs) := by
  induction gs with
  | nil => rfl
  | cons g gs ih =>
    obtain ⟨b, reason⟩ := g
    cases b <;> simp [checkAll, firstError, run_bind] at ih ⊢ <;> assumption

end Iroha.Isi.Privacy
