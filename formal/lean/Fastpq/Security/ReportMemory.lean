import Fastpq.Security.ReturnWidth
import Fastpq.Security.ReportExecution

/-! Replay the two memcpy records produced by the linked report path.
The stack image is built from the observed source words, without using
the result words. The replay validates every source byte and destination
span, then stores the zero tag. A separate proof compares those 112
bytes with the machine's own return snapshot. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::struct VerificationWork {
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::struct VerifiedDeepProof {
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(

namespace Fastpq.Security.ReportMemory
open ReturnBytes ReportExecution
open ReportMachine (Args Area Copy)
open Native.Abi (Relation)
open DecoderRefinement (bytesOf)
open VerifierReport (Work)
set_option maxRecDepth 8192
set_option maxHeartbeats 1600000

/-- Overlay an observed input range on arbitrary surrounding memory. -/
def overlay (m : Memory) (p : Nat) (bs : List UInt8) : Memory :=
  fun i => if p ≤ i ∧ i < p+bs.length then bs[i-p]? else m i

theorem placed (m : Memory) (p : Nat) (bs : List UInt8) : Has (overlay m p bs) p bs := by
  intro i b h
  have lt := (List.getElem?_eq_some_iff.mp h).choose
  unfold overlay
  split
  · rwa [Nat.add_sub_cancel_left]
  · omega

theorem retained (m : Memory) (p q : Nat) (xs ys : List UInt8)
    (h : Has m p xs) (away : ReturnBytes.Apart p xs.length q ys.length) :
    Has (overlay m q ys) p xs := by
  intro i b hi
  have lt := (List.getElem?_eq_some_iff.mp hi).choose
  unfold overlay
  unfold ReturnBytes.Apart at away
  split
  · omega
  · exact h i b hi

def stage (m : Memory) (sp : Nat) (roots counts : List Nat) :=
  overlay (overlay m (sp+8600) (bytesOf counts)) (sp+8672) (bytesOf roots)

def image (m : Memory) (sp root : Nat) (w : Work) :=
  stage m sp (Codegen.limbs root) (Codegen.counters w)

theorem sources (m : Memory) (sp root : Nat) (w : Work) :
    Has (image m sp root w) (sp+8672) (bytesOf (Codegen.limbs root)) ∧
    Has (image m sp root w) (sp+8600) (bytesOf (Codegen.counters w)) := by
  refine ⟨placed _ _ _,retained _ _ _ _ _ (placed _ _ _) (Or.inl ?_)⟩
  rw [width]
  change sp + 8600 + 72 ≤ sp + 8672
  omega

def address (sp out : Nat) : Area → Option Nat
  | .stack => some sp
  | .result => some out
  | .proof => none

def Safe (r : Rights) (m : Memory) (src dst n : Nat) :=
  (0 < src ∧ src+n ≤ 2^64) ∧ (0 < dst ∧ dst+n ≤ 2^64) ∧ ReturnBytes.Apart src n dst n ∧
  Readable r src n ∧ Writable r dst n ∧ Initialized m src n

instance (r : Rights) (m : Memory) (src dst n : Nat) : Decidable (Safe r m src dst n) := by
  unfold Safe Readable Writable
  infer_instance

def transfer (r : Rights) (sp out : Nat) (m : Memory) (c : Copy) : Option Memory := do
  let a ← address sp out c.src
  let b ← address sp out c.dst
  let src := a+c.start
  let dst := b+c.dest
  if Safe r m src dst c.count then some (copy m src dst c.count) else none

def TagAccess (r : Rights) (out : Nat) :=
  0 < out ∧ out+8 ≤ 2^64 ∧ Writable r out 8

instance (r : Rights) (out : Nat) : Decidable (TagAccess r out) := by
  unfold TagAccess Writable
  infer_instance

/-- The returned words are deliberately absent from the inputs to the
replay. Offsets and lengths come from the executed call records. -/
def replay (r : Rights) (m : Memory) (sp out : Nat) (s : Snapshot) : Option Memory := do
  let roots ← s.root
  let counts ← s.work
  let sent ← s.calls.foldlM (transfer r sp out) (stage m sp roots counts)
  if TagAccess r out then some (tag sent out) else none

theorem first_copy (r : Rights) (m : Memory) (sp out : Nat)
    (access : Access r (sp+8600) (sp+8672) out) (ready : Initialized m (sp+8600) 72) :
    transfer r sp out m ⟨.stack,0x2198,.stack,0x2200,72⟩ =
      some (copy m (sp+8600) (sp+8672+32) 72) := by
  obtain ⟨src,dst,_,read,_,write,_⟩ := access
  have h : Safe r m (sp+8600) (sp+8672+32) 72 :=
    ⟨src,by omega,Or.inl (by omega),read,write,ready⟩
  simp only [transfer,address,bind,Option.bind_some]
  rw [show sp+8672+32 = sp+8704 by omega] at h ⊢
  split
  · rfl
  · contradiction

theorem second_copy (r : Rights) (m : Memory) (sp out : Nat)
    (outside : ReturnBytes.Apart sp 8776 out 112) (access : Access r (sp+8600) (sp+8672) out)
    (ready : Initialized m (sp+8672) 104) :
    transfer r sp out m ⟨.stack,0x21e0,.result,8,104⟩ =
      some (copy m (sp+8672) (out+8) 104) := by
  obtain ⟨_,src,dst,_,read,_,write⟩ := access
  unfold ReturnBytes.Apart at outside
  have h : Safe r m (sp+8672) (out+8) 104 := by
    refine ⟨src,by omega,by unfold ReturnBytes.Apart; omega,read,?_,ready⟩
    intro i
    rw [Nat.add_assoc]
    exact write ⟨8+i.val,by omega⟩
  simp only [transfer,address,bind,Option.bind_some]
  split
  · rfl
  · contradiction

theorem tag_access (r : Rights) (sp out : Nat)
    (access : Access r (sp+8600) (sp+8672) out) : TagAccess r out := by
  obtain ⟨_,_,dst,_,_,_,write⟩ := access
  exact ⟨dst.1,by omega,fun i => write ⟨i.val,by omega⟩⟩

theorem replay_run (r : Rights) (m : Memory) (sp out root : Nat) (w : Work)
    (outside : ReturnBytes.Apart sp 8776 out 112) (access : Access r (sp+8600) (sp+8672) out) :
    replay r m sp out (snapshot root w) =
      some (run (image m sp root w) (sp+8600) (sp+8672) out) := by
  obtain ⟨roots,counts⟩ := sources m sp root w
  have first := first_copy r _ sp out access (initialized _ _ _ counts (by rw [width]; rfl))
  have next := assembled _ _ _ _ _ roots counts
  have second := second_copy r _ sp out outside access (initialized _ _ _ next (data_length _ _))
  unfold image at first second
  simp only [replay,snapshot,calls,bind,Option.bind_some,List.foldlM_cons,List.foldlM_nil,
     image,first,second,tag_access r sp out access,↓reduceIte,pure,run]

theorem replay_checked (r : Rights) (m : Memory) (sp out root : Nat) (w : Work)
    (outside : ReturnBytes.Apart sp 8776 out 112) (access : Access r (sp+8600) (sp+8672) out) :
    replay r m sp out (snapshot root w) =
      ReturnBytes.checked r (image m sp root w) (sp+8600) (sp+8672) out := by
  obtain ⟨roots,counts⟩ := sources m sp root w
  rw [replay_run r m sp out root w outside access,
    checked_run _ _ _ _ _ _ _ (stack_separated _ _ outside) access roots counts]

theorem exact (r : Rights) (m : Memory) (sp out root : Nat) (w : Work)
    (outside : ReturnBytes.Apart sp 8776 out 112) (access : Access r (sp+8600) (sp+8672) out) :
    (replay r m sp out (snapshot root w)).bind (fun after => load after out 112) =
      (snapshot root w).returned.map bytesOf := by
  rw [replay_run r m sp out root w outside access,Option.bind_some]
  obtain ⟨roots,counts⟩ := sources m sp root w
  let raw : Unit → Fin 13 → Nat := fun _ _ => 0
  have h := exact_bytes raw _ _ _ _ _ _ (stack_separated _ _ outside) roots counts
  have loaded := (load_has _ _ _).mpr h
  rw [width] at loaded
  exact loaded

theorem unchanged (r : Rights) (m : Memory) (sp out root : Nat) (w : Work)
    (outside : ReturnBytes.Apart sp 8776 out 112) (access : Access r (sp+8600) (sp+8672) out)
    (p : Nat) (offStack : p < sp+8600 ∨ sp+8776 ≤ p) (offResult : p < out ∨ out+112 ≤ p) :
    (replay r m sp out (snapshot root w)).map (fun after => after p) = some (m p) := by
  rw [replay_run r m sp out root w outside access,Option.map_some,frame _ _ _ _ _ (by omega) offResult]
  have rootLen : (bytesOf (Codegen.limbs root)).length = 32 := by rw [width]; rfl
  have workLen : (bytesOf (Codegen.counters w)).length = 72 := by rw [width]; rfl
  simp only [image,stage,overlay,rootLen,workLen]
  split
  · omega
  split
  · omega
  · rfl

def result (r : Relation) (x : Args) (rights : Rights) (m : Memory) (sp out : Nat) :
    Option (Nat × Work) := do
  let s ← execute r x
  let after ← replay rights m sp out s
  readResult after out

theorem recover (r : Relation) (x : Args) (rights : Rights) (m : Memory) (sp out : Nat)
    (outside : ReturnBytes.Apart sp 8776 out 112)
    (access : Access rights (sp+8600) (sp+8672) out)
    (root : x.root < 256^32) (small : ∀ n ∈ Codegen.counters (expected x), n < 2^64) :
    result r x rights m sp out = some (x.root,expected x) := by
  have hash : (expected x).hashCalls < 2^64 := small _ (by simp [Codegen.counters])
  obtain ⟨roots,counts⟩ := sources m sp x.root (expected x)
  simp only [result,returned r x hash,bind,Option.bind_some,
    replay_run rights m sp out x.root (expected x) outside access]
  exact ReturnBytes.recover _ _ _ _ _ _ (stack_separated _ _ outside) roots counts root small

/-- The same relative bases as boundSP and resultSlot in BodyArguments.
Only the two occupied regions are mapped. The first 104 source bytes
are already observed in the snapshot and need only read permission. -/
def stackBase := 0x3dd0
def resultBase := 0x7ea0

def permissions (p : Nat) : Right :=
  if stackBase+8600 ≤ p ∧ p < stackBase+8704 then .shared
  else if (stackBase+8704 ≤ p ∧ p < stackBase+8776) ∨
    (resultBase ≤ p ∧ p < resultBase+112) then .exclusive
  else .unmapped

theorem granted :
    Access permissions (stackBase+8600) (stackBase+8672) resultBase := by
  refine ⟨by decide,by decide,by decide,?_,?_,?_,?_⟩
  all_goals
    intro i
    unfold permissions stackBase resultBase
    split
    · first | decide | omega
    split
    · first | decide | omega
    · omega

def canonical (r : Relation) (x : Args) : Option (Nat × Work) :=
  result r x permissions (fun _ => none) stackBase resultBase

theorem canonical_eq (r : Relation) (x : Args)
    (root : x.root < 256^32) (small : ∀ n ∈ Codegen.counters (expected x), n < 2^64) :
    canonical r x = some (x.root,expected x) :=
  recover r x _ _ _ _ (by decide) granted root small

theorem trap (r : Relation) (x : Args) (valid : Valid x)
    (overflow : 2^64 ≤ (expected x).hashCalls) : canonical r x = none := by
  rw [canonical,result,outcome _ _ valid]
  split
  · omega
  · rfl

end Fastpq.Security.ReportMemory
