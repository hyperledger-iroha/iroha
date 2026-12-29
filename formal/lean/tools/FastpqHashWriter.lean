import Fastpq.Security.TransactionAuth

/-! Unkeyed BLAKE2b-256 byte scheduling for Hash, HashWriter and HashOf.
The core supplies the output-size-specific initial state, compression and
left truncation of the little-endian state. The proof is uniform in those
functions. The bounded-count results concern successful calls with fewer
than 2^64 bytes, for which Rust's u64 counter cannot overflow.

Cargo.lock pins digest 0.11.3, block-buffer 0.12.1 (src/lib.rs,
digest_blocks and pad_with_zeros, src/sealed.rs, Lazy::split_blocks) and
blake2 0.11.0 (src/macros.rs, update_blocks and finalize_variable_core). -/

-- Rust: crates/iroha_crypto/src/hash.rs::pub fn new(bytes: impl AsRef<[u8]>)
-- Rust: crates/iroha_crypto/src/hash.rs::pub fn new_from_chunks(
-- Rust: crates/iroha_crypto/src/hash.rs::pub fn new_from_writer(
-- Rust: crates/iroha_crypto/src/hash.rs::impl std::io::Write for HashWriter {
-- Rust: crates/iroha_crypto/src/hash.rs::impl HashWriter {
-- Rust: crates/iroha_crypto/src/hash.rs::fn finalize_blake2b(
-- Rust: crates/iroha_crypto/src/hash.rs::pub fn prehashed(mut hash:
-- Rust: crates/iroha_crypto/src/hash.rs::pub fn try_new(value: &T)
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn signed_message_hash<
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn compute_entrypoint_hash(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::impl norito::core::SerializePayload for ExternalEntrypointRef<

namespace Fastpq.Security.HashWriter
open NoritoProof (Bytes digits)
open SourceAdmission (Hash)
open TransactionAuth (Environment Signed external)
set_option maxRecDepth 8192
set_option maxHeartbeats 1200000

/-- Each call consumes 128 bytes. The counter includes the current
unpadded input. The final flag selects f0 = !0, with f1 = 0 throughout. -/
structure Core (α : Type) where
  initial : α
  compress : α → Bytes → UInt64 → Bool → α
  output : α → Hash

structure State (α : Type) where
  chain : α
  count : Nat
  pending : Bytes

variable {α : Type} (c : Core α)

def initial : State α := ⟨c.initial,0,[]⟩

def pad (b : Bytes) : Bytes := b ++ List.replicate (128 - b.length) 0

theorem pad_size {b : Bytes} (fit : b.length ≤ 128) : (pad b).length = 128 := by
  simp only [pad,List.length_append,List.length_replicate]
  omega

/-- One-shot specification. The last block is always final, even for the
empty message and when its size is exactly 128. -/
def whole (h : α) (t : Nat) (b : Bytes) : α :=
  if _ : 128 < b.length then
    whole (c.compress h (b.take 128) (t+128).toUInt64 false) (t+128) (b.drop 128)
  else c.compress h (pad b) (t+b.length).toUInt64 true
termination_by b.length
decreasing_by simp only [List.length_drop]; omega

def oneShot (bytes : Bytes) : Hash := c.output (whole c c.initial 0 bytes)

def mark (h : Hash) : Hash := h.set 31 (h[31] ||| 1)

def new (bytes : Bytes) : Hash := mark (oneShot c bytes)

/-- The split used by Lazy leaves the last full block in the buffer on
exact multiples. Fold update_blocks over the preceding blocks in order. -/
def drain (h : α) (t : Nat) (b : Bytes) : State α :=
  if _ : 128 < b.length then
    drain (c.compress h (b.take 128) (t+128).toUInt64 false) (t+128) (b.drop 128)
  else ⟨h,t,b⟩
termination_by b.length
decreasing_by simp only [List.length_drop]; omega

/-- The fast copy path tests remaining space before adding lengths.
An existing partial or full block is completed first when the new input
exceeds that space. An empty buffer permits a direct block split. -/
def update (s : State α) (b : Bytes) : State α :=
  let rem := 128 - s.pending.length
  if b.length ≤ rem then { s with pending := s.pending ++ b }
  else if s.pending.length = 0 then drain c s.chain s.count b
  else
    let block := s.pending ++ b.take rem
    let h := c.compress s.chain block (s.count+128).toUInt64 false
    drain c h (s.count+128) (b.drop rem)

def write (s : State α) (b : Bytes) : State α × Nat := (update c s b,b.length)

def flush (s : State α) := s

def feed (chunks : List Bytes) : State α :=
  chunks.foldl (fun s b => (write c s b).1) (initial c)

def finish (s : State α) : α :=
  c.compress s.chain (pad s.pending) (s.count+s.pending.length).toUInt64 true

def rawChunks (chunks : List Bytes) : Hash := c.output (finish c (feed c chunks))

def newFromChunks (chunks : List Bytes) : Hash := mark (rawChunks c chunks)

/-- Only the callback decides whether the stream was completed. -/
def newFromWriter {ε : Type} (chunks : List Bytes) (result : Except ε Unit) : Except ε Hash :=
  match result with
  | .ok () => .ok (newFromChunks c chunks)
  | .error err => .error err

theorem update_eq (s : State α) (b : Bytes) (fit : s.pending.length ≤ 128) :
    update c s b = drain c s.chain s.count (s.pending ++ b) := by
  unfold update
  dsimp only
  split
  · next small =>
    rw [drain]
    split
    · next h => rw [List.length_append] at h; omega
    · rfl
  · next large =>
    split
    · next empty => rw [List.length_eq_zero_iff.mp empty,List.nil_append]
    · have more : 128 < (s.pending ++ b).length := by rw [List.length_append]; omega
      rw [drain.eq_def c _ _ (s.pending ++ b)]
      simp only [more,↓reduceDIte,List.take_append,List.take_of_length_le fit,List.drop_append,
        List.drop_eq_nil_of_le fit,List.nil_append]

theorem drained (h : α) (t : Nat) (b : Bytes) :
    let s := drain c h t b
    s.pending.length ≤ 128 ∧ s.count + s.pending.length = t + b.length ∧
    (s.pending = [] ↔ b = []) ∧
    ∃ k, s.count = t + 128*k ∧ s.pending = b.drop (128*k) := by
  dsimp only
  rw [drain]
  split
  · next large =>
    obtain ⟨fit,total,empty,k,blocks,tail⟩ := drained
      (c.compress h (b.take 128) (t+128).toUInt64 false) (t+128) (b.drop 128)
    refine ⟨fit,?_,?_,k+1,by omega,?_⟩
    · rw [List.length_drop] at total
      omega
    · rw [empty,← List.length_eq_zero_iff,← List.length_eq_zero_iff,List.length_drop]
      omega
    · rw [tail,List.drop_drop,show 128 + 128*k = 128*(k+1) by omega]
  · exact ⟨by dsimp; omega,rfl,Iff.rfl,0,by simp⟩
termination_by b.length
decreasing_by simp only [List.length_drop]; omega

theorem drain_append (h : α) (t : Nat) (a b : Bytes) :
    update c (drain c h t a) b = drain c h t (a ++ b) := by
  rw [drain.eq_def c h t a]
  split
  · next large =>
    have more : 128 < (a ++ b).length := by rw [List.length_append]; omega
    rw [drain.eq_def c h t (a ++ b)]
    simp only [more,↓reduceDIte,List.take_append_of_le_length (Nat.le_of_lt large),
      List.drop_append_of_le_length (Nat.le_of_lt large)]
    exact drain_append _ _ (a.drop 128) b
  · exact update_eq c _ _ (by dsimp; omega)
termination_by a.length
decreasing_by simp only [List.length_drop]; omega

theorem fold_chunks (chunks : List Bytes) (prior : Bytes) :
    chunks.foldl (fun s b => (write c s b).1) (drain c c.initial 0 prior) =
    drain c c.initial 0 (prior ++ chunks.flatten) := by
  induction chunks generalizing prior with
  | nil => simp
  | cons b bs ih =>
    simp only [write] at ih
    simp only [List.foldl_cons,write,drain_append,ih,List.flatten_cons,List.append_assoc]

theorem feed_eq (chunks : List Bytes) :
    feed c chunks = drain c c.initial 0 chunks.flatten := by
  have empty : drain c c.initial 0 [] = initial c := by rw [drain]; rfl
  simpa only [empty,List.nil_append,feed] using fold_chunks c chunks []

theorem write_full (s : State α) (b : Bytes) :
    (write c s b).2 = b.length ∧ flush (write c s b).1 = update c s b := ⟨rfl,rfl⟩

theorem write_empty (s : State α) : (write c s []).1 = s := by simp [write,update]

theorem finish_eq (h : α) (t : Nat) (b : Bytes) :
    finish c (drain c h t b) = whole c h t b := by
  rw [drain,whole]
  split
  · exact finish_eq _ _ (b.drop 128)
  · rfl
termination_by b.length
decreasing_by simp only [List.length_drop]; omega

/-- All byte counters are exact and both the compressed and retained
slices have the required width. The Rust counter for a nonfinal block
is the number of bytes consumed up to the end of that block. -/
theorem nonfinal_count {t : Nat} {b : Bytes} (more : 128 < b.length)
    (fit : t + b.length < 2^64) :
    (b.take 128).length = 128 ∧ (t+128).toUInt64.toNat = t+128 ∧
    t + 128 + (b.drop 128).length = t + b.length := by
  have lt : t + 128 < 2^64 := by omega
  rw [List.length_take,Nat.min_eq_left (Nat.le_of_lt more),List.length_drop]
  refine ⟨rfl,?_,by omega⟩
  simp only [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt lt]

theorem final_count (chunks : List Bytes) (fit : chunks.flatten.length < 2^64) :
    let s := feed c chunks
    (s.count + s.pending.length).toUInt64.toNat = chunks.flatten.length ∧
    (pad s.pending).length = 128 ∧ (s.pending = [] ↔ chunks.flatten = []) ∧
    ∃ k, s.count = 128*k ∧ s.pending = chunks.flatten.drop (128*k) := by
  dsimp only
  rw [feed_eq]
  obtain ⟨size,total,empty,k,consumed,rest⟩ := drained c c.initial 0 chunks.flatten
  refine ⟨?_,pad_size size,empty,k,by simpa using consumed,rest⟩
  rw [total,Nat.zero_add]
  simp only [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt fit]

theorem last_full_block (chunks : List Bytes) {n : Nat}
    (exactSize : chunks.flatten.length = 128 * (n+1)) :
    (feed c chunks).count = 128*n ∧
    (feed c chunks).pending = chunks.flatten.drop (128*n) ∧
    (feed c chunks).pending.length = 128 := by
  rw [feed_eq]
  obtain ⟨size,total,empty,k,consumed,rest⟩ := drained c c.initial 0 chunks.flatten
  rw [← List.length_eq_zero_iff,← List.length_eq_zero_iff] at empty
  have eq : k = n := by omega
  subst k
  exact ⟨by omega,rest,by omega⟩

theorem empty_message : oneShot c [] =
    c.output (c.compress c.initial (List.replicate 128 0) 0 true) := by
  rw [oneShot,whole]; rfl

theorem streaming (chunks : List Bytes) : rawChunks c chunks = oneShot c chunks.flatten := by
  rw [rawChunks,feed_eq,finish_eq,oneShot]

theorem marked (chunks : List Bytes) : newFromChunks c chunks = new c chunks.flatten := by
  rw [newFromChunks,streaming,new]

theorem writer_success {ε : Type} (chunks : List Bytes) :
    newFromWriter c chunks (.ok () : Except ε Unit) = .ok (new c chunks.flatten) := by
  rw [newFromWriter,marked]

theorem writer_refusal {ε : Type} (chunks : List Bytes) (err : ε) :
    newFromWriter c chunks (.error err) = .error err := rfl

def specialize (env : Environment) := {env with blake256 := oneShot c}

def externalChunks (chunks : List Bytes) : List Bytes :=
  [0,0,0,0] :: digits 10 chunks.flatten.length :: chunks

theorem external_bytes (chunks : List Bytes) :
    (externalChunks chunks).flatten = external chunks.flatten := by
  simp only [externalChunks,List.flatten_cons,external]

theorem signature_payload (env : Environment) (chunks : List Bytes) :
    newFromChunks c chunks = TransactionAuth.hash (specialize c env) chunks.flatten := by
  rw [marked]; rfl

theorem external_identity (env : Environment) (chunks : List Bytes) :
    newFromChunks c (externalChunks chunks) =
      TransactionAuth.hash (specialize c env) (external chunks.flatten) := by
  rw [signature_payload c env,external_bytes]

/-- The scratch and streaming encoders may produce different chunk
boundaries. Only the ordered bytes of the compact external wrapper matter. -/
theorem scratch_agrees (chunks : List Bytes) (scratch : Bytes) (len : Nat)
    (encoded : scratch.take len = external chunks.flatten) :
    new c (scratch.take len) = newFromChunks c (externalChunks chunks) := by
  rw [marked,external_bytes,encoded]

/-- The accepted ordinary transfer verifies the signature against the
marked bare payload and checks the entry against the marked wrapper.
The two streamed inputs share the very same serialized payload. -/
theorem authenticated {env : Environment} {tx : Signed} {network entry actor action}
    (passed : TransactionAuth.check (specialize c env) tx network entry actor action = true)
    (chunks : List Bytes) (encoded : chunks.flatten = tx.payloadBytes) :
    ∃ key, tx.witness = .ed25519 key ∧
      env.verifyEd key (newFromChunks c chunks) tx.signature = true ∧
      newFromChunks c (externalChunks chunks) = entry := by
  obtain ⟨_,_,_,_,_,_,_,_,_,verified,_,_,_,identity,_⟩ :=
    (TransactionAuth.check_iff ..).mp passed
  obtain ⟨key,witness,_,_,_,_,_,_,_,_,ok⟩ := verified
  rw [signature_payload c env,external_identity c env,encoded]
  exact ⟨key,witness,ok,identity⟩

namespace Tests

/-- A recording core makes the block bytes, byte counts and final flags
observable independently of any digest implementation. -/
abbrev Trace := List (Bytes × UInt64 × Bool)

def recorder : Core Trace where
  initial := []
  compress log block count last := log ++ [(block,count,last)]
  output _ := Vector.replicate 32 0

def trace (chunks : List Bytes) := finish recorder (feed recorder chunks)
def a : Bytes := List.replicate 127 11 ++ [12]
def b : Bytes := [13] ++ List.replicate 127 14
def message : Bytes := a ++ b
def splitAt (i : Nat) : Trace := trace [message.take i,message.drop i]
def expected : Trace := [(a,128,false),(b,256,true)]

example : trace [] = [(List.replicate 128 0,0,true)] := by decide +kernel
example : trace [[],[],[]] = [(List.replicate 128 0,0,true)] := by decide +kernel
example : trace [List.replicate 127 11] = [(List.replicate 127 11 ++ [0],127,true)] := by
  decide +kernel
example : trace [a,[]] = [(a,128,true)] := by decide +kernel
example : trace [a,[13]] = [(a,128,false),(13 :: List.replicate 127 0,129,true)] := by
  decide +kernel
example : splitAt 0 = expected := by decide +kernel
example : splitAt 127 = expected := by decide +kernel
example : splitAt 128 = expected := by decide +kernel
example : splitAt 129 = expected := by decide +kernel
example : trace [[],List.replicate 127 11,[12],[],[13],List.replicate 127 14,[]] =
    expected := by decide +kernel
example : trace [message,[15]] =
    [(a,128,false),(b,256,false),(15 :: List.replicate 127 0,257,true)] := by decide +kernel
example : newFromWriter recorder [a] (.error 23 : Except Nat Unit) = .error 23 := rfl
example : (newFromChunks recorder [a,b])[31] = 1 := by decide +kernel

end Tests

#print axioms streaming
#print axioms final_count
#print axioms authenticated

end Fastpq.Security.HashWriter
