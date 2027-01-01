import FastpqAuthorityBindingCode

/-! Resolve the lazy record from the original file pointer and compare
its retained export lookup with the indirect target on the hot path.
The current slot contents remain an explicit premise. This does not run
the loader, its binder or the comparison routine. -/
namespace Fastpq.Security.AuthorityNative.Binding
open GuardSave (CPU)
open DeployConsumer (Image)
open DeployService (Locations)
open DeployFile (instructions)
open DeployBind (jump resolveAt)
open ImportProvider (ascii)
open WideStack (Stack get)
open DecoderRefinement (little writeLE)
open DispatchMemcmpLink (entry lookup name)
set_option maxRecDepth 25000
set_option maxHeartbeats 1400000

def via (s : Nat) (a : CPU) : Option Nat := do
  let pc ← jump a.mem s a.pc
  ContextStubs.stub pc (← instructions a.mem s pc 3)

def target (s : Nat) (a : CPU) : Option Nat := do
  let p ← via s a
  return little (get a.mem p 8)

/-- The first component of the result identifies the slid store address.
The second is the provider selected by the retained library lookup. -/
def selected (disk : Stack) (s cache : Nat) (a : CPU) : Option (Nat × Nat) := do
  let t ← resolveAt a.mem s (s+little (original disk))
  let lib ← DeployBind.libraryAt t.request.library (DeployFile.prefixBytes disk)
  guard (lib == ascii "/usr/lib/libSystem.B.dylib")
  let dest ← (lookup cache t.request.name).map UInt64.toNat
  return (s+t.request.slot,dest)

def transfer (s : Nat) (m : Stack) : DeployBind.Transfer :=
  ⟨0xdcd,s+0x117ed2e70,little (get m (s+0x117e88b88) 8),⟨0x117e8c4e8,2,name⟩⟩

variable {disk m : Stack} {s cache h : Nat} {a : CPU}

private theorem chain {α β : Type} {x : Option α} {y : α} {f : α → Option β}
    {out : Option β} (e : x = some y) (rest : f y = out) : x.bind f = out := by
  rw [e]
  exact rest

private theorem island (f : Fetched m s) :
    jump m s (s+0x10f820a48) = some (s+0x11209ded0) := by
  rw [jump,f.jump]
  simp only [Option.bind_eq_bind,Option.bind_some,guard,
    show 0x14a1f522/2^26 = 5 by decide,↓reduceIte,
    GuardControl.shifted s 0x10f820a48 0x14a1f522 (by decide)]
  rfl

theorem route (f : Fetched a.mem s) (page : s%16384 = 0)
    (pc : a.pc = s+0x10f820a48) : via s a = some (s+0x117e8c4e8) := by
  unfold via
  rw [pc]
  refine chain (island f) ?_
  refine chain f.code ?_
  change some (((s+0x11209ded0)/4096+3+4*6011)*4096+1256) = _
  exact congrArg some (by omega)

theorem cold (f : Fetched m s) (page : s%16384 = 0) :
    resolveAt m s (s+0x11209ebf0) = some (transfer s m) := by
  have literal : ContextStubs.literal (s+0x11209ebf0) helper = some (s+0x11209e47c,0xdcd) := by
    rw [← show s+0x11209ebf0+4+4*(0x17fffe22%2^26)-2^28 = s+0x11209e47c by omega]
    rfl
  unfold resolveAt
  refine chain f.cold ?_
  rw [f.index]
  refine chain literal ?_
  refine chain f.binder ?_
  refine chain (DeployBind.addresses page).2.2.2.2 ?_
  refine chain record.1 ?_
  rfl

theorem selected_eq (ok : check disk = true) (loc : Locations s cache)
    (img : Image disk a.mem h s) :
    selected disk s cache a = some (s+0x117e8c4e8,entry cache) := by
  have addr := (DispatchMemcmpLink.address (slide:=cache) ⟨loc.pages,loc.room⟩).1
  unfold selected
  rw [raw ok,(inputs img).1]
  refine chain (cold (fetched ok img) loc.page) ?_
  refine chain DeployBind.records.library ?_
  refine chain (show guard (ascii "/usr/lib/libSystem.B.dylib" ==
    ascii "/usr/lib/libSystem.B.dylib") = (some () : Option Unit) by rfl) ?_
  refine chain addr ?_
  rfl

structure Evidence (s cache : Nat) (a : CPU) : Prop where
  valid : DispatchMemcmpLink.Valid cache
  branch : jump a.mem s a.pc = some (s+0x11209ded0)
  slot : via s a = some (s+0x117e8c4e8)
  lazySlot : DeployMachFix.pinned.later[157]? = some 0x117e8c4e8
  request : resolveAt a.mem s (s+0x11209ebf0) = some (transfer s a.mem)
  symbol : DeployBind.lazyAt 0xdcd DeployMachFix.lazyBytes =
    some ⟨0x117e8c4e8,2,ascii "_memcmp"⟩
  library : DeployBind.libraryAt 2 DeployMach.header = some (ascii "/usr/lib/libSystem.B.dylib")
  address : (lookup cache (ascii "_memcmp")).map UInt64.toNat = some (entry cache)
  fromFile : ∀ {disk : Stack} {h : Nat}, check disk = true → Image disk a.mem h s →
    selected disk s cache a = some (s+0x117e8c4e8,entry cache)

theorem linked (ok : check disk = true) (loc : Locations s cache)
    (img : Image disk a.mem h s) (pc : a.pc = s+0x10f820a48)
    (slot : get a.mem (s+0x117e8c4e8) 8 = writeLE 8 (entry cache)) :
    target s a = some (entry cache) ∧ Evidence s cache a := by
  have f := fetched ok img
  have path := route f loc.page pc
  have valid : DispatchMemcmpLink.Valid cache := ⟨loc.pages,loc.room⟩
  obtain ⟨addr,_,_,hi,room⟩ := DispatchMemcmpLink.address valid
  refine ⟨?_,valid,by rw [pc];exact island f,path,record.2,cold f loc.page,record.1,
    DeployBind.records.library,addr,fun accepted image => selected_eq accepted loc image⟩
  unfold target
  refine chain path ?_
  change some (little (get a.mem (s+0x117e8c4e8) 8)) = _
  rw [slot,CompactFields.little_write 8 (entry cache) (by omega)]

#print axioms route
#print axioms cold
#print axioms selected_eq
#print axioms linked
end Fastpq.Security.AuthorityNative.Binding
