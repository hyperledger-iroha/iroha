import FastpqDispatchGuards

/-! Ordinary Network execution borrows the original External entry from
the authenticated block. The prepared signed-owner ordinal, Network
index and instruction ordinal are distinct. Only the Network index goes
into current_entrypoint_index. We follow the shared-reference path of
same_entrypoint, where neither structural comparison runs.

This is a projection of successful validation, journal setup, binding
and normal return from the hash providers. The admission verdicts and
intervening writes are explicit. TODO: derive these verdicts, the Rust
address model, layout and framing from execution of the loaded node. -/

-- Rust: crates/iroha_core/src/tx.rs::pub(crate) struct AdmittedEntrypoint
-- Rust: crates/iroha_core/src/state/output_network.rs::fn freeze_network_sources(
-- Rust: crates/iroha_core/src/state/output_network.rs::pub(super) fn execute_network_source(
-- Rust: crates/iroha_core/src/state/output_network.rs::pub(super) fn execute_network_attempt_with_amx<
-- Rust: crates/iroha_core/src/state/output_network.rs::fn bind_source(
-- Rust: crates/iroha_core/src/executor.rs::fn execute_transaction_body(
namespace Fastpq.Security.DispatchNetwork
open AuthenticatedExecution (Evidence)
open DispatchOrigin (Context Current Matches digest)
open DispatchProvenance (context)
open DispatchCopy (Bytes word store readLE same_read word_store word_store_other)
open DispatchScope (State)
open DispatchJournal (Valid Represents journal)
open DispatchCompare (Rep)
open SourceAdmission (Hash)
set_option maxRecDepth 8192
set_option maxHeartbeats 700000

/-- The immutable block is the owner. A live reference is an index
into this same block, so two equal references denote the same slot.
An unsuccessful or already consumed admission has no live reference. -/
abbrev Pending := Nat → Option Nat

def freeze (b : BlockReader.Block) (verdict : Nat → Bool) : Pending :=
  fun i => if verdict i then b.slots[i]?.map (fun _ => i) else none

def take (f : Pending) (i : Nat) : Pending := fun j => if j = i then none else f j

def consume (f : Pending) (earlier : List Nat) : Pending :=
  earlier.foldl take f

theorem pending (f : Pending) (earlier : List Nat) (i : Nat) :
    consume f earlier i = if i ∈ earlier then none else f i := by
  induction earlier generalizing f with
  | nil => simp [consume]
  | cons j xs ih =>
    change consume (take f j) xs i = _
    rw [ih]
    by_cases already : i ∈ xs <;> simp [already,take]

/-- Admission and execution read the same Network position. The
successful shared-borrow branch checks both input_at and the admitted
owner. This partial projection stops at distinct references, which
Rust can still compare structurally. -/
structure Borrow where
  ptr : UInt64
  wire : NoritoProof.Bytes
  envelope : SignedWire.Envelope
  lane : UInt32
  space : UInt64
  index : UInt64

def attempt (b : BlockReader.Block) (f : Pending) (index : UInt32) : Option Borrow := do
  let i := index.toNat
  let input ← b.slots[i]?
  let admitted ← f i
  guard (admitted == i)
  let .external ptr wire := input.input | none
  let envelope ← SignedWire.decode wire
  return ⟨ptr,wire,envelope,input.lane,input.dataSpace,index.toUInt64⟩

theorem once (b : BlockReader.Block) (f : Pending) (index : UInt32) :
    attempt b (take f index.toNat) index = none := by
  simp [attempt,take]

def Borrow.entry (x : Borrow) (env : TransactionAuth.Environment) : Hash :=
  TransactionAuth.hash env (TransactionAuth.external x.envelope.payload)

/-- The Network input and the fee owner agree on the exact signed
transaction, even when the number of signed inputs preceding it is
different from its Network index. No injectivity of a digest is used. -/
def Located (c : BlockReader.Context) (raw : NoritoProof.Bytes) (d : Evidence) : Prop :=
  let index := d.origin.leaf.entryIndex
  let i := index.toNat
  ∃ b x inc, c.material d.block.hash = some b ∧
    b.slots[i]? = some ⟨.external x.ptr raw,x.lane,x.space⟩ ∧
    b.owners[BlockReader.ordinal b i]? = some (some x.ptr) ∧
    b.gates[BlockReader.ordinal b i]? = some (x.ptr,some (40 + (raw.length-1))) ∧
    b.lanes.lookup x.lane = some (some inc) ∧
    x.index = index.toUInt64 ∧ x.wire = raw ∧ SignedWire.decode raw = some x.envelope ∧
    d.tx.payloadBytes = x.envelope.payload ∧ d.tx.signature = x.envelope.signature ∧
    d.tx.witness = .ed25519 x.envelope.key ∧ d.tx.payload.instructions = [.transfer d.action] ∧
    x.entry d.env = digest d ∧
    d.origin.tape.entry = ⟨x.entry d.env,.executionCall,some (x.lane,inc),x.space⟩ ∧
    ∀ verdict earlier, verdict i = true → i ∉ earlier →
      attempt b (consume (freeze b verdict) earlier) index = some x

theorem located {c : PaymentInput.Context} {raw d}
    (pos : BlockReader.Position c.origin raw d)
    (auth : PaymentInput.Authenticated c raw d) : Located c.origin raw d := by
  obtain ⟨b,ptr,lane,inc,space,src,slot,route,inventory,_,gate,owner,_⟩ := pos
  obtain ⟨e,decoded,payload,sig,witness,_,_,_,single,_⟩ := auth
  let index := d.origin.leaf.entryIndex
  let x : Borrow := ⟨ptr,raw,e,lane,space,index.toUInt64⟩
  have key : x.entry d.env = digest d := by unfold digest; rw [payload]; rfl
  refine ⟨b,x,inc,src,slot,owner,gate,route,rfl,rfl,decoded,payload,sig,witness,single,key,?_,?_⟩
  · rw [key]; exact inventory
  · intro verdict earlier ok fresh
    simp [attempt,pending,fresh,freeze,ok,slot,decoded,x,index,guard]

theorem admitted {c raw stmt d} (ok : PaymentInput.admit c raw stmt = some d) :
    Located c.origin raw d ∧ PaymentInput.extract raw = some d.tx := by
  obtain ⟨readWire,auth⟩ := (PaymentInput.exact_gate ..).mp ok
  exact ⟨located (BlockReader.position auth) (PaymentInput.authenticated ok),
    (PaymentInput.recovered readWire).1⟩

def bindingPC : Nat := 0x911c3c4
def binding : List Nat :=
  [0xd10783ff,0xa91c6ffc,0xa91d7bfd,0x910743fd,0xf90013e8,0xf9002fe0,0xf90023e1,
   0xf90017e2,0xf9003be3,0xb90067e4,0x94000000,0xf94017e2,0xf94023e0,0xf9402fe8,
   0x52800029,0xf90037e9,0xf900a109,0xf900a502,0x9102bbe8,0x94000000,0xf9402fe0,
   0x3ccae3e0,0x910237e1,0x3c801020,0x3ccbe3e0,0x3c811020,0x52800028,0xb9003fe8,
   0x390237e8,0x5284d6a8,0x8b080000,0x52800428,0xaa0803e2,0xf9002be2,0x94000000,
   0xf94023e0,0xd10307a8,0xf9001be8,0x94000000,0xf9401be0,0xd10387a8,0x94000000,
   0xb9403fe8,0xf9402be2,0xf9402fe0,0x3cd1f3a0,0x91033be1,0x3c801020,0x3cd2f3a0,
   0x3c811020,0x39033be8,0x5284d288,0x8b080000,0x94000000,0xf94023e0,0x94000000,
   0xd10287a8,0xf90027e8,0x94000000,0xf94027e1,0xf9402be2,0xf9402fe0,0x5284dac8,
   0x8b080000,0x94000000]

def sourcePC : Nat := 0x911c5ac
def source : List Nat :=
  [0xd100c3ff,0xa9027bfd,0x910083fd,0xf90007e0,0xf9400008,0xd2f00009,0x8b090108,
   0x52800049,0xf1000d0a,0x9a899108,0xf9000be8,0xb4000168,0x14000001,0xf9400be8,
   0xf1000508,0x54000160,0x14000001,0xf9400be8,0xf1000908,0x54000120,0x14000001,
   0x14000005,0xf94007e8,0x91002108,0xf81f83a8,0x14000007,0xf81f83bf,0x14000005,
   0xf94007e0,0x94000000,0xf81f83a0,0x14000001,0xf85f83a0,0xa9427bfd,0x9100c3ff,
   0xd65f03c0]

def ordinaryPC : Nat := 0x869dddc
def ordinary : List Nat :=
  [0x914007e8,0x3942dd08,0x370000e8,0x14000001,0xf94633e0,0x91400be8,0x9107c108,
   0x94000000,0x1400000f]

def convertPC : Nat := 0x869de38
def convert : List Nat :=
  [0x14000001,0x3dc87fe0,0x91400be0,0x91114000,0x3d8917e0,0x3dc883e0,0x3d891be0,
   0x91400be8,0x9110c108,0x94000000,0x14000033]

def rewriteCallPC : Nat := 0x869df2c
def rewriteCall : List Nat :=
  [0xf94627e8,0xf94617ea,0x91400be1,0x91103c21,0x3dc90fe0,0x3c801020,0x3dc913e0,
   0x3c811020,0x52800029,0x392c1d49,0x5284d289,0x8b090100,0x52800428,0xaa0803e2,
   0x94000000,0x914007e8,0x3942dd08,0x370000e8,0x14000001,0xf94633e0,0x91400be8,
   0x9111c108,0x94000000,0x1400000b]

def rewriteTxPC : Nat := 0x869dfb4
def rewriteTx : List Nat :=
  [0x14000001,0xf94627e8,0xf94617ea,0x3dc91fe0,0x3d8943e0,0x3dc923e0,0x3d8947e0,
   0x91400be1,0x91137c21,0x3dc943e0,0x3c801020,0x3dc947e0,0x3c811020,0x52800029,
   0x392f5d49,0x5284dac9,0x8b090100,0x52800428,0xaa0803e2,0x94000000]

private def imm (w : Nat) := w / 1024 % 4096
private def mov (w : Nat) := w / 32 % 65536
private def branch (pc w : Nat) := pc + (w % 2^26)*4

/-- The ordinary, non-generic route reaches both writes. The three
memcpy calls in bind_source reuse the same 33-byte count. The executor
rematerializes the count twice. The selected offsets belong to the
development Core member, whose layout differs from the test image. -/
def Layout : Prop :=
  binding[16]! = 0xf900a109 ∧ binding[17]! = 0xf900a502 ∧
  imm binding[16]! * 8 = 320 ∧ imm binding[17]! * 8 = 328 ∧
  mov binding[14]! = 1 ∧ mov binding[26]! = 1 ∧
  mov binding[29]! = 9909 ∧ mov binding[51]! = 9876 ∧ mov binding[62]! = 9942 ∧
  mov binding[31]! = 33 ∧ imm binding[33]! = imm binding[43]! ∧
  imm binding[33]! = imm binding[60]! ∧
  source[11]! = 0xb4000168 ∧ imm source[23]! = 8 ∧
  branch (ordinaryPC+32) ordinary[8]! = convertPC ∧
  branch (convertPC+40) convert[10]! = rewriteCallPC ∧
  branch (rewriteCallPC+92) rewriteCall[23]! = rewriteTxPC ∧
  mov rewriteCall[10]! = 9876 ∧ mov rewriteTx[15]! = 9942 ∧
  mov rewriteCall[8]! = 1 ∧ mov rewriteTx[13]! = 1 ∧
  mov rewriteCall[12]! = 33 ∧ mov rewriteTx[17]! = 33

theorem layout : Layout := by unfold Layout; decide +kernel

/-- Signed source points eight bytes past the External tag. In this
layout External is the niche value 2^63. Model the wrapped add and
the unsigned CSEL preceding CBZ at word 11. -/
def signedSource (base tag : Nat) : Option Nat :=
  let w := (tag+2^63)%2^64
  let selected := if w ≤ 3 then w else mov source[7]!
  if selected = 0 then some (base+imm source[23]!) else none

theorem source_iff (base tag : Nat) (wordTag : tag < 2^64) :
    signedSource base tag = some (base+8) ↔ tag = 2^63 := by
  unfold signedSource
  rw [show mov source[7]! = 2 by decide, show imm source[23]! = 8 by decide]
  dsimp only
  split <;> split <;> simp_all <;> omega

/-- Postcondition of a 33-byte memcpy from the private frame. A tag
byte precedes the two consecutive Q stores. The source may alias none
of the public state. The 33-byte copy reads no padding. -/
private def moveSome (m : Bytes) (p : Nat) (h : Hash) : Bytes :=
  let s := DispatchDigest.pack (DispatchDigest.result (fun _ => 0) 33 h) 0 33
  fun a => if p ≤ a ∧ a < p+33 then s (a-p) else m a

private theorem moved (m : Bytes) (p : Nat) (h : Hash) :
    Rep (moveSome m p h) p (some h) := by
  have r := DispatchDigest.packed (DispatchDigest.result (fun _ => 0) 33 h) 0 33 (by omega)
  rw [DispatchDigest.written] at r
  refine ⟨?_,Eq.trans ?_ r.2⟩
  · simpa [moveSome] using r.1
  apply Vector.ext
  intro i bound
  simp only [DispatchCompare.read,Vector.getElem_ofFn,moveSome]
  split
  · rw [show p+1+i-p = 0+1+i by omega]
  · omega

private theorem outside {m : Bytes} {p a : Nat} {h : Hash}
    (ne : a < p ∨ p+33 ≤ a) : moveSome m p h a = m a := by
  unfold moveSome
  split
  · omega
  · rfl

private theorem sameHash {m n : Bytes} {p : Nat} {h : Hash}
    (same : ∀ a, p ≤ a → a < p+33 → n a = m a)
    (rep : Rep m p (some h)) : Rep n p (some h) := by
  refine ⟨(same _ (by omega) (by omega)).trans rep.1,Eq.trans ?_ rep.2⟩
  apply Vector.ext
  intro i bound
  simp only [DispatchCompare.read,Vector.getElem_ofFn]
  exact same _ (by omega) (by omega)

private theorem kept {m : Bytes} {p q : Nat} {h k : Hash}
    (apart : q+33 ≤ p ∨ p+33 ≤ q) (rep : Rep m p (some h)) :
    Rep (moveSome m q k) p (some h) :=
  sameHash (fun _ _ _ => outside (by omega)) rep

private theorem wordKept {m : Bytes} {p q : Nat} {h : Hash}
    (apart : p+8 ≤ q ∨ q+33 ≤ p) :
    word (moveSome m q h) p = word m p :=
  same_read _ _ _ _ _ (fun _ _ => outside (by omega))

/-- The member's two STR instructions and three calls to memcpy.
The hash providers on External all use the same payload. -/
def bindSource (m : Bytes) (p : Nat) (index : UInt64) (entry : Hash) : Bytes :=
  let m := store m (p+imm binding[16]!*8) (mov binding[14]!)
  let m := store m (p+imm binding[17]!*8) index.toNat
  let m := moveSome m (p+mov binding[29]!) entry
  let m := moveSome m (p+mov binding[51]!) entry
  moveSome m (p+mov binding[62]!) entry

def executeBody (m : Bytes) (p : Nat) (entry : Hash) : Bytes :=
  let m := moveSome m (p+mov rewriteCall[10]!) entry
  moveSome m (p+mov rewriteTx[15]!) entry

def current (d : Evidence) : Context :=
  ⟨none,none,false,some (digest d),some (digest d),some (digest d),
    some d.origin.leaf.entryIndex.toUInt64⟩

/-- A byte-level condition on just the modified fields. Other writes
may change any remaining state, including route and fee fields. -/
def Preserves (m n : Bytes) (p : Nat) : Prop :=
  ∀ a, (p+320 ≤ a ∧ a < p+336) ∨ (p+9876 ≤ a ∧ a < p+9975) → n a = m a

structure Stored (m : Bytes) (p : Nat) (index : UInt64) (h : Hash) : Prop where
  tag : word m (p+320) = 1
  value : word m (p+328) = index.toNat
  network : Rep m (p+9909) (some h)
  call : Rep m (p+9876) (some h)
  tx : Rep m (p+9942) (some h)

theorem bound (m : Bytes) (p : Nat) (index : UInt64) (h : Hash) :
    Stored (bindSource m p index h) p index h := by
  let m₀ := store (store m (p+320) 1) (p+328) index.toNat
  change Stored (moveSome (moveSome (moveSome m₀ (p+9909) h) (p+9876) h) (p+9942) h)
    p index h
  refine ⟨?_,?_,kept (by omega) (kept (by omega) (moved _ _ _)),
    kept (by omega) (moved _ _ _),moved _ _ _⟩
  · rw [wordKept (by omega), wordKept (by omega), wordKept (by omega)]
    unfold m₀
    rw [word_store_other _ _ _ _ (by omega), word_store]
  · rw [wordKept (by omega), wordKept (by omega), wordKept (by omega)]
    exact (word_store ..).trans (Nat.mod_eq_of_lt index.toNat_lt)

variable {m n : Bytes} {p : Nat} {index : UInt64} {h : Hash}

theorem preserved (s : Stored m p index h) (same : Preserves m n p) :
    Stored n p index h := by
  refine ⟨Eq.trans ?_ s.tag,Eq.trans ?_ s.value,
    sameHash (fun _ _ _ => same _ (by omega)) s.network,
    sameHash (fun _ _ _ => same _ (by omega)) s.call,
    sameHash (fun _ _ _ => same _ (by omega)) s.tx⟩ <;>
    apply same_read <;> intro i limit <;> apply same <;> omega

theorem rewritten (s : Stored m p index h) : Stored (executeBody m p h) p index h := by
  change Stored (moveSome (moveSome m (p+9876) h) (p+9942) h) p index h
  refine ⟨?_,?_,kept (by omega) (kept (by omega) s.network),
    kept (by omega) (moved _ _ _),moved _ _ _⟩
  · rw [wordKept (by omega),wordKept (by omega),s.tag]
  · rw [wordKept (by omega),wordKept (by omega),s.value]

/-- Bind the actual selected envelope, then rehash the signed transaction
read through ExecutionFeeInput. Both state transitions preserve the
prepared index value as well as its presence bit. -/
theorem writer {d : Evidence} {x : Borrow}
    (idx : x.index = d.origin.leaf.entryIndex.toUInt64)
    (bytes : d.tx.payloadBytes = x.envelope.payload)
    (first : Preserves (bindSource m p x.index (x.entry d.env)) n p) :
    Stored (executeBody n p (digest d)) p d.origin.leaf.entryIndex.toUInt64 (digest d) := by
  have key : x.entry d.env = digest d := by unfold digest; rw [bytes]; rfl
  rw [idx,key] at first
  exact rewritten (preserved (bound ..) first)

variable {σ : Type} {s : State σ} {d : Evidence}

/-- The successful, enabled lifecycle arm and the pre-callback state
provide the remaining journal and depth facts. The two frame hypotheses
cover the intervals after binding and after the executor hash refresh. -/
structure Frame (d : Evidence) (s : State σ) (m : Bytes) (p : Nat) : Prop where
  room : p+9975 ≤ 2^64
  valid : Valid m p
  journalRep : Represents m (journal m p) s
  sealRep : journal m p + 602 ≤ 2^64 ∧ DispatchOptions.Seal m (journal m p+601) s.sealed
  enabled : s.journal.isSome = true ∨ s.sealed.isSome = true
  idle : readLE m (p+9788) 2 = 0
  stores : ∃ before during,
    Preserves (bindSource before p d.origin.leaf.entryIndex.toUInt64 (digest d)) during p ∧
    Preserves (executeBody during p (digest d)) m p

theorem fields (f : Frame d s m p) :
    DispatchDigest.Fields m p (current d) ∧ DispatchFlags.Fields m p s (current d) ∧
    Current (context s (current d)) d ∧ word m (p+328) = d.origin.leaf.entryIndex.toNat := by
  obtain ⟨before,during,prior,last⟩ := f.stores
  have ok := preserved (rewritten (preserved (bound ..) prior)) last
  have room := f.room
  refine ⟨⟨room,ok.network,ok.call,ok.tx⟩,⟨f.valid,f.journalRep,f.sealRep,
    ⟨by omega,0,f.idle,rfl⟩,ok.tag⟩,⟨?_,rfl,rfl,rfl,rfl,by simp [context,current]⟩,?_⟩
  · simp [context,Context.enabled,DispatchScope.State.origin,f.enabled]
  · simpa using ok.value

theorem direct (f : Frame d s m p) {o : DispatchScope.Origin}
    (selected : o = .directNetworkInstruction 0 ↔ Current (context s (current d)) d) :
    o = .directNetworkInstruction 0 := selected.mpr (fields f).2.2.1

#print axioms pending
#print axioms once
#print axioms located
#print axioms admitted
#print axioms layout
#print axioms source_iff
#print axioms bound
#print axioms preserved
#print axioms rewritten
#print axioms writer
#print axioms fields
#print axioms direct
end Fastpq.Security.DispatchNetwork
