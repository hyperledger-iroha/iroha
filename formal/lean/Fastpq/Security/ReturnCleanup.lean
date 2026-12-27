import Fastpq.Security.ReportDrop
import Fastpq.Security.ReportExit

/-! Run the five verify_bound cleanups on the same bytes as the
report. A failed lookup or an unavailable grant prevents the epilogue.
The remaining two callers use their own drop and observer frame rules.
The concrete witness uses a separate heap and a shared Arc. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_decoded(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::impl Drop for Transcript {

namespace Fastpq.Security.ReturnCleanup
open Native.Abi (Relation)
open BodyArguments (boundSP decodedSP closureSP wrapperSP entrySP resultSlot)
open ReportDrop (Owners boundCalls series word classify)
open ReportExit (Context Drop Clean Observer Ready Quiet Stable)
open ReturnBytes (Memory Rights Access readResult)
open ReportMachine (Args)
open ReportExecution (expected snapshot)
open VerifierReport (Work)
set_option maxRecDepth 16384
set_option maxHeartbeats 2800000

/-- These bytes are outside the report scratch and epilogue saves. -/
def Visible (i : Nat) := i < boundSP + 8600 ∨ entrySP ≤ i
def Agree (m n : Memory) := ∀ i, Visible i → m i = n i

theorem load_eq {m n : Memory} (p size : Nat)
    (same : ∀ i, i < size → m (p+i) = n (p+i)) :
    ReturnBytes.load m p size = ReturnBytes.load n p size := by
  induction size generalizing p with
  | zero => rfl
  | succ size ih =>
    rw [ReturnBytes.load,ReturnBytes.load,show m p = n p from same 0 (by omega),ih (p+1)]
    intro i hi
    rw [Nat.add_assoc]
    exact same _ (by omega)

theorem word_eq {m n : Memory} (agree : Agree m n) (p : Nat)
    (seen : p+8 ≤ boundSP+8600 ∨ entrySP ≤ p) : word m p = word n p := by
  rw [word,word,load_eq (n := n) p 8 (fun i hi => agree _ (by unfold Visible; omega))]

def arcSlot := boundSP + 0x360 + 40

/-- The Arc pointer itself is a stack field. No grant covers that
field. The referenced counter is in the separate heap. -/
structure Inputs (h : Owners) (m : Memory) : Prop where
  stack : ∀ i, i < 8 → h.unowned (arcSlot+i)
  far : ∀ ptr, word m arcSlot = some ptr → entrySP ≤ ptr

theorem same_call {h : Owners} {m n : Memory} (a : Inputs h m) (eq : Agree m n)
    (i t k : Nat) (member : (i,t,k) ∈ boundCalls) :
    classify m t (boundSP+k) = classify n t (boundSP+k) := by
  obtain ⟨c,g,q,v,s⟩ := ReportDrop.recipes
  simp only [boundCalls,List.mem_cons,List.not_mem_nil,Prod.mk.injEq] at member
  rcases member with ⟨rfl,rfl,rfl⟩|⟨rfl,rfl,rfl⟩|⟨rfl,rfl,rfl⟩|⟨rfl,rfl,rfl⟩|⟨rfl,rfl,rfl⟩|bad
  · simp only [classify,c,word_eq eq (boundSP+0x1bc8) (by decide),
      word_eq eq (boundSP+0x1bc8+8) (by decide),word_eq eq (boundSP+0x1bc8+16) (by decide)]
  · simp only [classify,g,word_eq eq (boundSP+0x1a10) (by decide),
      word_eq eq (boundSP+0x1a10+8) (by decide)]
  · simp only [classify,q,word_eq eq (boundSP+0x16d0) (by decide),
      word_eq eq (boundSP+0x16d0+8) (by decide),word_eq eq (boundSP+0x16d0+16) (by decide)]
  · simp only [classify,v,word_eq eq (boundSP+0x7e0) (by decide),
      word_eq eq (boundSP+0x7e0+8) (by decide),word_eq eq (boundSP+0x7e0+16) (by decide)]
  · simp only [classify,s,word_eq eq (boundSP+0x360) (by decide),
      ← word_eq eq (boundSP+0x360+40) (by decide),bind]
    cases ptr : word m (boundSP+0x360+40) with
    | none => rfl
    | some p => simp only [Option.bind_some,word_eq eq p (Or.inr (a.far p ptr))]
  · contradiction

theorem next_inputs {h h' : Owners} {m m' : Memory} (a : Inputs h m)
    (i t k : Nat) (member : (i,t,k) ∈ boundCalls)
    (ok : ReportDrop.checked h t (boundSP+k) m = some (h',m')) : Inputs h' m' := by
  refine ⟨fun j hj => ReportDrop.unowned_next _ _ _ _ _ (a.stack j hj) _ _ ok,?_⟩
  have same : word m' arcSlot = word m arcSlot := by
    unfold word
    rw [load_eq (n := m) arcSlot 8]
    intro j hj
    obtain ⟨action,_,done⟩ := Option.bind_eq_some_iff.mp ok
    refine ReportDrop.execute_frame _ _ _ _ _ ?_ (a.stack j hj) action _ _ done
    unfold ReportDrop.localEffect arcSlot
    simp only [boundCalls,List.mem_cons,List.not_mem_nil,Prod.mk.injEq] at member
    rcases member with b|b|b|b|b|b <;> first | contradiction | omega
  rw [same]
  exact a.far

theorem mirror {h h' : Owners} {m n m' : Memory} (a : Inputs h m) (eq : Agree m n)
    (i t k : Nat) (member : (i,t,k) ∈ boundCalls)
    (ok : ReportDrop.checked h t (boundSP+k) m = some (h',m')) :
    ∃ n', ReportDrop.checked h t (boundSP+k) n = some (h',n') ∧ Agree m' n' := by
  obtain ⟨action,found,step⟩ := Option.bind_eq_some_iff.mp ok
  rw [ReportDrop.checked,← same_call a eq i t k member,found,Option.bind_some]
  cases action with
  | empty =>
    cases step
    exact ⟨n,rfl,eq⟩
  | free ptr bytes align =>
    rw [ReportDrop.execute] at step ⊢
    split at step
    · rename_i owns
      cases step
      simp only [owns,↓reduceIte]
      refine ⟨_,rfl,?_⟩
      intro j hj
      simp only [ReportDrop.unmap,eq j hj]
    · contradiction
  | release ptr strong =>
    rw [ReportDrop.execute] at step ⊢
    split at step
    · rename_i owns
      cases step
      simp only [owns]
      refine ⟨_,rfl,?_⟩
      intro j hj
      simp only [ReportDrop.release,ReportMemory.overlay,eq j hj]
    · contradiction

theorem mirror_series (calls : ReportDrop.Calls) (sub : calls ⊆ boundCalls)
    {h h' : Owners} {m n m' : Memory} (a : Inputs h m) (eq : Agree m n)
    (ok : series boundSP calls h m = some (h',m')) :
    ∃ n', series boundSP calls h n = some (h',n') ∧ Agree m' n' := by
  induction calls generalizing h m n with
  | nil => cases ok; exact ⟨n,rfl,eq⟩
  | cons c cs ih =>
    obtain ⟨i,t,k⟩ := c
    rw [series] at ok ⊢
    obtain ⟨⟨u,b⟩,step,tail⟩ := Option.bind_eq_some_iff.mp ok
    have mem := sub (List.Mem.head _)
    obtain ⟨d,next,same⟩ := mirror a eq i t k mem step
    rw [next]
    exact ih (fun _ hs => sub (.tail _ hs)) (next_inputs a i t k mem step) same tail

theorem series_eq {h : Owners} {m n : Memory} (a : Inputs h m) (eq : Agree m n) :
    (series boundSP boundCalls h m).isSome = (series boundSP boundCalls h n).isSome := by
  have rev : Inputs h n :=
    ⟨a.stack,by rw [← word_eq eq arcSlot (by decide)]; exact a.far⟩
  have lift {m n : Memory} (a : Inputs h m) (agree : Agree m n)
      (h₁ : (series boundSP boundCalls h m).isSome = true) :
      (series boundSP boundCalls h n).isSome = true := by
    obtain ⟨⟨_,_⟩,ok⟩ := Option.isSome_iff_exists.mp h₁
    obtain ⟨_,done,_⟩ := mirror_series _ (fun _ hx => hx) a agree ok
    rw [done]
    rfl
  exact Bool.eq_iff_iff.mpr ⟨lift a eq,lift rev (fun i hi => (eq i hi).symm)⟩

theorem visible_range {i : Nat} (hi : Visible i) (a b : Nat)
    (lo : boundSP+8600 ≤ a) (up : b ≤ entrySP) : i < a ∨ b ≤ i :=
  hi.imp (fun lt => Nat.lt_of_lt_of_le lt lo) (Nat.le_trans up)

theorem overlay_agree {i : Nat} (hi : Visible i) (a : Nat) (ws : List Nat) (m : Memory)
    (lo : boundSP+8600 ≤ a) (up : a + 8*ws.length ≤ entrySP) :
    ReportMemory.overlay m a (DecoderRefinement.bytesOf ws) i = m i := by
  unfold ReportMemory.overlay
  rw [ReturnBytes.width]
  split
  · rename_i hit
    rcases visible_range hi _ _ lo up with l|u
    · exact (Nat.not_lt.mpr hit.1 l).elim
    · exact (Nat.not_lt.mpr u hit.2).elim
  · rfl

theorem prepared_agree (k : Context) (m : Memory) : Agree m (ReportExit.prepare k m) := by
  intro i hi
  unfold ReportExit.prepare
  repeat' first | rfl | rw [overlay_agree hi] | simp only [ReportExit.registers,
    ReportExit.arguments,List.length_cons,List.length_nil] | decide

theorem report_agree (r : Rights) (m z : Memory) (root : Nat) (w : Work)
    (access : Access r (boundSP+8600) (boundSP+8672) resultSlot)
    (written : ReportMemory.replay r m boundSP resultSlot (snapshot root w) = some z) :
    Agree m z := by
  intro i hi
  have keep := ReportMemory.unchanged r m boundSP resultSlot root w (by decide) access i
    (visible_range hi _ _ (by decide) (by decide))
    (visible_range hi _ _ (by decide) (by decide))
  rw [written,Option.map_some] at keep
  exact (Option.some.inj keep).symm

/-- The strict sequence has already consumed the five grants before
the first register reload. Apply only the caller drops while replaying
the three frame exits. -/
def outer (d : Drop) : Drop := fun t p m =>
  if t = 0x7a83c ∨ t = 0x7a1d8 then d t p m else m

structure Callers (d : Drop) : Prop where
  decoded : ReportExit.Preserves decodedSP ReportExit.decodedCalls d
  closure : ReportExit.Preserves closureSP ReportExit.closureCalls d

theorem clean {d : Drop} (safe : Callers d) : Clean (outer d) := by
  constructor
  · intro i t off mem m a _
    simp only [ReportExit.boundCalls,List.mem_cons,List.not_mem_nil,Prod.mk.injEq] at mem
    rcases mem with ⟨_,rfl,_⟩|⟨_,rfl,_⟩|⟨_,rfl,_⟩|⟨_,rfl,_⟩|⟨_,rfl,_⟩|bad
    all_goals first | contradiction | rfl
  · intro i t off mem m a hp
    have eq := safe.decoded i t off mem m a hp
    obtain ⟨_,rfl,_⟩ := Prod.mk.inj (List.mem_singleton.mp mem) |>.imp_right Prod.mk.inj
    exact eq
  · intro i t off mem m a hp
    have eq := safe.closure i t off mem m a hp
    obtain ⟨_,rfl,_⟩ := Prod.mk.inj (List.mem_singleton.mp mem) |>.imp_right Prod.mk.inj
    exact eq

def Clear (h : Owners) := ∀ p, ReportExit.protectedByte p → h.unowned p

theorem stable {h h' : Owners} {m n : Memory} (disjoint : Clear h)
    (ok : series boundSP boundCalls h m = some (h',n)) : Stable m n := by
  intro p hp
  have above := Nat.le_trans (by decide : boundSP+0x3b0 ≤ decodedSP-32)
    (ReportExit.protected_range hp).1
  exact (ReportDrop.bound_frame _ _ _ _ above (disjoint p hp) _ _ ok).1

def proceed (k : Context) (d : Drop) (obs : Observer) (h : Owners) (m : Memory) :=
  (series boundSP boundCalls h m).bind fun z =>
    (ReportExit.finish k (outer d) obs z.2).bind fun final => readResult final.mem k.out.toNat

private theorem guarded_bind {α β : Type} (u : Option α) (f : α → Option β) (val : Option β)
    (unique : ∀ z, u = some z → f z = val) :
    u.bind f = if u.isSome then val else none := by
  cases u with
  | none => rfl
  | some z => exact unique z rfl

private theorem same_result (m n : Memory) (same : Stable m n) :
    readResult n resultSlot = readResult m resultSlot := by
  have e : ReturnBytes.load n resultSlot 112 = ReturnBytes.load m resultSlot 112 :=
    load_eq resultSlot 112 fun i hi =>
      same _ (.inl ⟨Nat.le_add_right _ _,Nat.add_lt_add_left hi _⟩)
  exact congrArg (fun w : Option (List UInt8) =>
    w.bind (fun bs => Codegen.unpack (DecoderRefinement.words bs))) e

theorem proceed_eq {k : Context} {d : Drop} {obs : Observer} {h : Owners} {m : Memory}
    (ready : Ready k m) (disjoint : Clear h) (safe : Callers d)
    (quiet : Quiet obs) (out : ReportExit.outside k.out.toNat) :
    proceed k d obs h m =
      if (series boundSP boundCalls h m).isSome then readResult m resultSlot else none := by
  unfold proceed
  apply guarded_bind
  rintro ⟨u,n⟩ ok
  have keep := stable disjoint ok
  have valid : Ready k n := ReportExit.ready_keep ready (fun i hp _ => keep i hp)
  exact (ReportExit.after_return valid (clean safe) quiet out).trans (same_result m n keep)

/-- The return byte image and all five calls share one memory.
Saved registers use the chosen incoming context. -/
def replay (k : Context) (d : Drop) (obs : Observer) (rights : Rights)
    (h : Owners) (m : Memory) (z : ReportExecution.Snapshot) :=
  (ReportMemory.replay rights (ReportExit.prepare k m) boundSP resultSlot z).bind
    (proceed k d obs h)

private theorem bind_result {α β : Type} {u : Option α} {x : α} {f : α → Option β}
    {y : Option β} (atX : u = some x) (done : f x = y) : u.bind f = y := by
  rw [atX,Option.bind_some,done]

theorem replay_eq (k : Context) (d : Drop) (obs : Observer) (rights : Rights)
    (h : Owners) (m : Memory) (root : Nat) (w : Work)
    (input : Inputs h m) (disjoint : Clear h) (safe : Callers d)
    (quiet : Quiet obs) (out : ReportExit.outside k.out.toNat)
    (access : Access rights (boundSP+8600) (boundSP+8672) resultSlot)
    (fits : root < 256^32) (small : ∀ n ∈ Codegen.counters w, n < 2^64) :
    replay k d obs rights h m (snapshot root w) =
      if (series boundSP boundCalls h m).isSome then some (root,w) else none := by
  obtain ⟨z,done,ready,correct⟩ := ReportExit.internal (ReportExit.prepared k m)
    rights root w access fits small
  have after := report_agree rights _ z root w access done
  have same : Agree m z := fun i hi => (prepared_agree k m i hi).trans (after i hi)
  unfold replay
  apply bind_result done
  rw [proceed_eq ready disjoint safe quiet out,correct,series_eq input same]

/-- The concrete descriptor layout from ReportDrop is rebased to the
linked stack. The four heap addresses and Arc address are absolute. -/
def descriptors : Memory := fun i =>
  ReportDrop.exampleMemory (if i < entrySP then i + (0x10000-boundSP) else i)

def owners (queryBytes : Nat) := ReportDrop.exampleOwners queryBytes

theorem off_stack (n : Nat) (p : Nat) (hp : p < entrySP) : (owners n).unowned p := by
  intro b grant found
  have above : entrySP ≤ b := by
    unfold owners ReportDrop.exampleOwners at found
    dsimp only at found
    split at found <;> first | contradiction | decide
  exact Or.inl (Nat.lt_of_lt_of_le hp above)

theorem clear (n : Nat) : Clear (owners n) :=
  fun i hi => off_stack n i (ReportExit.protected_range hi).2

theorem inputs (n : Nat) : Inputs (owners n) descriptors := by
  constructor
  · intro i hi
    have room : arcSlot + 8 ≤ entrySP := by decide
    exact off_stack _ _ (Nat.lt_of_lt_of_le (Nat.add_lt_add_left hi _) room)
  · intro ptr read
    have value : word descriptors arcSlot = some 0x60000 := by decide +kernel
    rw [value] at read
    cases read
    decide

theorem initialized :
    (series boundSP boundCalls (owners (80*4)) descriptors).isSome = true := by decide +kernel

theorem rejected :
    (series boundSP boundCalls (owners (77*4)) descriptors).isSome = false := by decide +kernel

def run (r : Relation) (x : Args) (queryBytes : Nat) : Option (Nat × Work) :=
  (ReportExecution.execute r x).bind
    (replay (ReportExit.context r) (fun _ _ m => m) (fun _ _ m => m)
      ReportMemory.permissions (owners queryBytes) descriptors)

theorem run_eq (r : Relation) (x : Args) (n : Nat)
    (root : x.root < 256^32) (small : ∀ j ∈ Codegen.counters (expected x), j < 2^64) :
    run r x n = if (series boundSP boundCalls (owners n) descriptors).isSome then
      some (x.root,expected x) else none := by
  have hash : (expected x).hashCalls < 2^64 := small _ (by simp [Codegen.counters])
  have safe : Callers (fun _ _ m => m) := by
    constructor <;> intro i t off _ m a _ <;> rfl
  unfold run
  apply bind_result (ReportExecution.returned r x hash)
  exact replay_eq (ReportExit.context r) _ (fun _ _ m => m) ReportMemory.permissions
    (owners n) descriptors x.root (expected x) (inputs n) (clear n) safe (fun _ _ _ _ => rfl)
    (by change ReportExit.outside 0x8100; decide) ReportMemory.granted root small

def canonical (r : Relation) (x : Args) := run r x (80*4)

theorem canonical_eq (r : Relation) (x : Args)
    (root : x.root < 256^32) (small : ∀ n ∈ Codegen.counters (expected x), n < 2^64) :
    canonical r x = some (x.root,expected x) := by
  rw [canonical,run_eq r x _ root small,initialized]
  rfl

theorem wrong_capacity (r : Relation) (x : Args)
    (root : x.root < 256^32) (small : ∀ n ∈ Codegen.counters (expected x), n < 2^64) :
    run r x (77*4) = none := by
  rw [run_eq r x _ root small,rejected]
  rfl

end Fastpq.Security.ReturnCleanup
