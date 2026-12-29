import FastpqDeployTapeLoop
import FastpqDeployTapeNative

/-! Operation payload movement in the linked arm64 loop at 0x109b64ca8.
The owned prefix is 440 bytes. The active fields of the borrowed argument
occupy at most 168 bytes. The leading native word of a transfer is its
source scope. It is not the Norito operation tag.

The two readers below are typed projections of the account and quantity
objects at their absolute addresses. The other reads are byte loads from
the same address space. An object must be initialized and live at each
active read. Missing bytes have no machine interpretation. The extractor
checks the pointer arithmetic, loads, stores and SIMD displacement pair
against the linked conversion body and pins the source declarations.
TODO: justify the object layouts and field identities from the compiler,
derive the two typed readers from concrete heap storage and verify active
variant loads through the append callee. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect.rs::pub enum FastpqExecutionEffectKindV1 {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/commitment.rs::impl<'a> From<&'a FastpqExecutionEffectV1> for FastpqExecutionEffectRefV1<'a> {
namespace Fastpq.Security.DeployTapePayload
open DeployResult (Image)
open DeployContext (read read64 encode)
open DeployTapeStorage (Memory view)
open DeployTapeLoop (borrow scan)
open SourceAdmission (Hash)
open FundedTape (Quantity Effect Values Op)
open GrantLookup (Key)
set_option maxHeartbeats 850000
set_option maxRecDepth 8192

structure Storage where
  bytes : Image
  account : Nat → TransactionAuth.Account
  quantity : Nat → Quantity

def source (s : Storage) (a : Nat) : Image := fun i => s.bytes (a+i)

def definition (s : Storage) (addr : Nat) : TransferWire.Definition :=
  Vector.ofFn fun i => (s.bytes (addr+i.val)).getD 0

def scope (tag value : Nat) : Option UInt64 :=
  if tag = 0 then none else some value.toUInt64

/-- Split a four-word incarnation into its 32 little-endian bytes. -/
def four (a b c d : Nat) : Image := fun i =>
  if i < 8 then encode a i
  else if i < 16 then encode b (i-8)
  else if i < 24 then encode c (i-16)
  else encode d (i-24)

def token (w : Nat → Nat) (i : Nat) : Hash :=
  DeployTapeNative.hash (four (w i) (w (i+8)) (w (i+16)) (w (i+24))) 0

theorem bounded (x : Image) (i n : Nat) : read x i n < 256^n := by
  induction n generalizing i with
  | zero => exact Nat.zero_lt_one
  | succ n ih =>
    have b := ((x i).getD 0).toNat_lt
    have h := ih (i+1)
    rw [DeployContext.read,Nat.pow_succ]
    omega

theorem fourWords (a b c d : Nat)
    (ha : a < 256^8) (hb : b < 256^8) (hc : c < 256^8) (hd : d < 256^8) :
    read64 (four a b c d) 0 = a ∧ read64 (four a b c d) 8 = b ∧
    read64 (four a b c d) 16 = c ∧ read64 (four a b c d) 24 = d := by
  refine ⟨DeployContext.readWritten _ _ _ _ ?_ ha,
    DeployContext.readWritten _ _ _ _ ?_ hb,
    DeployContext.readWritten _ _ _ _ ?_ hc,
    DeployContext.readWritten _ _ _ _ ?_ hd⟩
  · intro i hi
    simp [four,hi]
  · intro i hi
    simp [four,show ¬8+i < 8 by omega,show 8+i < 16 by omega]
  · intro i hi
    simp [four,show ¬16+i < 16 by omega,show ¬16+i < 8 by omega,show 16+i < 24 by omega]
  · intro i hi
    simp [four,show ¬24+i < 24 by omega,show ¬24+i < 8 by omega,show ¬24+i < 16 by omega]

theorem tokenBytes (x : Image) (i : Nat) :
    token (read64 x) i = DeployTapeLoop.hash x i := by
  let y := four (read64 x i) (read64 x (i+8)) (read64 x (i+16)) (read64 x (i+24))
  obtain ⟨a,b,c,d⟩ := fourWords _ _ _ _ (bounded x i 8) (bounded x (i+8) 8)
    (bounded x (i+16) 8) (bounded x (i+24) 8)
  have ok : DeployTapeNative.quad y x 0 i = true := by
    simp only [DeployTapeNative.quad,DeployTapeNative.ccmp_iff,decide_eq_true_eq,
      Nat.zero_add,y,a,b,c,d,and_self]
  exact (DeployTapeNative.quad_iff y x 0 i).mp ok

/-- Interpret the owned Rust fields. The 120-byte balances have scope,
incarnation, definition and account at +0, +16, +48 and +64. -/
def ownedKey (s : Storage) (a : Nat) (x : Image) (i : Nat) : Key :=
  ⟨s.account (a+(i+64)),definition s (a+(i+48)),scope (read64 x i) (read64 x (i+8))⟩

def values (s : Storage) (a i : Nat) : Values :=
  ⟨s.quantity (a+i),s.quantity (a+(i+40)),s.quantity (a+(i+80)),
    s.quantity (a+(i+120)),s.quantity (a+(i+160))⟩

def original (s : Storage) (a : Nat) : Op :=
  let x := source s a
  let tag := read64 x 0
  if tag < 2 then
    .transfer (DeployTapeLoop.hash x 16) (ownedKey s a x 0)
      (DeployTapeLoop.hash x 136) (ownedKey s a x 120) (values s a 240)
  else if tag = 2 then
    .mint (DeployTapeLoop.hash x 24) (ownedKey s a x 8) (values s a 128)
  else if tag = 3 then
    .burn (DeployTapeLoop.hash x 24) (ownedKey s a x 8) (values s a 128)
  else .retire ⟨definition s (a+40),DeployTapeLoop.hash x 8⟩

def memory (s : Storage) : Memory := ⟨s.bytes,fun a => some (original s a)⟩

inductive Arm where
  | transfer | mint | burn | retire
  deriving Repr, DecidableEq

/-- SUBS and CSEL form a saturating subtraction. The subsequent SUB
wraps in a machine word. B.HS and CBNZ select the two alternate blocks. -/
def dispatch (tag : Nat) : Arm :=
  let x9 := if tag < 1 then 0 else tag-1
  let x10 := (x9 + 2^64 - 1) % 2^64
  if 2 ≤ x10 then (if x9 ≠ 0 then .retire else .transfer)
  else if tag = 2 then .mint else .burn

theorem paths (tag : Nat) (valid : tag ≤ 4) :
    dispatch tag = if tag < 2 then .transfer else if tag = 2 then .mint
                   else if tag = 3 then .burn else .retire := by
  have h : tag = 0 ∨ tag = 1 ∨ tag = 2 ∨ tag = 3 ∨ tag = 4 := by omega
  rcases h with rfl|rfl|rfl|rfl|rfl <;> decide

inductive Slot where
  | copy (offset : Nat)
  | ptr (offset : Nat)
  | lit (value : Nat)
  deriving Repr, DecidableEq

/-- One item per active 64-bit argument slot, starting at SP + 192.
For supply changes the last two interior pointers use ADD.2D. -/
def supply (tag : Nat) : List Slot :=
  [.lit tag,.copy 8,.copy 16,.ptr 56,.copy 24,.copy 32,.copy 40,.copy 48,
   .ptr 72,.ptr 128,.ptr 168,.ptr 208,.ptr 248,.ptr 288]

def slots : Arm → List Slot
  | .transfer =>
    [.copy 0,.copy 8,.ptr 48,.copy 16,.copy 24,.copy 32,.copy 40,.ptr 64,
     .copy 120,.copy 128,.ptr 168,.copy 136,.copy 144,.copy 152,.copy 160,.ptr 184,
     .ptr 240,.ptr 280,.ptr 320,.ptr 360,.ptr 400]
  | .mint => supply 2
  | .burn => supply 3
  | .retire => [.lit 4,.ptr 40,.copy 8,.copy 16,.copy 24,.copy 32]

def decodeWord (x : Image) (p : Nat → Nat) : Slot → Nat
  | .copy off => read64 x off
  | .ptr off => p off
  | .lit k => k

def assemble (x : Image) (p : Nat → Nat) (arm : Arm) (off : Nat) : Nat :=
  decodeWord x p ((slots arm)[off/8]?.getD (.lit 0))

def raw (x : Image) (a : Nat) (arm : Arm) :=
  assemble x (fun i => (a+i)%2^64) arm

def absolute (x : Image) (a : Nat) (arm : Arm) :=
  assemble x (fun i => a+i) arm

theorem extent (arm : Arm) :
    (slots arm).length * 8 ≤ 168 ∧ (slots arm).all (fun s =>
      match s with
      | .ptr off => decide (off ≤ 400)
      | .copy off => decide (off + 8 ≤ 440)
      | .lit k => decide (k ≤ 4)) = true := by
  cases arm <;> decide

theorem nowrap (x : Image) (a : Nat) (arm : Arm) (fit : a+512 ≤ 2^64) :
    raw x a arm = absolute x a arm := by
  funext i
  unfold raw absolute assemble
  cases h : (slots arm)[i/8]? with
  | none => rfl
  | some piece =>
    have mem := List.mem_of_getElem? h
    have good := List.all_eq_true.mp (extent arm).2 piece mem
    cases piece with
    | copy => rfl
    | lit => rfl
    | ptr off =>
      have hi : off ≤ 400 := of_decide_eq_true good
      exact Nat.mod_eq_of_lt (by omega : a+off < 2^64)

def keyRef (s : Storage) (w : Nat → Nat) (i : Nat) : Key :=
  ⟨s.account (w (i+56)),definition s (w (i+16)),scope (w i) (w (i+8))⟩

def valuesRef (s : Storage) (w : Nat → Nat) (i : Nat) : Values :=
  ⟨s.quantity (w i),s.quantity (w (i+8)),s.quantity (w (i+16)),
    s.quantity (w (i+24)),s.quantity (w (i+32))⟩

def fromRef (s : Storage) (w : Nat → Nat) : Op :=
  if w 0 < 2 then
    .transfer (token w 24) (keyRef s w 0) (token w 88) (keyRef s w 64) (valuesRef s w 128)
  else if w 0 = 2 then .mint (token w 32) (keyRef s w 8) (valuesRef s w 72)
  else if w 0 = 3 then .burn (token w 32) (keyRef s w 8) (valuesRef s w 72)
  else .retire ⟨definition s (w 8),token w 16⟩

theorem transfer (s : Storage) (x : Image) (a : Nat) (small : read64 x 0 < 2) :
    fromRef s (absolute x a .transfer) =
      .transfer (DeployTapeLoop.hash x 16) (ownedKey s a x 0)
        (DeployTapeLoop.hash x 136) (ownedKey s a x 120) (values s a 240) := by
  unfold fromRef
  simp only [show absolute x a .transfer 0 < 2 from small,↓reduceIte]
  rw [← tokenBytes,← tokenBytes]
  rfl

theorem minted (s : Storage) (x : Image) (a : Nat) :
    fromRef s (absolute x a .mint) =
      .mint (DeployTapeLoop.hash x 24) (ownedKey s a x 8) (values s a 128) := by
  rw [← tokenBytes]
  rfl

theorem burned (s : Storage) (x : Image) (a : Nat) :
    fromRef s (absolute x a .burn) =
      .burn (DeployTapeLoop.hash x 24) (ownedKey s a x 8) (values s a 128) := by
  rw [← tokenBytes]
  rfl

theorem retired (s : Storage) (x : Image) (a : Nat) :
    fromRef s (absolute x a .retire) =
      .retire ⟨definition s (a+40),DeployTapeLoop.hash x 8⟩ := by
  rw [← tokenBytes]
  rfl

def newOp (s : Storage) (a : Nat) : Op :=
  let x := source s a
  fromRef s (raw x a (dispatch (read64 x 0)))

def build (s : Storage) (a : Nat) (kind : Op) : Effect :=
  let x := source s a
  ⟨(read x 504 4).toUInt32,DeployTapeLoop.hash x 440,DeployTapeLoop.hash x 472,kind⟩

def projected (s : Storage) (a : Nat) : Effect := build s a (newOp s a)

theorem operation (s : Storage) (a : Nat)
    (valid : read64 (source s a) 0 ≤ 4) (fits : a+512 ≤ 2^64) :
    newOp s a = original s a := by
  simp only [newOp,original,nowrap _ _ _ fits,paths _ valid]
  split
  · apply transfer
    assumption
  · split
    · apply minted
    · split
      · apply burned
      · apply retired

theorem correspondence (s : Storage) (a : Nat)
    (valid : read64 (view (memory s) a) 0 ≤ 4) (fits : a+512 ≤ 2^64) :
    borrow (memory s) a = some (projected s a) := by
  change some (build s a (original s a)) = some (build s a (newOp s a))
  rw [operation s a valid fits]

/-- Project every active operation from its actual slot, including a
possibly empty array. The heap holds account and quantity observations
only, with no separate input operation for each row. -/
def rows (s : Storage) (base n : Nat) : List Effect :=
  (List.range n).map fun i => projected s (base+512*i)

theorem projectedRows (s : Storage) (base n : Nat) (j : EffectJournal.Journal)
    (valid : ∀ i, i < n → read64 (source s (base+512*i)) 0 ≤ 4)
    (fits : base + 512*n ≤ 2^64) :
    scan (memory s) base n 0 j = EffectJournal.scan EffectWire.frame j (rows s base n) := by
  have hlen : (rows s base n).length = n := by simp [rows]
  apply Eq.trans (b := scan (memory s) base (rows s base n).length 0 j)
  · rw [hlen]
  apply DeployTapeLoop.scanned
  intro i e hit
  have hi := (List.getElem?_eq_some_iff.mp hit).1
  rw [hlen] at hi
  simp only [rows,List.getElem?_map,List.getElem?_range hi,Option.map_some,
    Option.some.injEq] at hit
  rw [Nat.zero_add,Nat.mod_eq_of_lt (by omega)]
  rw [← hit]
  exact correspondence s _ (valid i hi) (by omega)

#print axioms bounded
#print axioms fourWords
#print axioms tokenBytes
#print axioms paths
#print axioms extent
#print axioms nowrap
#print axioms transfer
#print axioms minted
#print axioms burned
#print axioms retired
#print axioms operation
#print axioms correspondence
#print axioms projectedRows
end Fastpq.Security.DeployTapePayload
