import Fastpq.Security.LoadedImage

/-! The three imported arm64 calls in the reviewed Mach-O bundle.
The sparse capture includes the stub instructions, lazy pointer words,
helper instructions and lazy binding bytecode. Branches stop at the
binder or the address supplied by the resolver. -/

-- Rust: crates/fastpq_prover/src/backend/compact_public_api.rs::fn verify_frame_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn decode_limits_with_allocation(
-- Rust: crates/fastpq_prover/src/backend/air/q77.rs::fn observe_verification(

namespace Fastpq.Security.Link.NativeLoading
open Native LoadedImage
set_option maxRecDepth 8192
set_option maxHeartbeats 4000000

inductive Import where
  | limits | minimum | copy
  deriving DecidableEq, Repr

def idOf : Import → Nat
  | .limits => 13
  | .minimum => 19
  | .copy => 20

def kind : Import → Call
  | .limits => .newLimits
  | .minimum => .minimum
  | .copy => .copy

def stub : Import → Nat
  | .limits => 0x3bad98
  | .minimum => 0x3be2f0
  | .copy => 0x3be380

def pointer : Import → Nat
  | .limits => 0x515528
  | .minimum => 0x5178b8
  | .copy => 0x517918

def label : Import → String
  | .limits => "__RNvMNtCsfy0NPANxHkc_6norito4coreNtB2_12DecodeLimits3new"
  | .minimum => "__RNvYjNtNtCs3bJEMBXHbwl_4core3cmp3Ord3minCs2UTXdTUnEJV_11toml_parser"
  | .copy => "_memcpy"

/-- Paired indices in the stub and pointer sections of the indirect
symbol table. The binder is the first entry in __got. -/
def indirect : List (Nat × Nat) :=
  [(677,21826),(1815,23088),(1827,23100),(1830,23104),
   (2526,21826),(3664,23088),(3676,23100)]

def symbolIndex : Import → Nat
  | .limits => 21826
  | .minimum => 23088
  | .copy => 23100

theorem indirect_eq (x : Import) :
    (stub x - 0x3b8ddc) % 12 = 0 ∧ (pointer x - 0x514000) % 8 = 0 ∧
    indirect.lookup ((stub x - 0x3b8ddc) / 12) = some (symbolIndex x) ∧
    indirect.lookup (1849 + (pointer x - 0x514000) / 8) = some (symbolIndex x) := by
  cases x <;> decide

def uses (x : Import) : Nat :=
  ((segments.flatMap fixups).filter fun row => row.2 == idOf x).length

theorem imported_counts : uses .limits = 1 ∧ uses .minimum = 1 ∧ uses .copy = 13 := by
  decide

/-- Each row is keyed by its unslid virtual address. The last triple is
the tail of the shared helper that loads dyld_stub_binder from the GOT. -/
def veneers : List (Nat × Nat × Nat × Nat) :=
  [(0x3bad98,0xf0000ad0,0xf9429610,0xd61f0200),
   (0x3be2f0,0xb0000ad0,0xf9445e10,0xd61f0200),
   (0x3be380,0xb0000ad0,0xf9448e10,0xd61f0200),
   (0x3be3b0,0xb0000ab0,0xf9455610,0xd61f0200)]

def initial : List (Nat × Nat) :=
  [(0x515528,0x3c0378),(0x5178b8,0x3c38d0),(0x517918,0x3c3960)]

def helpers : List (Nat × Nat × Nat × Nat) :=
  [(0x3c0378,0x18000050,0x17fff80a,0x13e37),
   (0x3c38d0,0x18000050,0x17ffeab4,0x38961),
   (0x3c3960,0x18000050,0x17ffea90,0x38b7a)]

/-- File offsets relative to LC_DYLD_INFO_ONLY.lazy_bind_off (5406952). -/
def streams : List (Nat × List Nat) :=
  [(0x13e37,[
    114,168,42,62,64,95,95,82,78,118,77,78,116,67,115,102,121,48,78,80,65,
    78,120,72,107,99,95,54,110,111,114,105,116,111,52,99,111,114,101,78,116,66,
    50,95,49,50,68,101,99,111,100,101,76,105,109,105,116,115,51,110,101,119,0,
    144,0]),
   (0x38961,[
    114,184,113,62,64,95,95,82,78,118,89,106,78,116,78,116,67,115,51,98,74,
    69,77,66,88,72,98,119,108,95,52,99,111,114,101,51,99,109,112,51,79,114,
    100,51,109,105,110,67,115,50,85,84,88,100,84,85,110,69,74,86,95,49,49,
    116,111,109,108,95,112,97,114,115,101,114,0,144,0]),
   (0x38b7a,[
    114,152,114,17,64,95,109,101,109,99,112,121,0,144,0])]

/-- Decode the observed ADRP X16, LDR X16,[X16,#imm], BR X16 form.
The positive page displacement consists of immhi followed by immlo.
Negative displacements are rejected by this restricted decoder. -/
def cell (atPC a b c : Nat) : Option Nat :=
  if a / 2^31 = 1 ∧ (a / 2^23) % 64 = 32 ∧ a % 32 = 16 ∧
      b / 2^22 = 0x3e5 ∧ b % 1024 = 528 ∧ c = 0xd61f0200 then
    let pages := 4 * (a / 32 % 2^19) + a / 2^29 % 4
    some ((atPC / 4096 + pages) * 4096 + b / 1024 % 4096 * 8)
  else none

theorem cell_slide (slide atPC a b c : Nat) (aligned : slide % 4096 = 0) :
    cell (atPC + slide) a b c = (cell atPC a b c).map (· + slide) := by
  have shift (pages low : Nat) :
      ((atPC + slide) / 4096 + pages) * 4096 + low =
        (atPC / 4096 + pages) * 4096 + low + slide := by omega
  unfold cell
  split
  · simp only [Option.map_some]
    exact congrArg some (shift _ _)
  · rfl

def loadAddress (slide atPC : Nat) : Option Nat := do
  let (a,b,c) ← veneers.lookup (atPC - slide)
  cell atPC a b c

theorem pointer_eq (x : Import) (slide : Nat) (aligned : slide % 4096 = 0) :
    loadAddress slide (stub x + slide) = some (pointer x + slide) := by
  simp only [loadAddress,Nat.add_sub_cancel]
  cases x <;> simp only [stub,veneers,List.lookup,bind,
    cell_slide slide _ _ _ _ aligned] <;> rfl

theorem binder_eq (slide : Nat) (aligned : slide % 4096 = 0) :
    loadAddress slide (0x3be3a4 + slide + 12) = some (0x513aa8 + slide) := by
  rw [show 0x3be3a4 + slide + 12 = 0x3be3b0 + slide by omega]
  simp only [loadAddress,Nat.add_sub_cancel]
  change cell (0x3be3b0 + slide) 0xb0000ab0 0xf9455610 0xd61f0200 = _
  rw [cell_slide slide _ _ _ _ aligned]
  rfl

/-- SET_SEGMENT_AND_OFFSET_ULEB for segment two, a two-byte ULEB,
flat lookup or dylib ordinal one, SET_SYMBOL_TRAILING_FLAGS_IMM,
then DO_BIND and DONE. Scope 0x11 names libSystem in this bundle. -/
def decodeBind : List Nat → Option (Nat × Nat × List Nat)
  | 0x72::lo::hi::scope::0x40::tail =>
    match tail.reverse with
    | 0::0x90::0::name =>
      if 128 ≤ lo ∧ lo < 256 ∧ hi < 128 ∧ (scope = 0x3e ∨ scope = 0x11) ∧
          0 ∉ name then
        some (0x514000 + (lo - 128 + 128 * hi),scope,name.reverse)
      else none
    | _ => none
  | _ => none

def scope : Import → Nat
  | .copy => 0x11
  | _ => 0x3e

/-- The unbound pointer initially names a helper. LDR W16,#8 reads
the third word. B uses its own PC and does not overwrite X30. -/
def lazyRequest (offset slotAddr : Nat) : Option (Int × Nat × Nat × List Nat) := do
  let helper ← initial.lookup (slotAddr - offset)
  let (literal,b,record) ← helpers.lookup helper
  if literal = 0x18000050 ∧ b / 67108864 = 5 then
    let code ← streams.lookup record
    let (dst,lib,name) ← decodeBind code
    some (landing ((helper : Int) + 4 + offset) b,dst + offset,lib,name)
  else none

theorem request_eq (x : Import) (offset : Nat) :
    lazyRequest offset (pointer x + offset) =
      some (0x3be3a4 + (offset : Int), pointer x + offset, scope x, (label x).toList.map Char.toNat) := by
  simp only [lazyRequest,Nat.add_sub_cancel,(Link.slide _ 0 (offset : Int) _).2]
  cases x <;> rfl

/-- A resolved pointer at the same slot replaces the rebased helper. -/
def bound (resolver : Import → UInt64) (offset slotAddr : Nat) : Option UInt64 :=
  [(0x515528,resolver .limits),(0x5178b8,resolver .minimum),
   (0x517918,resolver .copy)].lookup (slotAddr - offset)

theorem resolve_eq (x : Import) (resolver : Import → UInt64) (offset : Nat) :
    bound resolver offset (pointer x + offset) = some (resolver x) := by
  simp only [bound,Nat.add_sub_cancel]
  cases x <;> rfl

private theorem selected (x : Import) :
    symbols.all (fun row => decide (row.2.1 = idOf x →
      row.1 = stub x ∧ row.2.2 = kind x)) = true := by
  cases x <;> decide

theorem stub_eq (x : Import) {dest : Nat} {tag : Call}
    (h : symbols.lookup dest = some (idOf x,tag)) : dest = stub x ∧ tag = kind x := by
  have mem : (dest,idOf x,tag) ∈ symbols := by
    obtain ⟨before,afterList,eq,_⟩ := List.lookup_eq_some_iff.mp h
    rw [eq]
    exact List.mem_append_right _ (List.mem_cons_self ..)
  exact (of_decide_eq_true (List.all_eq_true.mp (selected x) _ mem)) rfl

/-- The 64-bit placement covers all three retained sections, including
the auxiliary pointer and binder tables. ADRP requires a page slide. -/
def placement (offset : UInt64) : Prop :=
  offset.toNat % 4096 = 0 ∧ offset.toNat + 0x520000 ≤ 2^64

theorem placement_zero : placement 0 := by unfold placement; decide

/-- For every imported fixup, follow the actual instruction through its
stub to the lazy pointer. Before binding, the record names this same
pointer and the requested symbol. Once bound, the same veneer jumps to
the supplied address. Neither path requires an assumed dispatch result. -/
theorem imported (offset : UInt64) (ok : placement offset) (s : Slot)
    (i : Nat) (x : Import) (site : (i,idOf x) ∈ fixups s)
    (resolver : Import → UInt64) :
    ∃ word target cellAddr,
      fetch offset (pc offset s i) = some word ∧
      bl (pc offset s i) word = some (target,pc offset s (i+1)) ∧
      (original s).calls.lookup i = some (kind x) ∧
      target.toNat = stub x + offset.toNat ∧
      loadAddress offset.toNat target.toNat = some cellAddr ∧
      cellAddr + 8 ≤ 2^64 ∧ cellAddr % 8 = 0 ∧
      lazyRequest offset.toNat cellAddr =
        some (0x3be3a4 + (offset.toNat : Int),cellAddr,scope x,(label x).toList.map Char.toNat) ∧
      loadAddress offset.toNat (0x3be3a4 + offset.toNat + 12) =
        some (0x513aa8 + offset.toNat) ∧
      bound resolver offset.toNat cellAddr = some (resolver x) := by
  obtain ⟨w,target,tag,fetched,taken,sym,orig⟩ := every_call offset s site
  obtain ⟨dest,rfl⟩ := stub_eq x sym
  have fits : valid offset := by unfold valid; unfold placement at ok; omega
  have real := (symbol_valid offset fits sym).1
  rw [Nat.toUInt64,UInt64.ofNat_toNat,UInt64.sub_add_cancel,dest] at real
  have cellBound : pointer x + 8 ≤ 0x520000 ∧ pointer x % 8 = 0 := by cases x <;> decide
  have aligned := ok.1
  have room := ok.2
  refine ⟨w,target,pointer x + offset.toNat,fetched,taken,orig,real,?_,by omega,by omega,
    request_eq x _,binder_eq _ aligned,resolve_eq x resolver _⟩
  rw [real,pointer_eq x _ aligned]

end Fastpq.Security.Link.NativeLoading
