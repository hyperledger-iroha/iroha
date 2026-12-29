import FastpqImportProvider
import FastpqImportStack
import FastpqImportRebase
import FastpqImportRequest

/-! The three relevant slots of the release test. Decode the executable's
binding request, resolve its name in the captured provider images, then
use the actual rebase program to place the two lazy slots. The
projection retains all verifier text. The cache slide and selection of
the recorded libraries come from the host. -/
namespace Fastpq.Security.ImportLoader
open IteratorMapping (Completion Process)
open IteratorProcess (store)
open ImportLink (Targets Slots)
open ImportResolve (Symbol name)
open ContextStubs (dataBase)
open GuardDalekLink (Mapped)
open ImportStack (image)
open ImportRequest (Lookup)
set_option maxRecDepth 16384
set_option maxHeartbeats 220000
noncomputable section

def platform (cache : Nat) := cache+ImportProvider.base ImportProviderData.platform
def dyld (cache : Nat) := cache+ImportProvider.base ImportProviderData.dyld
def lookup (cache : Nat) : Lookup := ImportProvider.lookup (platform cache) (dyld cache)
def binder (cache : Nat) := (dyld cache+0x3a10).toUInt64

def entry (cache : Nat) : Symbol → Nat
  | .zero => platform cache+0x3a30
  | .copy => platform cache+0x3d60

def address (cache : Nat) (k : Symbol) := (entry cache k).toUInt64

structure Valid (slide cache : Nat) : Prop where
  exec : ScalarLink.Valid slide
  data : slide+dataBase+0x80000 ≤ 2^64
  pages : cache%4096 = 0
  room : cache+0x1855e7000+0x9554 ≤ 2^64

theorem names (cache : Nat) (k : Symbol) :
    lookup cache ((name k).toList.map Char.toNat) = some (address cache k) := by
  have ok := ImportProvider.resolved (platform cache) (dyld cache)
  cases k
  · exact ok.1
  · exact ok.2.1

theorem ordinary (cache : Nat) :
    ImportBind.resolve (lookup cache) = some (ImportBind.got,binder cache) := by
  have got : lookup cache ImportBind.binderName = some (binder cache) :=
    (ImportProvider.resolved (platform cache) (dyld cache)).2.2
  rw [ImportBind.resolved,got,Option.map_some]

variable {slide cache : Nat}

theorem entries (v : Valid slide cache) :
    ImportProvider.Entries (platform cache) (dyld cache) :=
  (ImportProvider.shared cache v.pages v.room).2.2

theorem fits (v : Valid slide cache) (k : Symbol) :
    (address cache k).toNat = entry cache k := by
  have e := entries v
  have eq : (lookup cache ((name k).toList.map Char.toNat)).map UInt64.toNat =
      some (entry cache k) := by
    cases k
    · exact e.1.1
    · exact e.2.1.1
  rw [names,Option.map_some] at eq
  exact Option.some.inj eq

theorem binderFits (v : Valid slide cache) :
    (binder cache).toNat = dyld cache+0x3a10 := by
  have eq := (entries v).2.2.1
  rw [(ImportProvider.resolved _ _).2.2,Option.map_some] at eq
  exact Option.some.inj eq

def SameCapture : Prop :=
  ImportArchive.info.constants = ImportGot.command ∧
  ImportGot.command = ImportRebase.constCommand ∧
  ((ImportArchive.file.lookup 1752).getD []).take 16 = ImportRebase.dyld ∧
  ImportArchive.info.rebase = (25919488,ImportRebase.program.bytes.length) ∧
  ImportArchive.info.system = ImportProvider.ascii ImportProviderData.system.path ∧
  ImportBind.got = ImportRebase.binder

theorem same : SameCapture := by
  refine ⟨rfl,rfl,rfl,?_,rfl,rfl⟩
  rw [ImportRebase.byteCount,ImportRebase.length]
  rfl

def empty : Targets := ⟨none,none⟩

def place (rest : Completion) (m : Process) (slide : Nat)
    (bound : Nat × UInt64) (writes : List Nat) : Option Process := do
  guard (bound.1 = ImportBind.got)
  let base := ImportGot.install m slide rest bound.2
  let relocated := ImportRebase.applySlide writes slide (ImportRebase.disk rest base slide)
  let z ← relocated (dataBase+216)
  let c ← relocated (dataBase+576)
  return store (store (ImportLink.initial rest base slide) (slide+dataBase+216) z)
    (slide+dataBase+576) c

def load (rest : Completion) (m : Process) (slide cache : Nat) : Option Process := do
  let bound ← ImportBind.resolve (lookup cache)
  let writes ← ImportRebase.replay ImportRebase.program
  place rest m slide bound writes

private theorem initialized (rest : Completion) (m : Process) (b : UInt64) (xs : List Nat)
    (helpers : ImportRebase.Helpers xs) (room : slide+dataBase+0x80000 ≤ 2^64) :
    place rest m slide (ImportBind.got,b) xs = some (image m slide rest b empty) := by
  obtain ⟨zero,copy⟩ := helpers rest (ImportGot.install m slide rest b) slide room
  simp only [place,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,Option.bind_some,
    zero,copy]
  rfl

theorem loaded (rest : Completion) (m : Process) (v : Valid slide cache) :
    load rest m slide cache = some (image m slide rest (binder cache) empty) := by
  obtain ⟨xs,ok,_,_,_,helpers⟩ := ImportRebase.checked.result
  simp only [load,ordinary,ok,Option.bind_eq_bind,Option.bind_some]
  exact initialized rest m _ _ helpers v.data

theorem slots {m : Process} (h : Mapped m slide) (v : Valid slide cache)
    (rest : Completion) (t : Targets) :
    Slots (image m slide rest (binder cache) t) slide t :=
  ImportLink.slots rest (ImportGot.mapped h.1.1.1.1 rest _) v.exec v.data t

theorem read (m : Process) (v : Valid slide cache) (rest : Completion) (t : Targets) :
    ContextLink.read64 (image m slide rest (binder cache) t) (slide+ImportBind.got) =
      some (dyld cache+0x3a10) :=
  (ImportGot.survives m slide rest _ rest t).trans (congrArg some (binderFits v))

structure Checked : Prop where
  executable : ImportBind.Checked
  rebases : ImportRebase.Checked
  provider : ImportProvider.Checked
  segment : ImportGot.Checked
  stack : ImportStack.Checked
  shared : SameCapture
  resolve : ∀ cache k, lookup cache ((name k).toList.map Char.toNat) = some (address cache k)
  start : ∀ {slide cache m}, Mapped m slide → Valid slide cache → ∀ rest,
    let q := image m slide rest (binder cache) empty
    load rest m slide cache = some q ∧ Mapped q slide ∧ Slots q slide empty ∧
    ContextLink.read64 q (slide+ImportBind.got) = some (dyld cache+0x3a10)

theorem checked : Checked :=
  ⟨ImportBind.checked,ImportRebase.checked,ImportProvider.checked,ImportGot.checked,
    ImportStack.checked,same,names,fun h v rest =>
      ⟨loaded rest _ v,ImportStack.mapped h _ _ _,slots h v _ _,read _ v rest _⟩⟩

end
end Fastpq.Security.ImportLoader
