import Fastpq.Security.RelocationBytes

/-! Byte-level linking for zero-addend arm64 BL sites. The input is
a text window, its linked base, and resolved (byte offset, destination)
pairs. A partial instruction at the end cannot be a relocation site.
Bytes outside all patched words are copied verbatim. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/compact_public_api.rs::fn verify_frame_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::const fn verification_payload_bytes(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn decode_limits_with_allocation(

namespace Fastpq.Security.Link.TextLink
set_option maxRecDepth 8192
set_option maxHeartbeats 5000000

abbrev Sites := List (Nat × Nat)
abbrev Text := List UInt8

/-- Retain all relocation starts in the half-open window, including a
truncated site so that validation can reject it. -/
def sparse (start size : Nat) (full : Sites) : Sites :=
  (full.filter fun p => decide (start ≤ p.1 ∧ p.1 < start + size)).map
    fun p => (p.1 - start,p.2)

theorem sparse_iff (start size : Nat) (full : Sites) (off dest : Nat) :
    (off,dest) ∈ sparse start size full ↔ off < size ∧ (start + off,dest) ∈ full := by
  simp only [sparse,List.mem_map,List.mem_filter,decide_eq_true_eq,Prod.mk.injEq]
  constructor
  · rintro ⟨⟨pos,d⟩,⟨mem,lo,hi⟩,eq,rfl⟩
    change pos - start = off at eq
    change start ≤ pos at lo
    change pos < start + size at hi
    exact ⟨by omega,(show pos = start + off by omega) ▸ mem⟩
  · rintro ⟨hi,mem⟩
    exact ⟨(start+off,dest),⟨mem,Nat.le_add_right _ _,Nat.add_lt_add_left hi _⟩,
      Nat.add_sub_cancel_left _ _,rfl⟩

def readWord (text : Text) (off : Nat) : Option Nat :=
  match text[off]?, text[off+1]?, text[off+2]?, text[off+3]? with
  | some a, some b, some c, some d => some (LoadedImage.decode a b c d).toNat
  | _,_,_,_ => none

def valid (base : Nat) (text : Text) (sites : Sites) : Bool :=
  decide (base % 4 = 0 ∧ (sites.map Prod.fst).Nodup) &&
    sites.all fun (off,dest) =>
      decide (off % 4 = 0 ∧ off + 4 ≤ text.length ∧ readWord text off = some 0x94000000 ∧
        dest % 4 = 0 ∧ base + off ≤ dest + 134217728 ∧ dest < base + off + 134217728)

/-- Check the signed 26-bit immediate in words before encoding it. -/
theorem valid_iff (base : Nat) (text : Text) (sites : Sites) :
    valid base text sites = true ↔ base % 4 = 0 ∧ (sites.map Prod.fst).Nodup ∧
      ∀ off dest, (off,dest) ∈ sites →
        off % 4 = 0 ∧ off + 4 ≤ text.length ∧ readWord text off = some 0x94000000 ∧
        dest % 4 = 0 ∧ base + off ≤ dest + 134217728 ∧ dest < base + off + 134217728 := by
  simp only [valid,Bool.and_eq_true,decide_eq_true_eq,List.all_eq_true,Prod.forall,and_assoc]

variable {base : Nat} {text : Text} {sites : Sites} {off dest : Nat}

private theorem lookup (distinct : (sites.map Prod.fst).Nodup) (mem : (off,dest) ∈ sites) :
    sites.lookup off = some dest := by
  induction sites with
  | nil => contradiction
  | cons p ps ih =>
    obtain ⟨a,b⟩ := p
    simp only [List.map_cons,List.nodup_cons] at distinct
    rcases List.mem_cons.mp mem with eq|tail
    · obtain ⟨rfl,rfl⟩ := Prod.mk.inj eq
      simp
    · have ne : off ≠ a := by
        intro same
        subst a
        exact distinct.1 (List.mem_map.mpr ⟨(off,dest),tail,rfl⟩)
      simp only [List.lookup_cons,beq_eq_false_iff_ne.mpr ne,ih distinct.2 tail]

theorem disjoint (ok : valid base text sites = true)
    (first : (off,dest) ∈ sites) {k d : Nat} (second : (k,d) ∈ sites) :
    off + 4 ≤ k ∨ k + 4 ≤ off ∨ (off = k ∧ dest = d) := by
  obtain ⟨_,distinct,each⟩ := (valid_iff base text sites).mp ok
  have a := (each _ _ first).1
  have b := (each _ _ second).1
  by_cases eq : off = k
  · subst k
    exact Or.inr (Or.inr ⟨rfl,Option.some.inj ((lookup distinct first).symm.trans
      (lookup distinct second))⟩)
  · omega

/-- Byte order within an instruction is little endian. -/
def byte (word j : Nat) := (word / 256^j).toUInt8

def emit (base : Nat) (sites : Sites) (i : Nat) (old : UInt8) : UInt8 :=
  let start := 4 * (i / 4)
  match sites.lookup start with
  | none => old
  | some target => byte (encode (base + start) target) (i % 4)

def output (base : Nat) (text : Text) (sites : Sites) : Text :=
  text.mapIdx (emit base sites)

def link (base : Nat) (text : Text) (sites : Sites) : Option Text :=
  if valid base text sites then some (output base text sites) else none

theorem link_ok (ok : valid base text sites = true) :
    link base text sites = some (output base text sites) ∧
      (output base text sites).length = text.length := by
  simp [link,ok,output]

/-- The output agrees pointwise even beyond the section boundary. -/
theorem preserved (base : Nat) (text : Text) (sites : Sites) (j : Nat)
    (unused : ∀ p ∈ sites, j < p.1 ∨ p.1 + 4 ≤ j) :
    (output base text sites)[j]? = text[j]? := by
  have absent : sites.lookup (4 * (j/4)) = none := by
    apply List.lookup_eq_none_iff.mpr
    intro p mem
    have outside := unused p mem
    have ne : 4 * (j/4) ≠ p.1 := by omega
    simp [ne]
  rw [output,List.getElem?_mapIdx]
  cases text[j]? <;> simp [emit,absent]

theorem patch_byte (ok : valid base text sites = true) (mem : (off,dest) ∈ sites)
    (j : Nat) (bound : j < 4) :
    (output base text sites)[off+j]? = some (byte (encode (base+off) dest) j) := by
  obtain ⟨_,distinct,each⟩ := (valid_iff base text sites).mp ok
  obtain ⟨align,room,_⟩ := each _ _ mem
  have first : 4 * ((off+j)/4) = off := by omega
  have low : (off+j)%4 = j := by omega
  rw [output,List.getElem?_mapIdx,List.getElem?_eq_getElem (by omega)]
  simp only [Option.map_some,emit,first,lookup distinct mem,low]

private theorem decode_word (w : Nat) (h : w < 2^32) :
    (LoadedImage.decode (byte w 0) (byte w 1) (byte w 2) (byte w 3)).toNat = w := by
  have equal : LoadedImage.decode (byte w 0) (byte w 1) (byte w 2) (byte w 3) = w.toUInt32 := by
    simpa only [byte,Nat.pow_zero,Nat.div_one] using LoadedImage.little_endian w
  rw [equal,Nat.toUInt32,UInt32.toNat_ofNat',Nat.mod_eq_of_lt h]

/-- Read the four emitted bytes back as a BL. Its signed 26-bit word
displacement lands at the exact destination under any common slide. -/
theorem patch_correct (ok : valid base text sites = true) (mem : (off,dest) ∈ sites)
    (shift : Int) :
    let pc := base + off
    let q := ((dest : Int) - pc) / 4
    let w := encode pc dest
    readWord text off = some 0x94000000 ∧
    readWord (output base text sites) off = some w ∧
    -33554432 ≤ q ∧ q < 33554432 ∧
    w / 67108864 = 37 ∧ w % 67108864 = (q % 67108864).toNat ∧
    patch (pc + shift) (dest + shift) = some w ∧
    landing (pc + shift) w = dest + shift := by
  obtain ⟨aligned,_,each⟩ := (valid_iff base text sites).mp ok
  obtain ⟨align,_,placeholder,target,lo,hi⟩ := each _ _ mem
  have call := (displacement (base+off) dest (by omega) (by omega) (by omega)).1
  obtain ⟨opcode,land⟩ := correct call
  have low : encode (base+off) dest % 67108864 =
      ((((dest : Int) - (base + off : Nat)) / 4) % 67108864).toNat := by
    simp only [patch] at call
    split at call
    · simp only [Option.some.injEq] at call
      omega
    · contradiction
  refine ⟨placeholder,?_,by omega,by omega,opcode,low,?_,?_⟩
  · have b0 := patch_byte ok mem 0 (by decide)
    rw [Nat.add_zero] at b0
    rw [readWord,b0,patch_byte ok mem 1 (by decide),patch_byte ok mem 2 (by decide),
      patch_byte ok mem 3 (by decide)]
    exact congrArg some (decode_word _ (by omega))
  · exact (slide _ _ _ (encode (base+off) dest)).1.trans call
  · rw [(slide _ dest shift _).2,land]

/-- Decode the entire sparse relocation table independently of the slot
windows. A malformed record, missing symbol or non-record address fails
the traversal. -/
def materialize : Option Sites :=
  RelocationBytes.relocations.mapM fun row => do
    let src := RelocationBytes.obj
    let i := (row.1 - src.rel) / 8
    guard (row.1 = src.rel + 8*i)
    let (pos,index) ← RelocationBytes.readRel src RelocationBytes.relocations i
    let (_,target) ← RelocationBytes.resolve src RelocationBytes.exe index
    return (pos,target)

/-- Cached reduction of the sparse table. Its entire value is checked
against the raw records below before selecting any routine. -/
def captured : Sites :=
  [(3895332,1687308), (2394772,3911064), (2394732,3924720), (2195716,3924864),
   (2195648,2374156), (2195476,3924864), (2195400,3924864), (2195372,2166732),
   (1716176,3924864), (872880,3924864), (872856,1029084), (872840,98912),
   (872824,103460), (872788,468712), (872768,1678328), (872760,1472696),
   (872672,3924864), (872648,1028840), (872632,98776), (872616,103460),
   (872580,468712), (872560,1678328), (872552,1472180), (149992,843872),
   (149968,2166500), (149948,3924864), (149872,843664), (149848,2166500),
   (149828,3924864), (101820,3924864), (101796,3866476), (97284,3924864),
   (97264,3924864), (97216,1473208), (97148,3924864), (97128,3924864),
   (97080,1472692)]

theorem materialized : materialize = some captured := by rfl

theorem capture_unique :
    captured.length = 37 ∧ (captured.map Prod.fst).Nodup ∧
    (RelocationBytes.relocations.map Prod.fst).Nodup := by decide

def originalBytes (s : Slot) : Text := (original s).words.flatMap LoadedImage.little

def startOf (s : Slot) : Nat :=
  match RelocationBytes.resolve RelocationBytes.obj RelocationBytes.exe
      (RelocationBytes.window s).1 with
  | some (some pos,_) => pos
  | _ => 0

theorem owner_resolved (s : Slot) :
    RelocationBytes.resolve RelocationBytes.obj RelocationBytes.exe
      (RelocationBytes.window s).1 = some (some (startOf s),address s) := by
  have resolved : (match RelocationBytes.resolve RelocationBytes.obj RelocationBytes.exe
      (RelocationBytes.window s).1 with
    | some (some _,dest) => dest == address s
    | _ => false) = true := by cases s <;> rfl
  unfold startOf
  split at resolved
  · rename_i pos dest eq
    simp only [beq_iff_eq] at resolved
    rw [eq,resolved]
  · contradiction

def selected (s : Slot) := sparse (startOf s) (originalBytes s).length captured

theorem selected_valid (s : Slot) :
    valid (address s) (originalBytes s) (selected s) = true := by cases s <;> rfl

def emitWords (base : Nat) (sites : Sites) : Nat → List Nat → List Nat
  | _, [] => []
  | start, w::ws =>
    (match sites.lookup start with
     | none => w
     | some dest => encode (base+start) dest) :: emitWords base sites (start+4) ws

private theorem group (base : Nat) (sites : Sites) (start w : Nat) (aligned : start%4 = 0) :
    (LoadedImage.little w).mapIdx (fun i => emit base sites (i+start)) =
      LoadedImage.little (match sites.lookup start with
        | none => w | some dest => encode (base+start) dest) := by
  have addr (i : Nat) (small : i < 4) : 4 * ((i + start) / 4) = start := by omega
  have pos (i : Nat) (small : i < 4) : (i + start) % 4 = i := by omega
  simp only [LoadedImage.little,List.mapIdx_cons,List.mapIdx_nil,emit,addr 0 (by decide),
    addr 1 (by decide),addr 2 (by decide),addr 3 (by decide),pos 0 (by decide),
    pos 1 (by decide),pos 2 (by decide),pos 3 (by decide)]
  cases sites.lookup start <;> simp [byte]

theorem output_words (base : Nat) (sites : Sites) (ws : List Nat) :
    output base (ws.flatMap LoadedImage.little) sites =
      (emitWords base sites 0 ws).flatMap LoadedImage.little := by
  have go (start : Nat) (aligned : start % 4 = 0) :
      (ws.flatMap LoadedImage.little).mapIdx (fun i => emit base sites (i+start)) =
        (emitWords base sites start ws).flatMap LoadedImage.little := by
    induction ws generalizing start with
    | nil => rfl
    | cons w ws ih =>
      rw [List.flatMap_cons,List.mapIdx_append,group _ _ _ _ aligned,emitWords,List.flatMap_cons,
        show (LoadedImage.little w).length = 4 from rfl]
      simp only [Nat.add_assoc,Nat.add_comm 4 start]
      rw [ih (start+4) (by omega)]
  exact go 0 rfl

theorem selected_words (s : Slot) :
    emitWords (address s) (selected s) 0 (original s).words = words s := by
  cases s <;> rfl

theorem selected_eq (s : Slot) :
    link (address s) (originalBytes s) (selected s) = some (LoadedImage.bytes s) := by
  rw [(link_ok (selected_valid s)).1,originalBytes,output_words,selected_words]
  rfl

/-- The independently filtered records agree with both the original BL
positions and the decoder's slot-specific runs. -/
theorem selected_complete (s : Slot) :
    (selected s).reverse.map Prod.fst =
      (((original s).words.zipIdx.filter fun p => p.1 / 67108864 == 37).map
        fun p => 4 * p.2) ∧
    ((selected s).reverse.mapM fun p =>
        (symbols.lookup p.2).map fun target => (p.1 / 4,target.1)) =
      RelocationBytes.decode s := by
  rw [RelocationBytes.decoded_eq]
  cases s <;> exact ⟨rfl,rfl⟩

/-- Recombining the windows accounts for every captured site exactly
once, in spite of differences between object and bundle routine order. -/
theorem coverage :
    (LoadedImage.segments.flatMap fun s =>
      (selected s).map fun p => (startOf s + p.1,p.2)).Perm captured := by decide

/-- A window may be processed in any record order. With no duplicate
sites, identical address-target membership gives identical output. -/
theorem order_independent {other : Sites}
    (distinct : (other.map Prod.fst).Nodup)
    (same : ∀ i d, (i,d) ∈ sites ↔ (i,d) ∈ other) :
    output base text sites = output base text other := by
  have agree (i : Nat) : sites.lookup i = other.lookup i := by
    cases h : sites.lookup i with
    | none =>
      have no := List.lookup_eq_none_iff.mp h
      exact Eq.symm (List.lookup_eq_none_iff.mpr fun p mem =>
        no p ((same p.1 p.2).mpr mem))
    | some d =>
      have mem : (i,d) ∈ sites := by
        obtain ⟨pre,post,eq,_⟩ := List.lookup_eq_some_iff.mp h
        rw [eq]
        exact List.mem_append_right _ (List.mem_cons_self ..)
      exact (lookup distinct ((same _ _).mp mem)).symm
  have eq : emit base sites = emit base other := by
    funext i old
    simp only [emit,agree]
  rw [output,output,eq]

/-- Lifting the sparse replay to a larger table requires agreement only
inside this routine and unique relocation offsets there. Other routines
may have unrelated records. -/
theorem same_window (s : Slot) (full : Sites)
    (unique : ((sparse (startOf s) (originalBytes s).length full).map Prod.fst).Nodup)
    (agree : ∀ pos dest, startOf s ≤ pos → pos < startOf s + (originalBytes s).length →
      ((pos,dest) ∈ full ↔ (pos,dest) ∈ captured)) :
    link (address s) (originalBytes s) (sparse (startOf s) (originalBytes s).length full) =
      some (LoadedImage.bytes s) := by
  have same (i d : Nat) :
      (i,d) ∈ sparse (startOf s) (originalBytes s).length full ↔ (i,d) ∈ selected s := by
    rw [sparse_iff,selected,sparse_iff]
    exact and_congr_right fun h => agree _ _ (by omega) (by omega)
  obtain ⟨align,nodup,each⟩ := (valid_iff ..).mp (selected_valid s)
  have accepted : valid (address s) (originalBytes s)
      (sparse (startOf s) (originalBytes s).length full) = true :=
    (valid_iff ..).mpr ⟨align,unique,fun i d mem => each i d ((same i d).mp mem)⟩
  rw [(link_ok accepted).1,order_independent nodup same,← (link_ok (selected_valid s)).1]
  exact selected_eq s

end Fastpq.Security.Link.TextLink
