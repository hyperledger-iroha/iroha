import FastpqPermitRows
import FastpqTransitionAcquire

/-! Account for the original write-plan reservation in from_inputs.
The two visitors supply the port sequence and the lists of nested clone
layout sizes. The first sizes the reservation. The second splits it.
The caller supplies the allocator results. This projection tracks charges
and layout failures. Clone contents, actual allocation and the validity of
the host's atomic observations are separate obligations. -/
-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::pub(super) fn from_inputs<'a, I>(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::fn reserve(
-- Rust: crates/iroha_allocation/src/allocation/buffer.rs::pub fn from_reservation(
-- Rust: crates/iroha_allocation/src/lib.rs::pub fn try_split(
namespace Fastpq.Security.PermitRowsGrant
open PermitRows (stride Rows Represents)
set_option maxHeartbeats 1000000
set_option maxRecDepth 8192

/-- Row, order, lifecycle and charge sizes come from the same arm64 build. -/
def total (ports : Nat) (nested : List Nat) :=
  nested.sum + stride*ports + 24*nested.length + 8*ports + 48*ports

def preflight (n : Nat) (xs : List Nat) : Option Nat :=
  let rows := stride*n
  let order := 8*n
  let life := 48*n
  let ledger := 24*xs.length
  if 2^63 ≤ rows ∨ 2^63 ≤ order ∨ 2^63 ≤ life ∨ 2^63 ≤ ledger then none
  else if 2^64 ≤ xs.length ∨ 2^64 ≤ xs.sum then none
  else if 2^64 ≤ xs.sum + rows then none
  else if 2^64 ≤ xs.sum + rows + ledger then none
  else if 2^64 ≤ xs.sum + rows + ledger + order then none
  else if 2^64 ≤ xs.sum + rows + ledger + order + life then none
  else some (xs.sum + rows + ledger + order + life)

variable {n b : Nat} {xs ys : List Nat}

theorem refused {P : Prop} [Decidable P] {a : Option Nat} :
    (if P then none else a) = some b ↔ ¬P ∧ a = some b := by
  by_cases test : P <;> simp [test]

theorem checked : preflight n xs = some b ↔
    stride*n < 2^63 ∧ 24*xs.length < 2^63 ∧ total n xs < 2^64 ∧ b = total n xs := by
  unfold preflight total stride
  dsimp only
  rw [refused,refused,refused,refused,refused,refused,Option.some.injEq]
  omega

/-- An inline posting increases the amount protected inside the original
reservation. A heap posting first splits a charge. A null allocation then
returns just that charge. A nested posting also needs a vacant ledger slot. -/
inductive Kind where
  | inPlace
  | heap (granted : Bool)
  | nested
  deriving DecidableEq

structure Cost where
  bytes : Nat
  kind : Kind

structure Account where
  remaining : Nat
  protectedBytes : Nat
  slots : Nat
  ledger : Bool
  splits : List Nat
  deriving DecidableEq

def Account.refunds (s : Account) := s.remaining :: s.splits

def start (bytes count : Nat) : Account := ⟨bytes,0,count,decide (count ≠ 0),[]⟩

def Account.charge (s : Account) (cost : Nat) (slots : Nat) : Account :=
  {s with remaining := s.remaining - cost,slots,splits := cost :: s.splits}

inductive Result where
  | done (account : Account)
  | full (account : Account)
  | refused (account : Account)
  | null (account : Account)

def Result.wallet : Result → Account
  | .done a | .full a | .refused a | .null a => a

/-- Only inline rows can have protected bytes before a later acquisition.
All three port arrays have the same count and therefore the same backing. -/
def issue (s : Account) : List Cost → Result
  | [] => .done s
  | c::cs =>
    if c.bytes + s.protectedBytes > s.remaining then .refused s else
    match c.kind with
    | .inPlace =>
      issue {s with protectedBytes := s.protectedBytes + c.bytes} cs
    | .heap granted =>
      let after := s.charge c.bytes s.slots
      if granted || c.bytes == 0 then issue after cs else .null after
    | .nested =>
      let after := s.charge c.bytes (s.slots-1)
      if s.slots = 0 then .full (if s.ledger then after else s) else issue after cs

theorem conserved (s : Account) (cs : List Cost) :
    (issue s cs).wallet.refunds.sum = s.refunds.sum := by
  induction cs generalizing s with
  | nil => rfl
  | cons c cs ih =>
    rw [issue]
    split
    · rfl
    split
    · exact ih _
    · split
      · rw [ih]
        simp only [Account.refunds,Account.charge,List.sum_cons]
        omega
      · simp only [Result.wallet,Account.refunds,Account.charge,List.sum_cons]
        omega
    · split
      · split
        · simp only [Result.wallet,Account.refunds,Account.charge,List.sum_cons]
          omega
        · rfl
      · rw [ih]
        simp only [Account.refunds,Account.charge,List.sum_cons]
        omega

def Cost.heapOK (c : Cost) : Prop :=
  match c.kind with
  | .heap granted => granted = true ∨ c.bytes = 0
  | _ => True

def Cost.count (c : Cost) : Nat := if c.kind = .nested then 1 else 0
def Cost.localBytes (c : Cost) : Nat := if c.kind = .inPlace then c.bytes else 0

def Ready (s : Account) (cs : List Cost) :=
  (cs.map Cost.bytes).sum + s.protectedBytes ≤ s.remaining ∧
    (cs.map Cost.count).sum ≤ s.slots ∧ ∀ c ∈ cs, c.heapOK

def Ended (s : Account) (cs : List Cost) (u : Account) :=
  u.protectedBytes = s.protectedBytes + (cs.map Cost.localBytes).sum ∧
    u.remaining + (cs.map Cost.bytes).sum = s.remaining + (cs.map Cost.localBytes).sum ∧
    u.slots + (cs.map Cost.count).sum = s.slots

/-- The characterization allows a smaller second visit. Core checks for
unspent credit after the visit and before publishing the plan. -/
theorem issued (s : Account) (cs : List Cost) (valid : s.protectedBytes ≤ s.remaining) :
    (∃ u, issue s cs = .done u) ↔ Ready s cs := by
  induction cs generalizing s with
  | nil => simp [issue,Ready,valid]
  | cons c cs ih =>
    rw [issue]
    simp only [Ready,List.map_cons,List.sum_cons,List.forall_mem_cons]
    split
    · simp
      omega
    · rename_i room
      rcases c with ⟨b,k⟩
      change ¬ b + s.protectedBytes > s.remaining at room
      cases k with
      | inPlace =>
        rw [ih _ (by dsimp only; omega)]
        simp [Ready,Cost.count,Cost.heapOK]
        omega
      | heap granted =>
        have enough : (s.charge b s.slots).protectedBytes ≤ (s.charge b s.slots).remaining := by
          simp only [Account.charge]
          omega
        dsimp only
        have take := ih _ enough
        split
        · rw [take]; simp [Ready,Account.charge,Cost.count,Cost.heapOK]
          rename_i go
          simp at go
          grind
        · rename_i go
          simp at go
          simp [go,Cost.heapOK]
      | nested =>
        dsimp only
        split
        · simp [Cost.count]
          omega
        · rw [ih _ (by simp only [Account.charge]; omega)]
          simp [Ready,Account.charge,Cost.count,Cost.heapOK]
          grind

theorem balance (s : Account) (cs : List Cost) {u : Account} (ok : issue s cs = .done u) :
    Ended s cs u := by
  induction cs generalizing s with
  | nil => cases ok; simp [Ended]
  | cons c cs ih =>
    rw [issue] at ok
    split at ok
    · contradiction
    rename_i room
    rcases c with ⟨b,k⟩
    change ¬ b + s.protectedBytes > s.remaining at room
    cases k with
    | inPlace =>
      have eq := ih _ ok
      simp [Ended,Cost.localBytes,Cost.count] at eq ⊢
      omega
    | heap granted =>
      dsimp only at ok
      split at ok
      · have eq := ih _ ok
        simp [Ended,Cost.localBytes,Cost.count,Account.charge] at eq ⊢
        omega
      · contradiction
    | nested =>
      dsimp only at ok
      split at ok
      · contradiction
      · have eq := ih _ ok
        simp [Ended,Cost.localBytes,Cost.count,Account.charge] at eq ⊢
        omega

structure Grants where
  ledger : Bool
  writes : Bool
  order : Bool
  lifecycles : Bool

def arrays (g : Grants) (n : Nat) (count : Nat) : List Cost :=
  let mode := fun allocated => if n > 2 then Kind.heap allocated else Kind.inPlace
  [⟨24*count,.heap g.ledger⟩,⟨stride*n,mode g.writes⟩,
    ⟨8*n,mode g.order⟩,⟨48*n,mode g.lifecycles⟩]

def charges (ys : List Nat) := ys.map fun b => Cost.mk b .nested

def tasks (g : Grants) (n count : Nat) (ys : List Nat) := arrays g n count ++ charges ys

def Grants.enough (g : Grants) (n count : Nat) :=
  (count = 0 ∨ g.ledger = true) ∧
    (n ≤ 2 ∨ g.writes = true ∧ g.order = true ∧ g.lifecycles = true)

def kept (n : Nat) := if n > 2 then 0 else 224*n

theorem nested (ys : List Nat) :
    ((charges ys).map Cost.bytes).sum = ys.sum ∧
    ((charges ys).map Cost.count).sum = ys.length ∧
    ((charges ys).map Cost.localBytes).sum = 0 ∧
    ∀ c ∈ charges ys, c.heapOK := by
  induction ys with
  | nil => simp [charges]
  | cons b ys ih =>
    change (((⟨b,.nested⟩ : Cost)::charges ys).map Cost.bytes).sum = _ ∧ _
    simp only [charges,List.map_cons,List.sum_cons,List.length_cons,List.forall_mem_cons] at ih ⊢
    simp [Cost.count,Cost.heapOK,Cost.localBytes] at ih ⊢
    omega

theorem demands (g : Grants) (n count : Nat) (ys : List Nat) :
    ((tasks g n count ys).map Cost.bytes).sum = 224*n + 24*count + ys.sum ∧
    ((tasks g n count ys).map Cost.count).sum = ys.length ∧
    ((tasks g n count ys).map Cost.localBytes).sum = kept n ∧
    ((∀ c ∈ tasks g n count ys, c.heapOK) ↔ g.enough n count) := by
  obtain ⟨a,b,c,d⟩ := nested ys
  simp only [tasks,List.map_append,List.sum_append,List.forall_mem_append,a,b,c]
  rw [and_iff_left d]
  by_cases large : n > 2 <;>
    simp [arrays,large,Cost.localBytes,Cost.count,Cost.heapOK,kept,stride,Grants.enough] <;> grind

variable {g : Grants} {u : Account}

/-- Funding need not fix equal nested counts. It tests ledger capacity
and equality of the aggregate spend at the end of the second visit. -/
def fund (g : Grants) (n : Nat) (xs ys : List Nat) : Option Account := do
  let b ← preflight n xs
  match issue (start b xs.length) (tasks g n xs.length ys) with
  | .done a => if a.remaining = a.protectedBytes then some a else none
  | _ => none

def Valid (g : Grants) (n : Nat) (xs ys : List Nat) :=
  stride*n < 2^63 ∧ 24*xs.length < 2^63 ∧ total n xs < 2^64 ∧
    g.enough n xs.length ∧ ys.length ≤ xs.length ∧ ys.sum = xs.sum

theorem terminal (ok : issue (start (total n xs) xs.length) (tasks g n xs.length ys) = .done u) :
    u.protectedBytes = kept n ∧ u.remaining + ys.sum = xs.sum + kept n ∧
    u.slots + ys.length = xs.length := by
  obtain ⟨a,b,c,_⟩ := demands g n xs.length ys
  have eq := balance _ _ ok
  simp only [Ended,start,total,stride,a,b,c] at eq
  omega

theorem funded : (∃ a, fund g n xs ys = some a) ↔ Valid g n xs ys := by
  obtain ⟨a,b,_,d⟩ := demands g n xs.length ys
  have ready := issued (start (total n xs) xs.length) (tasks g n xs.length ys) (Nat.zero_le _)
  simp only [Ready,start,a,b,d,Nat.add_zero] at ready
  constructor
  · rintro ⟨acc,ok⟩
    unfold fund at ok
    obtain ⟨bytes,price,ok⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨rows,ledger,width,rfl⟩ := checked.mp price
    split at ok
    · rename_i endState ran
      split at ok
      · obtain ⟨_,room,grants⟩ := ready.mp ⟨_,ran⟩
        obtain ⟨held,amount,_⟩ := terminal ran
        exact ⟨rows,ledger,width,grants,room,by omega⟩
      · contradiction
    · contradiction
  · rintro ⟨rows,ledger,width,grants,room,bill⟩
    have pre : preflight n xs = some (total n xs) := checked.mpr ⟨rows,ledger,width,rfl⟩
    obtain ⟨a,ok⟩ := ready.mpr ⟨by unfold total stride; omega,room,grants⟩
    obtain ⟨held,amount,_⟩ := terminal ok
    have left : a.remaining = a.protectedBytes := by omega
    exact ⟨a,by simp only [fund,pre,bind,Option.bind,start,ok,left,↓reduceIte]⟩

theorem charged (ok : fund g n xs ys = some u) :
    u.remaining = kept n ∧ u.protectedBytes = kept n ∧
    u.refunds.sum = total n xs ∧ u.slots + ys.length = xs.length := by
  unfold fund at ok
  obtain ⟨bytes,price,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨_,_,_,rfl⟩ := checked.mp price
  split at ok
  · rename_i endState ran
    split at ok
    · cases ok
      obtain ⟨held,_,slots⟩ := terminal ran
      have sum := conserved (start (total n xs) xs.length) (tasks g n xs.length ys)
      rw [ran] at sum
      simp only [Result.wallet,start,Account.refunds,List.sum_cons,List.sum_nil,Nat.add_zero] at sum
      exact ⟨by omega,held,sum,slots⟩
    · contradiction
  · contradiction

/-- Post both visitors' charges and fill the actual unsorted port array.
The grant condition abstracts successful independent host cloning. -/
def construct {α : Type} (g : Grants) (xs ys : List Nat) (ws : List α) :
    Option (Account × Rows α) := do
  let a ← fund g ws.length xs ys
  let r ← PermitRows.build stride ws
  return (a,r)

theorem allocated {α : Type} {ws : List α} :
    (∃ ar, construct g xs ys ws = some ar) ↔ Valid g ws.length xs ys := by
  constructor
  · rintro ⟨ar,done⟩
    obtain ⟨a,ok,_⟩ := Option.bind_eq_some_iff.mp done
    exact funded.mp ⟨a,ok⟩
  · intro h
    obtain ⟨a,ok⟩ := funded.mpr h
    obtain ⟨r,run⟩ := PermitRows.available (by decide) h.1
    exact ⟨(a,r),by simp only [construct,ok,run,bind,Option.bind,pure,Pure.pure]⟩

theorem initialized {α : Type} {ws : List α} {r : Rows α}
    (ok : construct g xs ys ws = some (u,r)) :
    Represents r ws ∧ u.remaining = kept ws.length ∧
      u.refunds.sum = total ws.length xs ∧ ys.sum = xs.sum := by
  obtain ⟨a,acquired,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨t,ready,ok⟩ := Option.bind_eq_some_iff.mp ok
  cases ok
  obtain ⟨left,_,refunded,_⟩ := charged acquired
  exact ⟨PermitRows.built ready,left,refunded,(funded.mp ⟨_,acquired⟩).2.2.2.2.2⟩

theorem constructed {α : Type} {ws : List α} (ok : fund g ws.length xs ys = some u) :
    ∃ r, PermitRows.build stride ws = some r ∧ construct g xs ys ws = some (u,r) := by
  have h : Valid g ws.length xs ys := funded.mp ⟨_,ok⟩
  obtain ⟨r,run⟩ := PermitRows.available (by decide) h.1
  exact ⟨r,run,by simp only [construct,ok,run,bind,Option.bind,pure,Pure.pure]⟩

/-- A zero-byte entry gives no atomic refund. This also accounts for an
absent charge buffer and an exhausted reservation. -/
def positive (ns : List Nat) := ns.filter fun x => decide (0 < x)

theorem collected (ns : List Nat) : (positive ns).sum = ns.sum := by
  induction ns with
  | nil => rfl
  | cons n ns ih =>
    cases n with
    | zero => simpa [positive] using ih
    | succ n => simp [positive] at ih ⊢; exact ih

open TransitionRefund (Action State drops swaps)
open TransitionAcquire (Demand Attempt request grant acquire Retired)

variable {limit bytes snapshot seen : UInt64} {control after : Nat}
    {s v : State} {acts : List Action} {other : List Nat}
    {d : Demand} {steps : List Attempt}

theorem settle
    (req : request limit bytes (some snapshot) = some d)
    (ok : grant d seen steps s after) (valid : TransitionRefund.Valid control s)
    (active : s.word ≠ TransitionRefund.closed) (loaded : snapshot.toNat ≤ s.word)
    (amount : u.refunds.sum = bytes.toNat) (live : other.sum = s.live)
    (order : (drops acts).Perm (other ++ positive u.refunds))
    (once : (acts.map swaps).sum = 1)
    (done : TransitionRefund.run (acquire s d after) acts = some v) :
    Retired control v := by
  obtain ⟨good,on_,paid,_⟩ := TransitionAcquire.reservation req ok valid active loaded
  apply TransitionRefund.settled good on_ done _ once
  have sum_eq {a b : List Nat} (perm : a.Perm b) : a.sum = b.sum := by
    induction perm with
    | nil => rfl
    | cons _ _ ih => rw [List.sum_cons,List.sum_cons,ih]
    | swap x y xs => simp only [List.sum_cons]; omega
    | trans _ _ ih₁ ih₂ => exact ih₁.trans ih₂
  rw [TransitionRefund.drops_sum,sum_eq order,List.sum_append,collected,amount,live,paid]

/-- After the last spender retires, a partial traversal can be abandoned
at any point. This includes null allocation after splitting the charge,
a refused split and a full nested ledger. The owner supplies the drop
order interleaved with the closing swap and other clients of the pool. -/
theorem retire_prefix
    (req : request limit bytes (some snapshot) = some d)
    (ok : grant d seen steps s after) (valid : TransitionRefund.Valid control s)
    (active : s.word ≠ TransitionRefund.closed) (loaded : snapshot.toNat ≤ s.word)
    (price : preflight n xs = some bytes.toNat) (k : Nat)
    (account : u = (issue (start bytes.toNat xs.length) ((tasks g n xs.length ys).take k)).wallet)
    (live : other.sum = s.live)
    (order : (drops acts).Perm (other ++ positive u.refunds))
    (once : (acts.map swaps).sum = 1)
    (done : TransitionRefund.run (acquire s d after) acts = some v) :
    Retired control v ∧ u.refunds.sum = total n xs := by
  have amount : u.refunds.sum = bytes.toNat := by
    rw [account,conserved]
    simp [start,Account.refunds]
  exact ⟨settle req ok valid active loaded amount live order once done,
    amount.trans (checked.mp price).2.2.2⟩

end Fastpq.Security.PermitRowsGrant
