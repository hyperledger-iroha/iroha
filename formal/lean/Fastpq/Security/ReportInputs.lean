import Fastpq.Security.BodyArguments
import Fastpq.Security.ReportMachine
import Fastpq.Security.ReportExecution

/-! Live inputs to the work report in verify_bound. The decoder supplies
137 raw words. The leaf calls supply the two successful Rust tuples.
Their contracts specify the cells that survive across calls. Registers,
padding in the tag words and unrelated memory can vary independently. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct DeepProof {

namespace Fastpq.Security.ReportInputs
open Native.Abi (Relation)
open ReportMachine ReportCode
open BodyArguments (Inputs boundSP proofSlot resultSlot bindingSlot)
set_option maxRecDepth 16384
set_option maxHeartbeats 15000000

def translate : BodyArguments.Cell UInt64 → Value
  | .val v => .num v.toNat
  | .num n => .num n
  | .sp i =>
    if i = proofSlot then .ptr .proof 0
    else if i = resultSlot then .ptr .result 0
    else if boundSP ≤ i then .ptr .stack (i-boundSP)
    else .absent
  | _ => .absent

def memory (s : BodyArguments.State UInt64) : Memory
  | .stack, i => translate (s.mem (boundSP+i))
  | .proof, i => translate (s.mem (proofSlot+i))
  | .result, i => translate (s.mem (resultSlot+i))

/-- The six spilled arguments and the immutable decoded object. -/
structure Saved (x : Inputs UInt64) (m : Memory) : Prop where
  ret : m .stack 0x328 = .ptr .result 0
  relation : m .stack 0x330 = .num x.relation.toNat
  decoded : m .stack 0x338 = .ptr .proof 0
  len : m .stack 0x340 = .num x.length.toNat
  binding : m .stack 0x348 = .ptr .stack (bindingSlot-boundSP)
  borrow : m .stack 0x350 = .ptr .proof 0
  proof : ∀ j, j < 137 → m .proof (8*j) = .num (x.decoded j).toNat

theorem prelude_memory (r : Relation) (x : Inputs UInt64) :
    ∃ s, BodyArguments.prelude r x = some s ∧ Saved x (memory s) := by
  obtain ⟨_,_,_,s,h,_,ret,rel,obj,len,ctx,p,_,_,words⟩ := BodyArguments.forwarded 0 r x
  refine ⟨s,h,?_⟩
  constructor
  · rw [memory,ret]; rfl
  · rw [memory,rel]; rfl
  · rw [memory,obj]; rfl
  · rw [memory,len]; rfl
  · rw [memory,ctx]; rfl
  · rw [memory,p]; rfl
  · intro j hj
    rw [memory,words j hj]; rfl

structure Preserved (m n : Memory) : Prop where
  stack : ∀ i, 0x328 ≤ i → i ≤ 0x350 → i%8 = 0 → n .stack i = m .stack i
  proof : ∀ j, j < 137 → n .proof (8*j) = m .proof (8*j)

theorem Saved.keep {x : Inputs UInt64} {m n : Memory} (h : Saved x m)
    (p : Preserved m n) : Saved x n :=
  ⟨(p.stack _ (by decide) (by decide) (by decide)).trans h.ret,
   (p.stack _ (by decide) (by decide) (by decide)).trans h.relation,
   (p.stack _ (by decide) (by decide) (by decide)).trans h.decoded,
   (p.stack _ (by decide) (by decide) (by decide)).trans h.len,
   (p.stack _ (by decide) (by decide) (by decide)).trans h.binding,
   (p.stack _ (by decide) (by decide) (by decide)).trans h.borrow,
   fun j hj => (p.proof j hj).trans (h.proof j hj)⟩

def op (r : Relation) (i : Nat) :=
  (atIndex r i).map (decode (BodyLink.base r .bound + 4*i) i)

def sequence (r : Relation) (i count : Nat) :=
  (List.range count).mapM fun k => op r (i+k)

def straight (r : Relation) (i count : Nat) (s : State) : Option State := do
  (← sequence r i count).foldlM instruction s

/-- Decode the setup, BL target, and the branch after its normal return. -/
def site (r : Relation) (start count : Nat) (s : State) := do
  let t ← straight r start count s
  let .call dest ← op r (start+count) | none
  let .jump resume ← op r (start+count+1) | none
  return (dest,resume,t)

def setup (s : State) (src dst : Nat) :=
  setReg (setReg (setReg (setReg s 8 (.ptr .stack (dst/4096*4096))) 8
    (.ptr .stack dst)) 0 (.ptr .stack (src/4096*4096))) 0 (.ptr .stack src)

theorem try_targets (r : Relation) (s : State) :
    site r 891 4 s = some (3773984,897,setup s 0x1f78 0x1f10) ∧
    site r 956 4 s = some (3774320,962,setup s 0x20b0 0x2048) := by
  cases r <;> exact ⟨rfl,rfl⟩

/-- X8 at each producer is X0 at the following Try call. -/
theorem producer_targets (r : Relation) (s : State) :
    (site r 879 2 s).map (fun (d,k,t) => (d,k,t.regs 8)) =
      some (2371424,891,(setup s 0x1f78 0x1f10).regs 0) ∧
    (site r 947 7 s).map (fun (d,k,t) => (d,k,t.regs 8)) =
      some (2373356,956,(setup s 0x20b0 0x2048).regs 0) := by
  cases r <;> exact ⟨rfl,rfl⟩

def cell (m : Memory) (v : Value) (off : Nat) :=
  match v with
  | .ptr a i => m a (i+off)
  | _ => .absent

def OkTag (v : Value) : Prop :=
  ∃ tag : UInt64, v = .num tag.toNat ∧ tag.toNat % 65536 = 65535

/-- Normal Try::branch copies the successful tuple from X0 to X8.
The upper 48 padding bits of each discriminant word are unconstrained. -/
structure SuccessfulTry (input output : State) (payload : List UInt64) : Prop where
  kept : Preserved input.mem output.mem
  ok : OkTag (cell input.mem (input.regs 0) 0)
  tag : OkTag (cell output.mem (input.regs 8) 0)
  copied : ∀ j v, payload[j]? = some v →
    cell input.mem (input.regs 0) (8+8*j) = .num v.toNat ∧
    cell output.mem (input.regs 8) (8+8*j) = cell input.mem (input.regs 0) (8+8*j)

def branch (tag : Value) (err ok : Nat) : Option Nat := do
  let .num w := tag | none
  return if w%65536 = 65535 then ok else err

/-- LDRH through SP or the computed X8, then UXTH, MOV, SUBS,
CSET, TBNZ and the successful unconditional branch. -/
def test (r : Relation) (i : Nat) (s : State) : Option Nat := do
  let loadWord ← atIndex r i
  let back ← ([4,3,2,1,0].mapM fun j => atIndex r (i+j))
  let .tag16 err ← BodyDecoder.step back (i+5) (← atIndex r (i+5)) | none
  let .jump ok ← op r (i+6) | none
  branch (cell s.mem (base s (loadWord/32%32)) (2*(loadWord/1024%4096))) err ok

theorem branches (r : Relation) (s : State) :
    test r 897 s = branch (s.mem .stack 0x1f10) 904 925 ∧
    (straight r 962 1 s).bind (test r 963) = branch (s.mem .stack 0x2048) 970 991 := by
  cases r <;> exact ⟨rfl,rfl⟩

theorem OkTag.resume {v : Value} (h : OkTag v) (err ok : Nat) :
    branch v err ok = some ok := by
  obtain ⟨tag,rfl,h⟩ := h
  simp [branch,h]

structure Counts where
  firstLeaves : UInt64
  firstParents : UInt64
  folds : UInt64
  friLeaves : UInt64
  friParents : UInt64

def pair (c : Counts) := [c.firstLeaves,c.firstParents]
def triple (c : Counts) := [c.folds,c.friLeaves,c.friParents]

theorem SuccessfulTry.word {input output : State} {payload : List UInt64}
    (h : SuccessfulTry input output payload) (j : Nat) (v : UInt64)
    (e : payload[j]? = some v) :
    cell output.mem (input.regs 8) (8+8*j) = .num v.toNat :=
  (h.copied j v e).2.trans (h.copied j v e).1

def spill (m : Memory) (c : Counts) :=
  store (store m .stack 0xb8 (.num c.firstLeaves.toNat)) .stack 0xc0 (.num c.firstParents.toNat)

theorem spill_preserved (m : Memory) (c : Counts) : Preserved m (spill m c) := by
  constructor
  · intro i lo hi aligned
    simp [spill,store,show i ≠ 0xb8 by omega,show i ≠ 0xc0 by omega]
  · intro j hj
    rfl

theorem pair_words (r : Relation) :
    sequence r 925 5 = some [.ldr 0 31 0x188,.ldr 8 31 0x1f18,.str 8 31 0xb8,
      .ldr 8 31 0x1f20,.str 8 31 0xc0] := by cases r <;> rfl

theorem first_counts (r : Relation) (c : Counts) (a b : State)
    (h : SuccessfulTry (setup a 0x1f78 0x1f10) b (pair c))
    (plans : b.mem .stack 0x188 ≠ .absent) :
    test r 897 b = some 925 ∧
    (straight r 925 5 b).map (fun t => (t.regs 0,t.mem)) =
      some (b.mem .stack 0x188,spill b.mem c) := by
  have l : b.mem .stack 0x1f18 = .num c.firstLeaves.toNat := h.word 0 c.firstLeaves rfl
  have p : b.mem .stack 0x1f20 = .num c.firstParents.toNat := h.word 1 c.firstParents rfl
  constructor
  · rw [(branches r b).1]
    exact h.tag.resume 904 925
  rw [straight,pair_words]
  have p' : store b.mem .stack 0xb8 (.num c.firstLeaves.toNat) .stack 0x1f20 =
      .num c.firstParents.toNat := p
  cases hp : b.mem .stack 0x188 with
  | absent => contradiction
  | _ =>
    simp [instruction,base,load,setReg,bind,pure,Option.bind,List.foldlM,hp,l,spill,guard,p']


theorem second_counts (r : Relation) (c : Counts) (a b : State)
    (h : SuccessfulTry (setup a 0x20b0 0x2048) b (triple c)) :
    (straight r 962 1 b).bind (test r 963) = some 991 ∧
    b.mem .stack 0x2050 = .num c.folds.toNat ∧
    b.mem .stack 0x2058 = .num c.friLeaves.toNat ∧
    b.mem .stack 0x2060 = .num c.friParents.toNat := by
  rw [(branches r b).2]
  exact ⟨h.tag.resume 970 991,h.word 0 c.folds rfl,
    h.word 1 c.friLeaves rfl,h.word 2 c.friParents rfl⟩

def pack (v : UInt64) (high : Nat) := v.toNat + Codegen.radix * high

theorem pack_low (v : UInt64) (high : Nat) : pack v high % Codegen.radix = v.toNat := by
  rw [pack,Nat.add_mul_mod_self_left,Nat.mod_eq_of_lt (show v.toNat < Codegen.radix from v.toNat_lt)]

theorem pack_high (v : UInt64) (high : Nat) : pack v high / Codegen.radix = high := by
  rw [pack,Nat.add_mul_div_left _ _ (by decide : 0 < Codegen.radix),
    Nat.div_eq_of_lt (show v.toNat < Codegen.radix from v.toNat_lt),Nat.zero_add]

def args (x : Inputs UInt64) (c : Counts) : Args :=
  ⟨pack (x.decoded 30) (pack (x.decoded 31) (pack (x.decoded 32) (pack (x.decoded 33) 0))),
    x.length.toNat,(x.decoded 29).toNat,c.firstLeaves.toNat,c.firstParents.toNat,
    c.folds.toNat,c.friLeaves.toNat,c.friParents.toNat⟩

theorem valid_args (x : Inputs UInt64) (c : Counts) : ReportExecution.Valid (args x c) :=
  ⟨c.firstLeaves.toNat_lt,c.firstParents.toNat_lt,c.friLeaves.toNat_lt,c.friParents.toNat_lt⟩

def live : Area → Nat → Bool
  | .stack,i => [0x328,0x350,0x340,0xb8,0xc0,0x2050,0x2058,0x2060].contains i
  | .proof,i => [0xe8,0xf0,0xf8,0x100,0x108].contains i
  | .result,_ => false

def project (m : Memory) : Memory :=
  fun a i => if live a i then m a i else .absent

theorem projected (x : Inputs UInt64) (c : Counts) (m : Memory) (h : Saved x m)
    (l : m .stack 0xb8 = .num c.firstLeaves.toNat)
    (p : m .stack 0xc0 = .num c.firstParents.toNat)
    (f : m .stack 0x2050 = .num c.folds.toNat)
    (u : m .stack 0x2058 = .num c.friLeaves.toNat)
    (v : m .stack 0x2060 = .num c.friParents.toNat) :
    project m = initial (args x c) := by
  have t : m .proof 0xe8 = .num (x.decoded 29).toNat := h.proof 29 (by decide)
  have a : m .proof 0xf0 = .num (x.decoded 30).toNat := h.proof 30 (by decide)
  have b : m .proof 0xf8 = .num (x.decoded 31).toNat := h.proof 31 (by decide)
  have d : m .proof 0x100 = .num (x.decoded 32).toNat := h.proof 32 (by decide)
  have e : m .proof 0x108 = .num (x.decoded 33).toNat := h.proof 33 (by decide)
  funext area i
  cases area
  · unfold initial
    split <;> simp_all [project,live,args,h.ret,h.borrow,h.len]
  · unfold initial
    split <;> simp_all [project,live,args,pack_high,pack_low]
  · rfl

/-- The pair of counts remains live through queried_indices,
check_chains and the second Try call. -/
structure Carried (m n : Memory) : Prop extends Preserved m n where
  leaves : n .stack 0xb8 = m .stack 0xb8
  parents : n .stack 0xc0 = m .stack 0xc0

/-- Contracts on arbitrary machine states at the external boundaries.
The first producer preserves the six saved slots and the proof. The
second also preserves the two intervening spills. The only operand at
925 outside the tuple is a live pointer to the opening plans. -/
def Path (r : Relation) (x : Inputs UInt64) (c : Counts) (s : State) : Prop :=
  ∃ (start : BodyArguments.State UInt64) (a b d : State),
    BodyArguments.prelude r x = some start ∧ Preserved (memory start) a.mem ∧
    (∀ t, site r 891 4 a = some (3773984,897,t) → SuccessfulTry t b (pair c)) ∧
    b.mem .stack 0x188 ≠ .absent ∧
    (∀ u, straight r 925 5 b = some u → Carried u.mem d.mem) ∧
    (∀ t, site r 956 4 d = some (3774320,962,t) → SuccessfulTry t s (triple c)) ∧
    s.mem .stack 0xb8 = d.mem .stack 0xb8 ∧ s.mem .stack 0xc0 = d.mem .stack 0xc0

theorem initial_from_prelude (r : Relation) (x : Inputs UInt64) (c : Counts) (s : State)
    (h : Path r x c s) : project s.mem = initial (args x c) := by
  obtain ⟨start,a,b,d,pre,keep,h₁,plans,between,h₂,leaves,parents⟩ := h
  obtain ⟨start',pre',saved⟩ := prelude_memory r x
  rw [pre] at pre'
  cases Option.some.inj pre'
  have first := h₁ _ (try_targets r a).1
  have second := h₂ _ (try_targets r d).2
  obtain ⟨u,performed,e⟩ := Option.map_eq_some_iff.mp (first_counts r c a b first plans).2
  have carried := between u performed
  have m : u.mem = spill b.mem c := (Prod.mk.inj e).2
  rw [m] at carried
  have bSaved : Saved x b.mem := (saved.keep keep).keep first.kept
  have dSaved := (bSaved.keep (spill_preserved b.mem c)).keep carried.toPreserved
  obtain ⟨_,f,l,p⟩ := second_counts r c d s second
  exact projected x c s.mem (dSaved.keep second.kept)
    (leaves.trans carried.leaves) (parents.trans carried.parents) f l p

def overlay (m : Memory) (x : Args) : Memory :=
  fun a i => if live a i then initial x a i else m a i

theorem overlay_eq {m : Memory} {x : Args} (h : project m = initial x) :
    overlay m x = m := by
  funext a i
  cases eq : live a i <;> simp [overlay,← h,project,eq]

open ReportExecution

/-- Replay 991–1103 with arbitrary ambient registers, flags and memory.
Reset only the log of copies to observe the two report copies. -/
theorem overlay_trace (r : Relation) (x : Args) (s : State) :
    (trace (code r) 114 991 {s with mem := overlay s.mem x,copies := []}).map
      (fun (bs,t) => (bs,inspect t)) = some (machineTrace x) := by
  cases r <;> rfl

theorem execute_live (r : Relation) (x : Args) (s : State) (h : project s.mem = initial x) :
    (run (code r) 114 991 {s with copies := []}).map inspect = execute r x := by
  have eq := overlay_trace r x s
  rw [overlay_eq h] at eq
  rw [trace_eq,guarded]
  obtain ⟨⟨bs,t⟩,tr,e⟩ := Option.map_eq_some_iff.mp eq
  rw [tr,← e]
  cases hb : bs.any id <;> simp [halt,hb]

theorem execute_from_prelude (r : Relation) (x : Inputs UInt64) (c : Counts) (s : State)
    (h : Path r x c s) :
    (run (code r) 114 991 {mem := s.mem}).map inspect = execute r (args x c) :=
  execute_live r (args x c) {mem := s.mem} (initial_from_prelude r x c s h)

end Fastpq.Security.ReportInputs
