import Fastpq.Security.RuntimeSemantics
import Fastpq.Security.RuntimeScopes

/-! Interleaved Norito walks. Each worker performs one synchronous
reservation or one sequence check after its stateless ceiling test.
Workers may share any subset of the original counter owners. A tick
is one observation of a single word in the supplied schedule, including
unsuccessful weak compare-exchanges. The two walks of a sequence do
not form a transaction. This model assumes coherent atomic observations,
fixed limits and live owners throughout the schedule. -/

-- Rust: crates/norito/src/core.rs::struct DecodeBudgetCounters {
-- Rust: crates/norito/src/core.rs::fn charge_atomic_budget(
-- Rust: crates/norito/src/core.rs::fn enforce_decode_sequence_length(
-- Rust: crates/norito/src/core.rs::fn reserve_allocation_in(
-- Rust: crates/norito/src/core/budget_scope.rs::fn get(self, index: usize)
-- Rust: crates/norito/src/core/decode_attempt.rs::fn layers_in_order<'a>(

namespace Fastpq.Security.Runtime.History
open NoritoScope.Order

inductive Key where
  | elements (id : Address)
  | bytes (id : Address)
  deriving DecidableEq

def key : Counter → Address → Key
  | .elements => .elements
  | .bytes => .bytes

def walk (k : Counter) (c : Chain) (start : Nat) :=
  (layers c start).map (key k)

/-- Each element incurs a second charge of one byte for metadata
once every element counter has accepted the sequence. -/
def sequence (c : Chain) (start : Nat) :=
  walk .elements c start ++ walk .bytes c start

theorem walk_unique (k : Counter) (c : Chain) (start : Nat) :
    (walk k c start).Nodup := by
  apply List.Pairwise.map _ _ (layers_nodup c start)
  intro i j ne h
  apply ne
  cases k <;> simpa [key] using h

theorem sequence_unique (c : Chain) (start : Nat) :
    (sequence c start).Nodup := by
  rw [sequence,List.nodup_append]
  refine ⟨walk_unique _ _ _,walk_unique _ _ _,?_⟩
  intro x hx y hy eq
  obtain ⟨_,_,rfl⟩ := List.mem_map.mp hx
  obtain ⟨_,_,rfl⟩ := List.mem_map.mp hy
  contradiction

def meter (s : Store) : Key → Meter
  | .elements i => (s i).elements
  | .bytes i => (s i).bytes

abbrev Bank := Key → Atomic.Machine
abbrev Work := Nat → List Key
abbrev Limits := Key → UInt64
abbrev Amounts := Nat → UInt64

def init (s : Store) : Bank := fun k => Atomic.idle (meter s k).used
def limits (s : Store) : Limits := fun k => (meter s k).limit

def replace (b : Bank) (k : Key) (m : Atomic.Machine) : Bank :=
  fun j => if j = k then m else b j

inductive Op where
  | load
  | exchange (spurious : Bool)

structure Tick where
  worker : Nat
  slot : Key
  op : Op
  reply : Option Atomic.Reply

def Tick.action (t : Tick) (n : Amounts) : Atomic.Action :=
  match t.op with
  | .load => .beginCharge t.worker (n t.worker)
  | .exchange spur => .weakCas t.worker spur

def Tick.entry (t : Tick) (n : Amounts) : Option Atomic.Entry :=
  t.reply.map (fun r => ⟨t.worker,n t.worker,r⟩)

/-- A retry stays on the same word. A refusal stops the current walk,
including any metadata debits that have not yet begun. -/
def advance (w : Work) (t : Tick) (rest : List Key) : Work :=
  match t.reply with
  | none => w
  | some r => fun i => if i = t.worker then (if r.1 then rest else []) else w i

/-- A worker may issue an operation only on its current head. The atomic
machine decides its legality and computes the entire reply, including
the attempted total on failure. -/
inductive Runs (cap : Limits) (n : Amounts) :
    Bank → Work → List Tick → Bank → Work → Prop where
  | stop (b w) : Runs cap n b w [] b w
  | step {b w t rest m ts z r}
      (head : w t.worker = t.slot :: rest)
      (atom : Atomic.step (cap t.slot) (b t.slot) (t.action n) = some (m,t.entry n))
      (tail : Runs cap n (replace b t.slot m) (advance w t rest) ts z r) :
      Runs cap n b w (t::ts) z r

def commands (k : Key) (n : Amounts) (t : Tick) :=
  if t.slot = k then [t.action n] else []

def entries (k : Key) (n : Amounts) (t : Tick) :=
  if t.slot = k then (t.entry n).toList else []

variable {cap : Limits} {n : Amounts} {b z : Bank} {w r : Work} {ts : List Tick}

theorem project (h : Runs cap n b w ts z r) (k : Key) :
    Atomic.run (cap k) (b k) (ts.flatMap (commands k n)) =
      some (z k,ts.flatMap (entries k n)) := by
  induction h with
  | stop => rfl
  | @step b w t rest m ts z r head atom tail ih =>
    by_cases eq : t.slot = k
    · subst k
      simp only [replace,if_true] at ih
      simp only [List.flatMap_cons,commands,entries,if_true,List.cons_append,
        List.nil_append,Atomic.run,atom,ih,bind,Option.bind_some]
      rfl
    · simp only [replace,if_neg (Ne.symm eq)] at ih
      simpa [entries,commands,eq] using ih

theorem totals {s : Store} (h : Runs (limits s) n (init s) w ts z r) (k : Key) :
    (z k).used.toNat = (meter s k).used.toNat + Atomic.paidTotal (ts.flatMap (entries k n)) ∧
    (z k).used ≤ (meter s k).limit :=
  Atomic.bounded _ _ (meter s k).valid _ (project h k)

abbrev Record := Key × Atomic.Reply

def receipts (i : Nat) (t : Tick) : List Record :=
  if i = t.worker then t.reply.toList.map (fun p => (t.slot,p)) else []

/-- An unfinished prefix can end on a pending CAS. Every decided word
either advances exactly once or ends the entire operation. -/
inductive Progress : List Key → List Record → List Key → Prop where
  | pause (xs) : Progress xs [] xs
  | accept {k xs log left total} (tail : Progress xs log left) :
      Progress (k::xs) ((k,true,total)::log) left
  | refuse (k xs total) : Progress (k::xs) [(k,false,total)] []

theorem progress (h : Runs cap n b w ts z r) (i : Nat) :
    Progress (w i) (ts.flatMap (receipts i)) (r i) := by
  induction h with
  | stop => exact .pause _
  | @step b w t rest m ts z r head atom tail ih =>
    by_cases eq : i = t.worker
    · subst i
      cases reply : t.reply with
      | none => simpa [advance,reply,receipts] using ih
      | some p =>
        obtain ⟨ok,total⟩ := p
        cases ok
        · simp only [advance,reply,if_true,Bool.false_eq_true,if_false] at ih
          rw [head]
          have endWalk : ∀ {l left}, Progress [] l left → l = [] ∧ left = [] := by
            intro l left p; cases p; exact ⟨rfl,rfl⟩
          obtain ⟨x,y⟩ := endWalk ih
          simpa [receipts,reply,x,y] using Progress.refuse t.slot rest total
        · simp only [advance,reply,if_true] at ih
          rw [head]
          simpa [receipts,reply] using Progress.accept (k:=t.slot) (total:=total) ih
    · cases reply : t.reply <;> simpa [receipts,advance,eq,reply] using ih

theorem refusal (h : Runs cap n b w ts z r) (i : Nat)
    (failed : ((ts.flatMap (receipts i)).all fun e => e.2.1) = false) :
    ∃ before k after paid attempted, w i = before ++ k::after ∧
      ts.flatMap (receipts i) = paid ++ [(k,false,attempted)] ∧
      paid.map Prod.fst = before ∧ (paid.all fun e => e.2.1) = true ∧ r i = [] := by
  have p := progress h i
  generalize w i = xs, ts.flatMap (receipts i) = log, r i = left at *
  induction p with
  | pause => contradiction
  | refuse k xs n => exact ⟨[],k,xs,[],n,rfl,rfl,rfl,rfl,rfl⟩
  | @accept k xs log left total tail ih =>
    simp only [List.all_cons,Bool.true_and] at failed
    obtain ⟨before,j,after,paid,attempted,front,back,keys,ok,done⟩ := ih failed
    exact ⟨k::before,j,after,(k,true,total)::paid,attempted,by simp [front],by simp [back],
      by simp [keys],by simp [ok],done⟩

def paidWords (log : List Record) := (log.filter fun e => e.2.1).map Prod.fst

def others (i : Nat) (k : Key) (n : Amounts) (ts : List Tick) :=
  Atomic.paidTotal ((ts.filter (fun t => t.worker != i)).flatMap (entries k n))

theorem split_totals (i : Nat) (k : Key) (n : Amounts) (ts : List Tick) :
    Atomic.paidTotal (ts.flatMap (entries k n)) =
      (paidWords (ts.flatMap (receipts i))).count k * (n i).toNat + others i k n ts := by
  induction ts with
  | nil => simp [paidWords,others,Atomic.paidTotal]
  | cons t ts ih =>
    unfold others at ih ⊢
    unfold paidWords at ih ⊢
    by_cases who : i = t.worker
    · subst i
      by_cases whereAt : t.slot = k
      · subst k
        cases h : t.reply with
        | none => simpa [receipts,entries,h,Tick.entry] using ih
        | some p =>
          obtain ⟨ok,total⟩ := p
          cases ok <;> simp [receipts,entries,h,Tick.entry,Atomic.paidTotal,ih,Nat.add_mul,
            Nat.add_comm,Nat.add_left_comm]
      · cases h : t.reply with
        | none => simpa [receipts,entries,h,whereAt] using ih
        | some p =>
          obtain ⟨ok,total⟩ := p
          cases ok <;> simpa [receipts,entries,h,whereAt,List.count_cons,Ne.symm whereAt] using ih
    · have eq : (t.worker != i) = true := by simp [Ne.symm who]
      simp only [List.flatMap_cons,receipts,if_neg who,List.nil_append,List.filter_cons,eq,if_true]
      cases h : t.reply with
      | none => simpa [entries,h,Tick.entry] using ih
      | some p =>
        obtain ⟨ok,total⟩ := p
        by_cases whereAt : t.slot = k
        · simp [entries,whereAt,h,Tick.entry,Atomic.paidTotal,ih,Nat.add_comm,
            Nat.add_assoc]
        · simpa [entries,whereAt] using ih

/-- The other workers' successful charges remain visible. The refusing
worker contributes precisely one debit to each earlier word, even when
its input chain contains repeated identities. -/
theorem prefix_debits {s : Store} (h : Runs (limits s) n (init s) w ts z r)
    (i : Nat) (uniq : (w i).Nodup)
    (failed : ((ts.flatMap (receipts i)).all fun e => e.2.1) = false) :
    ∃ before k after attempted, w i = before ++ k::after ∧ r i = [] ∧
      (ts.flatMap (receipts i)).getLast? = some (k,false,attempted) ∧
      ∀ j, (z j).used.toNat = (meter s j).used.toNat + others i j n ts +
        (if j ∈ before then (n i).toNat else 0) := by
  obtain ⟨before,k,after,paid,attempted,front,back,keys,ok,done⟩ := refusal h i failed
  refine ⟨before,k,after,attempted,front,done,by simp [back],?_⟩
  have same : paidWords (ts.flatMap (receipts i)) = before := by
    rw [back,paidWords,List.filter_append,List.filter_eq_self.mpr (List.all_eq_true.mp ok)]
    simpa using keys
  rw [front,List.nodup_append] at uniq
  intro j
  rw [(totals h j).1,split_totals i j n ts,same]
  rw [uniq.1.count]
  split <;> simp <;> omega

def put (s : Store) (k : Key) (m : Meter) : Store :=
  match k with
  | .elements i => write s i (update .elements m (s i))
  | .bytes i => write s i (update .bytes m (s i))

private theorem put_meter (s : Store) (k : Key) (m : Meter) (j : Key) :
    meter (put s k m) j = if j = k then m else meter s j := by
  cases k with
  | elements i | bytes i =>
    cases j with
    | elements a | bytes a =>
      by_cases eq : a = i <;> simp [meter,put,write,update,eq]

/-- The full isolated execution uses the existing Meter operation at
each address. The first refused counter leaves the suffix unchanged. -/
def serial (amount : UInt64) (s : Store) : List Key → Bool × Store
  | [] => (true,s)
  | k::ks =>
    match charge (meter s k) amount.toNat with
    | some a => serial amount (put s k a) ks
    | none => (false,s)

theorem serial_walk (k : Counter) (amount : UInt64) (s : Store) (ids : List Address) :
    serial amount s (ids.map (key k)) = Runtime.reserve k amount.toNat s ids := by
  induction ids generalizing s with
  | nil => rfl
  | cons i is ih =>
    rw [List.map_cons,serial,Runtime.reserve]
    rw [show meter s (key k i) = account k (s i) by cases k <;> rfl]
    cases charge (account k (s i)) amount.toNat with
    | none => rfl
    | some a => cases k <;> exact ih _

theorem serial_append (amount : UInt64) (s : Store) (xs ys : List Key) :
    serial amount s (xs ++ ys) =
      let r := serial amount s xs
      if r.1 then serial amount r.2 ys else r := by
  induction xs generalizing s with
  | nil => rfl
  | cons k ks ih =>
    rw [List.cons_append,serial,serial]
    cases charge (meter s k) amount.toNat with
    | none => rfl
    | some a => exact ih _

def agrees (cap : Limits) (b : Bank) (s : Store) :=
  ∀ j, (b j).used = (meter s j).used ∧ cap j = (meter s j).limit

private theorem keep {s : Store} (ok : agrees cap b s) (k : Key)
    (m : Atomic.Machine) (same : m.used = (b k).used) :
    agrees cap (replace b k m) s := by
  intro j
  by_cases eq : j = k
  · subst j; exact ⟨by simp [replace,same,(ok k).1],(ok k).2⟩
  · simpa [replace,eq] using ok j

private theorem charged {s : Store} (ok : agrees cap b s) (k : Key)
    (m : Atomic.Machine) (amount : UInt64) (total : Nat)
    (accepted : Atomic.spec (b k).used.toNat amount (cap k) = (m.used.toNat,true,total)) :
    ∃ a, charge (meter s k) amount.toNat = some a ∧ agrees cap (replace b k m) (put s k a) := by
  rw [(ok k).1,(ok k).2,Atomic.spec] at accepted
  split at accepted
  · next yes =>
    have h := charge_exact (meter s k) amount.toNat
    rw [NoritoScope.atomic_exact _ _ _ (meter s k).limit.toNat_lt,if_pos yes] at h
    cases heq : charge (meter s k) amount.toNat with
    | none => simp [heq] at h
    | some a =>
      simp only [heq,Option.map_some,Option.some.injEq] at h
      have eq : m.used = a.used := UInt64.toNat_inj.mp
        ((congrArg Prod.fst accepted).symm.trans h.symm)
      have same : (meter s k).limit = a.limit := by
        unfold charge at heq
        split at heq
        · cases heq; rfl
        split at heq
        · dsimp only at heq
          split at heq
          · contradiction
          split at heq
          · cases heq; rfl
          · contradiction
        · contradiction
      refine ⟨a,rfl,?_⟩
      intro j
      rw [put_meter,replace]
      split
      · next matched => subst j; exact ⟨eq,(ok k).2.trans same⟩
      · exact ok j
  · simp at accepted

private theorem rejected {s : Store} (ok : agrees cap b s) (k : Key)
    (m : Atomic.Machine) (amount : UInt64) (total : Nat)
    (refused : Atomic.spec (b k).used.toNat amount (cap k) = (m.used.toNat,false,total)) :
    charge (meter s k) amount.toNat = none ∧ agrees cap (replace b k m) s := by
  rw [Atomic.spec] at refused
  split at refused
  · simp at refused
  · next no =>
    refine ⟨?_,keep ok k m (UInt64.toNat_inj.mp (congrArg Prod.fst refused).symm)⟩
    rw [(ok k).1,(ok k).2] at no
    have h := charge_exact (meter s k) amount.toNat
    rw [NoritoScope.atomic_exact _ _ _ (meter s k).limit.toNat_lt,if_neg no] at h
    exact Option.map_eq_none_iff.mp h

def alone (w : Work) (i : Nat) := ∀ j, j ≠ i → w j = []

/-- Without a competing worker, every finished execution, including
one with spurious CAS retries, reproduces the serial decision and every
post-call counter. No fairness or bound on retries is needed. -/
theorem isolated (h : Runs cap n b w ts z r) (i : Nat) (solo : alone w i)
    (done : r i = []) {s : Store} (ok : agrees cap b s) :
    agrees cap z (serial (n i) s (w i)).2 ∧
    (serial (n i) s (w i)).1 = ((ts.flatMap (receipts i)).all fun e => e.2.1) := by
  induction h generalizing s with
  | stop => rw [done]; exact ⟨ok,rfl⟩
  | @step b w t rest m ts z r head atom tail ih =>
    have who : t.worker = i := by
      apply Classical.byContradiction; intro other
      have eq := solo _ other
      rw [head] at eq
      contradiction
    subst i
    have iso : alone (advance w t rest) t.worker := by
      intro j ne
      cases reply : t.reply <;> simp [advance,reply,ne,solo j ne]
    have lin := Atomic.step_exact _ _ _ atom
    cases reply : t.reply with
    | none =>
      simp only [Atomic.Linear,Tick.entry,reply,Option.map_none] at lin
      have next := ih iso done (keep ok t.slot m lin)
      simpa [advance,reply,receipts] using next
    | some p =>
      obtain ⟨tag,total⟩ := p
      simp only [Atomic.Linear,Tick.entry,reply,Option.map_some] at lin
      rw [head,serial]
      cases tag
      · obtain ⟨no,same⟩ := rejected ok _ m _ _ lin
        have next := ih iso done same
        rw [no]
        simpa [advance,reply,receipts,serial] using next.1
      · obtain ⟨a,yes,same⟩ := charged ok _ m _ _ lin
        have next := ih iso done same
        rw [yes]
        simpa [advance,reply,receipts] using next

theorem reserve_eq {s : Store} (h : Runs (limits s) n (init s) w ts z r)
    (i : Nat) (solo : alone w i) (done : r i = []) (k : Counter) (c : Chain) (start : Nat)
    (plan : w i = walk k c start) :
    let out := Runtime.reserve k (n i).toNat s (layers c start)
    agrees (limits s) z out.2 ∧ out.1 = ((ts.flatMap (receipts i)).all fun e => e.2.1) := by
  have eq := isolated h i solo done (s:=s) (fun _ => ⟨rfl,rfl⟩)
  rw [plan,walk,serial_walk] at eq
  exact eq

theorem sequence_eq {s : Store} (h : Runs (limits s) n (init s) w ts z r)
    (i : Nat) (solo : alone w i) (done : r i = []) (c : Chain) (start : Nat)
    (plan : w i = sequence c start) :
    let ids := layers c start
    let first := Runtime.reserve .elements (n i).toNat s ids
    let out := if first.1 then Runtime.reserve .bytes (n i).toNat first.2 ids else first
    agrees (limits s) z out.2 ∧ out.1 = ((ts.flatMap (receipts i)).all fun e => e.2.1) := by
  have eq := isolated h i solo done (s:=s) (fun _ => ⟨rfl,rfl⟩)
  rw [plan,sequence,serial_append,walk,walk,serial_walk] at eq
  simp only [serial_walk] at eq
  exact eq

/-- Two reservations for one byte, on the same two owners in reverse
order. Each worker wins one CAS before checking the other owner. -/
def crossed : List Tick :=
  [⟨0,.bytes 0,.load,none⟩, ⟨1,.bytes 1,.load,none⟩,
   ⟨0,.bytes 0,.exchange false,some (true,1)⟩,
   ⟨1,.bytes 1,.exchange false,some (true,1)⟩,
   ⟨0,.bytes 1,.load,some (false,2)⟩, ⟨1,.bytes 0,.load,some (false,2)⟩]

def twoWalks : Work
  | 0 => walk .bytes [[0,1]] 0
  | 1 => walk .bytes [[0,1]] 1
  | _ => []

private theorem follow {t : Tick} (rest : List Key)
    (head : w t.worker = t.slot :: rest)
    (atom : Atomic.step (cap t.slot) (b t.slot) (t.action n) =
      some (((Atomic.step (cap t.slot) (b t.slot) (t.action n)).getD (b t.slot,none)).1,t.entry n))
    (tail : ∃ z r, Runs cap n
      (replace b t.slot ((Atomic.step (cap t.slot) (b t.slot) (t.action n)).getD (b t.slot,none)).1)
      (advance w t rest) ts z r) : ∃ z r, Runs cap n b w (t::ts) z r := by
  obtain ⟨z,r,h⟩ := tail
  exact ⟨z,r,.step head atom h⟩

theorem crossed_refusals :
    (∃ z r, Runs (fun _ => 1) (fun _ => 1) (fun _ => Atomic.idle 0) twoWalks crossed z r) ∧
      crossed.flatMap (receipts 0) = [(.bytes 0,true,1),(.bytes 1,false,2)] ∧
      crossed.flatMap (receipts 1) = [(.bytes 1,true,1),(.bytes 0,false,2)] := by
  refine ⟨?_,rfl,rfl⟩
  unfold crossed
  refine follow [.bytes 1] rfl rfl ?_
  refine follow [.bytes 0] rfl rfl ?_
  refine follow [.bytes 1] rfl rfl ?_
  refine follow [.bytes 0] rfl rfl ?_
  refine follow [] rfl rfl ?_
  refine follow [] rfl rfl ?_
  exact ⟨_,_,.stop _ _⟩

end Fastpq.Security.Runtime.History
