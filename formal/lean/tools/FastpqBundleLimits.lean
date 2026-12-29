import FastpqCaptureLoading

/-! Checked byte transfers at the three memcpy sites in the bundle
callers. The normalized caller frame has its own write permissions.
Outside the frame the caller borrows the process read permissions.
A frame byte may be uninitialized, including padding in a Rust value.
Copying it preserves that state. Reading the limits requires all 72
bytes to be initialized and readable.

TODO: derive the caller frame reservation from the native thread stack
and its relation bytes from the return of batch.segment. -/

-- Rust: crates/fastpq_prover/src/backend/compact_bundle.rs::fn verify_axt_transfer_bundle_with
-- Rust: crates/fastpq_prover/src/backend/compact_bundle/execution_effect.rs::fn verify(
namespace Fastpq.Security.BundleLimits
open Native.Abi (Relation)
open IteratorMapping (Process readable writable)
open IteratorProcess (byte)
open BundleCall (Arguments Input path expected moves)
open ReturnBytes (Memory copy load)
open DecodeMoves (Transfer)
open BodyArguments (entrySP)
set_option maxHeartbeats 1200000
set_option maxRecDepth 8192

/-- A forward loop checks each access before storing the source byte.
The next read sees the updated memory. -/
def store (m : Memory) (p : Nat) (v : Option UInt8) : Memory :=
  fun q => if q = p then v else m q

def bytes (perm : Nat → Nat) : Memory → Nat → Nat → Nat → Option Memory
  | m,_,_,0 => some m
  | m,s,d,n+1 =>
    if readable (perm s) && writable (perm d) then
      bytes perm (store m d (m s)) (s+1) (d+1) n
    else none

private theorem hit {α : Type} {p : Prop} [Decidable p] {a b : α} (h : p) :
    (if p then a else b) = a := by simp [h]

private theorem miss {α : Type} {p : Prop} [Decidable p] {a b : α} (h : ¬p) :
    (if p then a else b) = b := by simp [h]

private theorem one (m : Memory) (s d n : Nat) (sep : ReturnBytes.Apart s (n+1) d (n+1)) :
    copy (store m d (m s)) (s+1) (d+1) n = copy m s d (n+1) := by
  funext p
  unfold ReturnBytes.Apart at sep
  unfold copy store
  by_cases hi : d+1 ≤ p ∧ p < d+1+n
  · rw [hit hi,miss (by omega),hit (by omega),
      show s+1+(p-(d+1)) = s+(p-d) by omega]
  · rw [miss hi]
    by_cases eq : p = d
    · subst p
      rw [hit rfl,hit (by omega),Nat.sub_self,Nat.add_zero]
    · rw [miss eq,miss (by omega)]

def Access (perm : Nat → Nat) (s d n : Nat) :=
  ∀ i, i < n → readable (perm (s+i)) = true ∧ writable (perm (d+i)) = true

theorem copied (perm : Nat → Nat) (m z : Memory) (s d n : Nat) (sep : ReturnBytes.Apart s n d n) :
    bytes perm m s d n = some z ↔ Access perm s d n ∧ z = copy m s d n := by
  induction n generalizing s d m with
  | zero =>
    have nil : copy m s d 0 = m := by
      funext i
      rw [copy,miss (by omega)]
    simp [bytes,Access,nil]
    exact eq_comm
  | succ n ih =>
    have access : Access perm s d (n+1) ↔
        (readable (perm s) && writable (perm d)) = true ∧ Access perm (s+1) (d+1) n := by
      rw [Bool.and_eq_true]
      constructor
      · intro ok
        refine ⟨ok 0 (by omega),?_⟩
        intro i hi
        rw [Nat.add_assoc,Nat.add_assoc]
        exact ok (1+i) (by omega)
      · rintro ⟨h,t⟩ (_|i) hi
        · exact h
        · simpa only [Nat.add_assoc,Nat.add_comm 1] using t i (by omega)
    rw [bytes,access]
    split
    · rw [ih _ _ _ (by unfold ReturnBytes.Apart at *; omega),one m s d n sep]
      simp_all only [true_and]
    · rename_i h; simp only [h,false_and,reduceCtorEq]

def allowed (perm : Nat → Nat) (x : Transfer) :=
  (x.src + x.size ≤ 2^64 ∧ x.dst + x.size ≤ 2^64 ∧ ReturnBytes.Apart x.src x.size x.dst x.size) ∧
  Access perm x.src x.dst x.size

def replay (perm : Nat → Nat) (m : Memory) : List Transfer → Option Memory
  | [] => some m
  | x::xs => do
    let before ← replay perm m xs
    if x.src + x.size ≤ 2^64 ∧ x.dst + x.size ≤ 2^64 ∧
      (x.src + x.size ≤ x.dst ∨ x.dst + x.size ≤ x.src) then
      bytes perm before x.src x.dst x.size
    else none

theorem replayed (perm : Nat → Nat) (m z : Memory) (xs : List Transfer) :
    replay perm m xs = some z ↔
      (∀ x ∈ xs, allowed perm x) ∧ z = DecodeMoves.replay m xs := by
  induction xs generalizing z with
  | nil => simp [replay,DecodeMoves.replay,eq_comm]
  | cons x xs ih =>
    simp only [replay,DecodeMoves.replay,bind,Option.bind_eq_some_iff,ih,List.forall_mem_cons]
    by_cases ok : x.src + x.size ≤ 2^64 ∧ x.dst + x.size ≤ 2^64 ∧
        (x.src + x.size ≤ x.dst ∨ x.dst + x.size ≤ x.src)
    · simp only [ok,↓reduceIte,copied _ _ _ _ _ _ ok.2.2,allowed,ReturnBytes.Apart,true_and]
      grind
    · simp only [ok,↓reduceIte,allowed,ReturnBytes.Apart,false_and]
      simp

def permissions (m : Process) (bottom len : Nat) (p : Nat) :=
  if bottom ≤ p ∧ p < bottom+len then 3
  else ((m p).map IteratorMapping.Cell.perm).getD 0 % 2

def Table (m : Process) :=
  ∀ i, i < 72 → readable (((m (0x11030+i)).map IteratorMapping.Cell.perm).getD 0) = true

private theorem layout (m : Process) (r : Relation) :
    (∀ x ∈ (moves r).reverse, allowed (permissions m entrySP (path r).frameSize) x) ↔
    Table m := by
  let p := path r
  let perm := permissions m entrySP p.frameSize
  have stack (q : Nat) (lo : entrySP ≤ q) (hi : q < entrySP+p.frameSize) : perm q = 3 :=
    hit ⟨lo,hi⟩
  have cap : entrySP+p.frameSize ≤ 0x11030 := by cases r <;> decide
  have table : allowed perm ⟨0x11030,p.limits,72⟩ ↔ Table m := by
    have dst : entrySP ≤ p.limits ∧ p.limits+72 ≤ entrySP+p.frameSize := by
      cases r <;> decide
    have rights (i : Nat) (hi : i < 72) :
        readable (perm (0x11030+i)) = readable (((m (0x11030+i)).map IteratorMapping.Cell.perm).getD 0) ∧
        writable (perm (p.limits+i)) = true := by
      rw [stack (p.limits+i) (by omega) (by omega)]
      refine ⟨?_,rfl⟩
      simp [perm,permissions,readable,show ¬(entrySP ≤ 0x11030+i ∧ 0x11030+i < entrySP+p.frameSize) by omega]
    constructor
    · intro ok i hi
      exact (rights i hi).1.symm.trans (ok.2 i hi).1
    · intro ok
      refine ⟨by cases r <;> decide,?_⟩
      intro i hi
      exact ⟨(rights i hi).1.trans (ok i hi),(rights i hi).2⟩
  have pair (s d : Nat) (fit : entrySP ≤ s ∧ s+p.size ≤ entrySP+p.frameSize ∧
      entrySP ≤ d ∧ d+p.size ≤ entrySP+p.frameSize ∧ ReturnBytes.Apart s p.size d p.size) :
      allowed perm ⟨s,d,p.size⟩ := by
    refine ⟨⟨?_,?_,fit.2.2.2.2⟩,?_⟩
    · change s+p.size ≤ 2^64
      omega
    · change d+p.size ≤ 2^64
      omega
    intro i hi
    change i < p.size at hi
    change readable (perm (s+i)) = true ∧ writable (perm (d+i)) = true
    rw [stack _ (by omega) (by omega),stack _ (by omega) (by omega)]
    decide
  have rel := pair p.relation p.tmp (by unfold ReturnBytes.Apart; cases r <;> decide)
  have arg := pair p.tmp p.arg (by unfold ReturnBytes.Apart; cases r <;> decide)
  simp only [List.mem_reverse]
  change (∀ x ∈ [⟨p.relation,p.tmp,p.size⟩,⟨p.tmp,p.arg,p.size⟩,⟨0x11030,p.limits,72⟩],
      allowed perm x) ↔ Table m
  simp [rel,arg,table]

/-- Select the caller frame from the direct call target. -/
def execute (a : Arguments UInt64) (m : Process) : Option Memory := do
  let r ← if a.call.dest = Link.address (BundleCall.entry .transfer) then some Relation.transfer
    else if a.call.dest = Link.address (BundleCall.entry .effect) then some Relation.effect
    else none
  replay (permissions m a.call.sp (path r).frameSize) (byte m) a.moves.reverse

theorem executed (r : Relation) (x : Input UInt64) (m : Process) (z : Memory) :
    execute (expected x r) m = some z ↔
      Table m ∧ z = DecodeMoves.execute (moves r) (byte m) := by
  have image : execute (expected x r) m =
      replay (permissions m entrySP (path r).frameSize) (byte m) (moves r).reverse := by
    have distinct : Link.address (BundleCall.entry .effect) ≠ Link.address (BundleCall.entry .transfer) := by decide
    cases r <;> simp only [execute,expected,distinct,↓reduceIte,bind,Option.bind_some]
  rw [image,replayed,layout]
  rfl

/-- On a successful transfer the relation bytes (including any padding)
and all nine limit words are available at the final argument pointers. -/
theorem arguments (r : Relation) (x : Input UInt64) (m : Process) (z : Memory)
    (ran : execute (expected x r) m = some z) :
    (∀ i, i < (path r).size → z ((path r).arg+i) = byte m ((path r).relation+i)) ∧
    (∀ i, i < 72 → z ((path r).limits+i) = byte m (0x11030+i)) ∧
    (∀ p n, 0x12008 ≤ p → load z p n = load (byte m) p n) := by
  rw [((executed r x m z).mp ran).2]
  exact ⟨BundleCall.payload r _,BundleCall.limits r _,BundleVerify.slice r _⟩

private theorem readable_byte (m : Process) (p n : Nat) (bs : List UInt8)
    (ok : load (byte m) p n = some bs) (i : Nat) (hi : i < n) :
    readable (((m (p+i)).map IteratorMapping.Cell.perm).getD 0) = true := by
  induction n generalizing p bs i with
  | zero => omega
  | succ n ih =>
    rw [load] at ok
    obtain ⟨c,hit,rest⟩ := Option.bind_eq_some_iff.mp ok
    cases i with
    | zero =>
      obtain ⟨cell,src,found⟩ := Option.bind_eq_some_iff.mp hit
      simp only [Nat.add_zero,src,Option.map_some,Option.getD_some]
      split at found
      · assumption
      · contradiction
    | succ i =>
      obtain ⟨tail,read,_⟩ := Option.bind_eq_some_iff.mp rest
      rw [show p+i.succ = p+1+i by omega]
      exact ih (p+1) tail read i (by omega)

def receive (a : Arguments UInt64) (m : Process) : Option (NoritoProof.Bytes × Codegen.Segment) := do
  let .val allocation := a.call.x0 | none
  let .val p := a.call.x2 | none
  let .val n := a.call.x3 | none
  let .sp table := a.call.x4 | none
  let after ← execute a m
  let proof ← load after p.toNat n.toNat
  let records ← load after table 72
  let l ← BundleVerify.interpret allocation records
  return (proof,l)

/-- The checked copy and the byte provenance model agree for every
process, including missing or unreadable limits and failed proof loads. -/
theorem received (r : Relation) (x : Input UInt64) (m : Process) :
    receive (expected x r) m = BundleVerify.receive (expected x r) (byte m) := by
  let consume (z : Memory) : Option (NoritoProof.Bytes × Codegen.Segment) := do
    let proof ← load z x.bytes.toNat x.length.toNat
    let records ← load z (path r).limits 72
    let l ← BundleVerify.interpret x.verifier records
    return (proof,l)
  have before : receive (expected x r) m = (execute (expected x r) m).bind consume := by
    cases r <;> rfl
  have after : BundleVerify.receive (expected x r) (byte m) =
      consume (DecodeMoves.execute (moves r) (byte m)) := by cases r <;> rfl
  rw [before,after]
  cases ran : execute (expected x r) m with
  | some z => rw [Option.bind_some,((executed r x m z).mp ran).2]
  | none =>
    have missing : load (byte m) 0x11030 72 = none := by
      cases data : load (byte m) 0x11030 72 with
      | none => rfl
      | some bs =>
        have table : Table m := readable_byte m _ _ _ data
        rw [(executed r x m _).mpr ⟨table,rfl⟩] at ran
        contradiction
    have absent := (DecodeMoves.load_eq _ _ _ _ _ (BundleCall.limits r (byte m))).trans missing
    simp only [consume,bind,absent,Option.bind_none]
    cases load (DecodeMoves.execute (moves r) (byte m)) x.bytes.toNat x.length.toNat <;> rfl

end Fastpq.Security.BundleLimits
