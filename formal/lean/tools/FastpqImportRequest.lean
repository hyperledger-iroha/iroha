import FastpqImportBind
import FastpqImportCalls

/-! Read the two actual words on the resolver's stack before looking
up the import. The resolver interface publishes a successful lookup
into the slot named by the record. It leaves the caller's other
symbol slot alone. -/
namespace Fastpq.Security.ImportRequest
open IteratorMapping (Process)
open Link.RelocationBytes (Bytes)
open IteratorProcess (word store)
open ContextStubs (dataBase)
open ImportResolve (Symbol pc offset name)
open ImportBinder (Bank CPU Effect)
open ImportCalls (Site symbol link recordAt)
open ImportArchive (file literal deferred)
open ImportLink (Slots)
set_option maxRecDepth 16384
set_option maxHeartbeats 50000
noncomputable section

abbrev Lookup := Bytes → Option UInt64

def observe (m : Process) (slide : Nat) (site : Site) : Option Nat :=
  (ImportCalls.call m slide site).bind (ImportLink.branch m)

def atEntry (slide sp : Nat) (r : Bank) (site : Site) (m : Process) :=
  ImportCalls.cold m slide sp r site

def parse (decode : Nat → Option (Nat × Bytes)) (expected dst here : Nat)
    (lo hi : Option Nat) : Option (Nat × Bytes) := do
  guard (here = dst)
  let off ← lo
  let ptr ← hi
  guard (ptr = expected)
  decode off

def frame (slide dst : Nat) (cpu : CPU) :=
  parse (deferred file) (slide+0x1018b5c08) dst cpu.pc (word cpu.mem cpu.sp) (word cpu.mem (cpu.sp+8))

def publish (slide dst : Nat) (lookup : Lookup) (cpu : CPU) : Option Process := do
  let (slot,key) ← frame slide dst cpu
  let address ← lookup key
  return store cpu.mem (slide+slot) address.toNat

private theorem read_two (decode : Nat → Option (Nat × Bytes)) (expected dst off here : Nat)
    (lo hi : Option Nat) (arrive : here = dst) (low : lo = some off)
    (high : hi = some expected) :
    parse decode expected dst here lo hi = decode off := by
  rw [arrive,low,high]
  simp only [parse,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,Option.bind_some]

theorem extracted {slide sp dst : Nat} {r : Bank} {site : Site} {s : Process} {cpu : CPU}
    (h : Effect s slide sp (recordAt site) dst (link r slide site) cpu)
    (room : slide+dataBase+0x80000 ≤ 2^64) :
    frame slide dst cpu = some (dataBase+offset (symbol site),
      (name (symbol site)).toList.map Char.toNat) := by
  have small : recordAt site < 2^64 := by cases site <;> decide
  have bound : slide+0x1018b5c08 < 2^64 := by unfold dataBase at room; omega
  have low : word cpu.mem cpu.sp = some (recordAt site) :=
    (HeapWrite.word_iff ..).mpr ⟨small,h.record⟩
  have high : word cpu.mem (cpu.sp+8) = some (slide+0x1018b5c08) :=
    (HeapWrite.word_iff ..).mpr ⟨bound,h.privateWord⟩
  have pos : recordAt site = literal (symbol site) := by cases site <;> rfl
  rw [pos] at low
  exact (read_two (deferred file) (slide+0x1018b5c08) dst _ _ _ _ h.pc low high).trans
    (ImportArchive.selected (symbol site))

theorem projected {slide sp dst : Nat} {r : Bank} {site : Site} {s : Process} {cpu : CPU}
    (h : Effect s slide sp (recordAt site) dst (link r slide site) cpu)
    (room : slide+dataBase+0x80000 ≤ 2^64) (lookup : Lookup) :
    publish slide dst lookup cpu = (lookup ((name (symbol site)).toList.map Char.toNat)).map
      (fun addr => store cpu.mem (slide+dataBase+offset (symbol site)) addr.toNat) := by
  simp only [publish,extracted h room,Option.bind_eq_bind,Option.bind_some,← Nat.add_assoc]
  cases lookup ((name (symbol site)).toList.map Char.toNat) <;> rfl

/-- A symbol can be unresolved even after another helper ran. Only
the selected slot must still contain its rebased pointer. -/
def pending (t : ImportLink.Targets) : Symbol → Prop
  | .zero => t.zero = none
  | .copy => t.copy = none

theorem arrived {m : Process} {slide sp : Nat} {t : ImportLink.Targets}
    (h : Slots m slide t) (v : ScalarLink.Valid slide) (a : ImportBinder.Ready m slide sp)
    (r : Bank) (site : Site) (openSlot : pending t (symbol site)) :
    atEntry slide sp r site m = (ContextLink.read64 m (slide+0x1018a34d8)).map
      (ImportBinder.result m slide sp (recordAt site) (link r slide site)) := by
  rw [atEntry,ImportCalls.cold,(ImportCalls.called h v site).1,Option.bind_some]
  cases site
  · exact ImportBinder.memcpy h openSlot a _
  · exact ImportBinder.memcpy h openSlot a _
  · exact ImportBinder.bzero h openSlot a _
  · exact ImportBinder.memcpy h openSlot a _

theorem branch {m : Process} {slide : Nat} {t : ImportLink.Targets}
    (h : Slots m slide t) (v : ScalarLink.Valid slide) (site : Site) :
    observe m slide site = some (ImportResolve.target slide t (symbol site)) := by
  rw [observe,(ImportCalls.called h v site).1,Option.bind_some,ImportResolve.dispatch h]

end
end Fastpq.Security.ImportRequest
