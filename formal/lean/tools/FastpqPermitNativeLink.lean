import Fastpq.Security.TextLink

/-! Relocate the QuantityWriteKey / Quantity monomorphization from two
incremental objects in the Core test build. The external comparison checks
the original text sections, symbol identities, all overlapping relocation
records and the linker-selected island routes. Lean performs the instruction
patches, checks the emitted text and decodes the destinations. The linker
chooses the location of the source-site record used on overflow. -/
-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::pub(super) fn applied(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::impl<K, Q> Drop for QuantityWritePermit<'_, K, Q> {
namespace Fastpq.Security.PermitNativeLink
open Link Link.TextLink
set_option maxRecDepth 16384
set_option maxHeartbeats 2300000

inductive Body where
  | apply | glue | destroy
  deriving DecidableEq

def source : Body → Nat
  | .apply => 0x8b2b4
  | .glue => 0x40d8e0
  | .destroy => 0x7b0024

def entry : Body → Nat
  | .apply => 0x102b50604
  | .glue => 0x109cd70f4
  | .destroy => 0x10a06df54

def object : Body → List Nat
  | .apply => [
    0xd100c3ff,0xa9027bfd,0x910083fd,0xf90003e0,0xf9400408,0xf9400109,
    0x91000528,0xf90007e8,0xeb090108,0x54000183,0x14000001,0xf94003e0,
    0xf94007e8,0xf9400409,0xf9000128,0x52800028,0x39006008,0x94000000,
    0xa9427bfd,0x9100c3ff,0xd65f03c0,0x90000000,0x91000000,0x94000000,
    0x14000008,0xf94003e0,0x94000000,0x14000007,0xf9000be0,0xaa0103e8,
    0xb9001be8,0x17fffffa,0xd4200020,0x94000000,0xf9400be0,0x94000000]
  | .glue => [0xa9bf7bfd,0x910003fd,0x94000000,0xa8c17bfd,0xd65f03c0]
  | .destroy => [
    0xd10043ff,0xf90007e0,0x39406008,0x370000e8,0x14000001,0xf94007e8,
    0xf9400909,0x52800028,0x39000128,0x14000001,0x910043ff,0xd65f03c0]

def linked : Body → List Nat
  | .apply => [
    0xd100c3ff,0xa9027bfd,0x910083fd,0xf90003e0,0xf9400408,0xf9400109,
    0x91000528,0xf90007e8,0xeb090108,0x54000183,0x14000001,0xf94003e0,
    0xf94007e8,0xf9400409,0xf9000128,0x52800028,0x39006008,0x95c61aab,
    0xa9427bfd,0x9100c3ff,0xd65f03c0,0xf017eb60,0x91254000,0x95496103,
    0x14000008,0xf94003e0,0x95c61aa2,0x14000007,0xf9000be0,0xaa0103e8,
    0xb9001be8,0x17fffffa,0xd4200020,0x954960e8,0xf9400be0,0x95496113]
  | .glue => [0xa9bf7bfd,0x910003fd,0x940e5b96,0xa8c17bfd,0xd65f03c0]
  | .destroy => [
    0xd10043ff,0xf90007e0,0x39406008,0x370000e8,0x14000001,0xf94007e8,
    0xf9400909,0x52800028,0x39000128,0x14000001,0x910043ff,0xd65f03c0]

/-- Little-endian pairs of the r_address and packed relocation fields. -/
def records : Body → List (Nat × Nat)
  | .apply => [
    (0x8b340,0x2d001f82),(0x8b338,0x2d001b98),(0x8b31c,0x2d0016fe),
    (0x8b310,0x2d001bb1),(0x8b30c,0x4c00053a),(0x8b308,0x3d00053a),
    (0x8b2f8,0x2d0016fe)]
  | .glue => [(0x40d8e8,0x2d00ef49)]
  | .destroy => []

def islands : List (Nat × Nat) := [
  (0x107da8a6c,0x15f7a5ba),(0x10fb92154,0x15f182a8),
  (0x1177f2bf4,0x15f0e674),(0x11f42c5c4,0x159ab200),
  (0x107da8adc,0x15f7a5e4),(0x10fb9226c,0x15f182b4),
  (0x1177f2d3c,0x15f0e676),(0x11f42c714,0x159ab289),
  (0x107da8a28,0x15f7a5b9),(0x10fb9210c,0x15f182a8),
  (0x1177f2bac,0x15f0e673),(0x11f42c578,0x159ab12a)]

def location := 0x1328bf950
def panic := 0x125ad8dc4
def resume := 0x125ad9138

def resolve : Body → Nat → Option Nat
  | .apply,5886 => some (entry .glue)
  | .apply,7089 => some 0x107da8a6c
  | .apply,7064 => some 0x107da8a28
  | .apply,8066 => some 0x107da8adc
  | .glue,61257 => some (entry .destroy)
  | _,_ => none

/-- Compute the page displacement of the source location and its
within-page byte offset, then collect the BL relocations. -/
def relocate (b : Body) (data : List Nat × Sites) (row : Nat × Nat) :
    Option (List Nat × Sites) := do
  let (pc,flags) := row
  let off := pc-source b
  guard (pc ≥ source b ∧ off%4 = 0 ∧ off/4 < data.1.length)
  let old ← data.1[off/4]?
  if flags/2^24 = 0x2d then
    let dest ← resolve b (flags%2^24)
    return (data.1,(off,dest)::data.2)
  guard (b = .apply ∧ flags%2^24 = 1338)
  if flags/2^24 = 0x3d then
    let there := location / 4096
    let here := (entry b + off)/4096
    guard (old = 0x90000000 ∧ here ≤ there ∧ there-here < 2^20)
    let n := there-here
    return (data.1.set (off/4) (old+n%4*2^29+n/4*32),data.2)
  guard (flags/2^24 = 0x4c ∧ old = 0x91000000)
  return (data.1.set (off/4) (old+location%4096*1024),data.2)

def prepare (b : Body) := (records b).foldlM (relocate b) (object b,[])
def text (b : Body) := ((prepare b).getD ([],[])).1
def sites (b : Body) := ((prepare b).getD ([],[])).2
def bytes (b : Body) := (text b).flatMap LoadedImage.little

theorem prepared (b : Body) : prepare b = some (text b,sites b) := by cases b <;> rfl
theorem checked (b : Body) : valid (entry b) (bytes b) (sites b) = true := by cases b <;> rfl

theorem relocated (b : Body) : emitWords (entry b) (sites b) 0 (text b) = linked b := by
  cases b <;> rfl

theorem emitted (b : Body) :
    link (entry b) (bytes b) (sites b) = some ((linked b).flatMap LoadedImage.little) := by
  rw [(link_ok (checked b)).1,bytes,output_words,relocated]

theorem landed (b : Body) (shift : Int) {off dest : Nat} (found : (off,dest) ∈ sites b) :
    let pc := entry b + off
    let word := Link.encode pc dest
    readWord (bytes b) off = some 0x94000000 ∧
      readWord ((linked b).flatMap LoadedImage.little) off = some word ∧
      landing ((pc : Int)+shift) word = dest+shift := by
  have ok := patch_correct (checked b) found shift
  have same := (link_ok (checked b)).1.symm.trans (emitted b)
  rw [← Option.some.inj same]
  exact ⟨ok.1,ok.2.1,ok.2.2.2.2.2.2.2⟩

def routed : Nat → Nat → Option Nat
  | 0,pc => some pc
  | n+1,pc => do
    let w ← islands.lookup pc
    guard (w/2^26 = 5)
    routed n (branch pc w)

theorem routes :
    routed 4 0x107da8a6c = some panic ∧ routed 4 0x107da8adc = some resume ∧
      routed 4 0x107da8a28 = some 0x125ad8a20 := by exact ⟨rfl,rfl,rfl⟩

end Fastpq.Security.PermitNativeLink
