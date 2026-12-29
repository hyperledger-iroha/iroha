import FastpqDeployPrepare

/-! Linked arm64, e3ab3bf1dc1a. A successful SourceDestination::take_complete
transfers the three charged vector headers without copying their elements.
The poll local has a 328-byte FundedRecord. The success arm transfers its
first word separately and the other 320 bytes via a scratch buffer. The
caller adds the SourceOwner discriminant and starts its cursor at zero.

The exact instruction windows and symbolic origins of these transfers are
recomputed by custody.py. Here the fields are byte images after finishing
and reversing the pending tapes. Candidate contents, validity of pointer
loads, disjoint writable slots and normal memcpy effects are external.
Addresses below are unbounded until the final native multiply-add, where
the explicit bounds ensure the hardware results agree. The projected
verification gate models the unequal-count exit and its normal successor.
TODO: derive the other verification results, namespace and custody checks,
the allocation and drop semantics, loop completion and linked load
correspondence. A successful transfer alone cannot authenticate a record. -/

-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read/decode.rs::pub(super) fn take_complete(
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read.rs::pub(crate) fn poll(
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read.rs::fn verify_record(
-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::fn prepare_owned<'a>(
namespace Fastpq.Security.DeployCustody
open DeployResult (Image)
open DeployContext (read64 encode)
open DeployPrepare (Entry Words maxWord selectEntry)
set_option maxHeartbeats 550000
set_option maxRecDepth 8192

/-- Each tuple gives output offset, input offset, and size. Source fields
+800..919 contain the manifest, +8 the height, +945 the carrier. -/
def spans : List (Nat × Nat × Nat) :=
  [(0,576,56),(56,632,56),(112,744,56),(168,800,120),(288,8,8),(296,945,32)]

def field (x : Image) (i : Nat) : List (Nat × Nat × Nat) → Option UInt8
  | [] => none
  | (dst,src,width) :: rest =>
      if dst ≤ i ∧ i < dst+width then x (src+(i-dst)) else field x i rest

def record (destination : Image) : Image := fun i => field destination i spans

theorem handles (d : Image) (i : Fin 56) :
    record d i.val = d (576+i.val) ∧
    record d (56+i.val) = d (632+i.val) ∧
    record d (112+i.val) = d (744+i.val) := by
  refine ⟨?_,?_,?_⟩
  all_goals simp only [record,field,spans]
  all_goals repeat' first | split | omega | (congr 1 <;> omega)

theorem sameRead (x y : Image) (a b width : Nat)
    (same : ∀ i, i < width → x (a+i) = y (b+i)) :
    DeployContext.read x a width = DeployContext.read y b width := by
  induction width generalizing a b with
  | zero => rfl
  | succ n ih =>
    rw [DeployContext.read,DeployContext.read,show x a = y b from same 0 (by omega),
        ih (a+1) (b+1)]
    intro i h
    rw [show a+1+i=a+(i+1) by omega, show b+1+i=b+(i+1) by omega]
    exact same _ (by omega)

theorem pointers (d : Image) :
    read64 (record d) 0 = read64 d 576 ∧
    read64 (record d) 8 = read64 d 584 ∧
    read64 (record d) 16 = read64 d 592 ∧
    read64 (record d) 64 = read64 d 640 ∧
    read64 (record d) 72 = read64 d 648 ∧
    read64 (record d) 120 = read64 d 752 ∧
    read64 (record d) 128 = read64 d 760 := by
  refine ⟨?_,?_,?_,?_,?_,?_,?_⟩
  all_goals
    apply sameRead
    intro i h
    simp only [record,field,spans]
    repeat' first | split | omega | (congr 1 <;> omega)

/-- The retained record can also come from a previous poll. The temporary
slot starts at SP+0x4250 and the poll result starts in caller storage. -/
def decoded (reader : Image) : Image := fun i => reader (15656+i)

def deliver (reader r : Image) : Image := fun i =>
  if i < 13640 then reader (1752+i)
  else if i < 13648 then r (i-13640)
  else if i < 13968 then r (8+(i-13648))
  else if i < 13976 then reader (16112+(i-13968))
  else none

def owner (reader r : Image) : Image := fun i =>
  if i < 8 then encode 2 i else deliver reader r (i-8)

theorem payload (reader r : Image) (i : Fin 328) :
    owner reader r (13648+i.val) = r i.val := by
  simp only [owner,deliver]
  repeat' first | split | omega | (apply congrArg r <;> omega)

theorem words (reader r : Image) (offset : Nat) (fits : offset + 8 ≤ 328) :
    read64 (owner reader r) (13648+offset) = read64 r offset := by
  apply sameRead
  intro i h
  rw [Nat.add_assoc]
  exact payload _ _ ⟨offset+i,by omega⟩

theorem ownerTag (reader r : Image) : read64 (owner reader r) 0 = 2 := by
  apply DeployContext.readWritten _ _ _ _ _ (by decide)
  intro i h
  simp [owner,h]

theorem pool (reader r : Image) : read64 (owner reader r) 13976 = read64 reader 16112 := by
  apply sameRead
  intro i h
  simp only [owner,deliver]
  repeat' first | split | omega | (apply congrArg reader <;> omega)

/-- The producer has the owner at +65104. The caller resets the cursor
at +79392, which is beyond the complete 13976-byte returned value. -/
def install (prior reader r : Image) : Image := fun i =>
  if 65104 ≤ i ∧ i < 65104+13984 then owner reader r (i-65104)
  else if 79392 ≤ i ∧ i < 79400 then some 0 else prior i

theorem installed (prior reader r : Image) (i : Fin 13984) :
    install prior reader r (65104+i.val) = owner reader r i.val := by
  simp only [install]
  split
  · rw [show 65104+i.val-65104=i.val by omega]
  · omega

theorem cursor (prior reader r : Image) : read64 (install prior reader r) 79392 = 0 := by
  have h : read64 (install prior reader r) 79392 = read64 (fun _ => some 0) 0 := by
    apply sameRead
    intro i bound
    simp only [install]
    split
    · omega
    split
    · rfl
    · omega
  exact h.trans (by rfl)

/-- At +0x71f6140 the unequal-count arm writes error tag 18 and returns.
The rest of verify_record supplies the downstream response. -/
def checked (r : Image) (downstream : Nat) :=
  if read64 r 128 = read64 r 72 then downstream else 18

theorem counts (r : Image) (downstream : Nat) :
    checked r downstream = maxWord ↔
    read64 r 128 = read64 r 72 ∧ downstream = maxWord := by
  unfold checked
  split
  · simp_all
  · simp_all [maxWord]

/-- CMN with 1 sets Z exactly on the missing variant. Each failed
conditional compare installs NZCV=2, hence C=1 and LO is false. -/
def below (active : Bool) (index length : Nat) :=
  let carry := if active then decide (length ≤ index) else decide ((2/2)%2 = 1)
  !carry

def inBounds (missing leaves tapes index : Nat) :=
  below (below (decide (missing ≠ maxWord)) index leaves) index tapes

theorem limits (missing leaves tapes index : Nat) :
    inBounds missing leaves tapes index = true ↔
      missing ≠ maxWord ∧ index < tapes ∧ index < leaves := by
  simp [inBounds,below]
  repeat' first | split | omega | (simp_all <;> omega)

/-- Native recovered arm, with 64-bit MADD for each slice. -/
def select (r : Image) (addr index : Nat) : Option Entry :=
  if inBounds (read64 r 0) (read64 r 72) (read64 r 128) index then
    some ⟨1,(read64 r 120 + 232*index) % 2^64,
      (read64 r 64 + 240*index) % 2^64,(addr+13976) % 2^64⟩
  else none

def memory (x : Image) (addr : Nat) : Words := fun p => read64 x (p-addr)

theorem recovered (reader r : Image) (entry : Nat → Nat → Words) (addr index : Nat) (e : Entry) :
    selectEntry (memory (owner reader r) addr) entry addr index = some e ↔
      read64 r 0 ≠ maxWord ∧ index < read64 r 128 ∧ index < read64 r 72 ∧
      e = ⟨1,read64 r 120+232*index,read64 r 64+240*index,addr+13976⟩ := by
  rw [DeployPrepare.recovered _ _ _ _ (by simp [memory,ownerTag])]
  simp only [memory,Nat.add_sub_cancel_left]
  rw [words reader r 0 (by decide),words reader r 128 (by decide),
      words reader r 72 (by decide),words reader r 120 (by decide),
      words reader r 64 (by decide)]

theorem address (reader r : Image) (entry : Nat → Nat → Words) (addr index : Nat)
    (tapeFits : read64 r 120 + 232*index < 2^64)
    (leafFits : read64 r 64 + 240*index < 2^64)
    (poolFits : addr + 13976 < 2^64) :
    select r addr index = selectEntry (memory (owner reader r) addr) entry addr index := by
  apply Option.ext
  intro e
  rw [recovered]
  simp only [select,limits,Nat.mod_eq_of_lt tapeFits,Nat.mod_eq_of_lt leafFits,Nat.mod_eq_of_lt poolFits]
  split
  · simp_all [eq_comm]
  · simp_all <;> omega

theorem fresh (reader d : Image) (entry : Nat → Nat → Words) (addr index : Nat) (e : Entry) :
    selectEntry (memory (owner reader (record d)) addr) entry addr index = some e ↔
      read64 d 576 ≠ maxWord ∧ index < read64 d 760 ∧ index < read64 d 648 ∧
      e = ⟨1,read64 d 752+232*index,read64 d 640+240*index,addr+13976⟩ := by
  obtain ⟨a,_,_,b,c,d',f⟩ := pointers d
  rw [recovered,a,b,c,d',f]
#print axioms handles
#print axioms sameRead
#print axioms pointers
#print axioms payload
#print axioms words
#print axioms ownerTag
#print axioms pool
#print axioms installed
#print axioms cursor
#print axioms counts
#print axioms limits
#print axioms recovered
#print axioms address
#print axioms fresh
end Fastpq.Security.DeployCustody
