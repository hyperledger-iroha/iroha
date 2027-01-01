import FastpqPayloadLinked
import FastpqDispatchMemcmpProcess

/-! The daemon's comparison island, indirect stub and lazy helper.
Only the island is in the ordinary code section. The other instruction
fetches use the enclosing executable segment. The helper's third word
is literal data, and the initial pointer is read from the disk. -/
namespace Fastpq.Security.AuthorityNative.Binding
open DeployMach (image)
open DeployFile (instructions encode)
open WideStack (Stack get)
open DecoderRefinement (writeLE little)
open DeployConsumer (Image)
set_option maxRecDepth 32768
set_option maxHeartbeats 4000000

def stub : List Nat := [0xf002ef70,0xf9427610,0xd61f0200]
def helper : List Nat := [0x18000050,0x17fffe22,0xdcd]
def original (disk : Stack) := get disk (image.data.off+(0x117e8c4e8-image.data.vm)) 8

private def bytes (disk : Stack) (p : Nat) (ws : List Nat) : Bool :=
  get disk (image.text.off+(p-image.text.vm)) (encode ws).length == encode ws

def check (disk : Stack) : Bool :=
  DeployFlow.Normal.HashReturn.check disk &&
    DeployVerify.contents disk 0x10f820a48 [0x14a1f522] &&
    bytes disk 0x11209ded0 stub && bytes disk 0x11209ebf0 helper &&
    original disk == writeLE 8 0x11209ebf0

variable {s h : Nat} {disk m : Stack}

theorem base (ok : check disk = true) : DeployFlow.Normal.HashReturn.check disk = true := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ok.1.1.1.1

private theorem wordsAt (img : Image disk m h s) {p : Nat} {ws : List Nat}
    (ok : bytes disk p ws = true) (lo : image.text.vm ≤ p)
    (hi : p+4*ws.length ≤ image.text.vm+image.text.size) :
    get m (s+p) (encode ws).length = encode ws := by
  refine Eq.trans ?_ (eq_of_beq ok)
  apply List.map_congr_left
  intro i r
  have bound := List.mem_range.mp r
  rw [DeployFile.width] at bound
  refine (img.text (s+p+i) (by omega) (by omega)).trans ?_
  exact congrArg disk (by omega)

private theorem executable (img : Image disk m h s) {p : Nat} {ws : List Nat}
    (ok : bytes disk p ws = true) (lo : image.text.vm ≤ p)
    (hi : p+4*ws.length ≤ image.text.vm+image.text.size)
    (al : p%4 = 0) (all : ∀ w ∈ ws, w < 2^32) (n : Nat)
    (count : n ≤ ws.length) : instructions m s (s+p) n = some (ws.take n) := by
  apply DeployFile.sequence _ _ count
  intro i lt
  have top : image.text.vm+image.text.size ≤ DeployMach.endVM := by decide
  have width := all _ (List.getElem_mem lt)
  have := img.layout.page
  have fit : s+DeployMach.endVM ≤ 2^64 := img.layout.fits
  rw [DeployFile.fetch,DeployStrictExit.selected ⟨rfl,by omega,by omega,by omega,by omega⟩,
    DeployFile.slice (wordsAt img ok lo hi) _ _ (by rw [DeployFile.width];omega),
    DeployFile.extraction ws i lt,DeployFile.decode _ width]

structure Fetched (m : Stack) (s : Nat) : Prop where
  jump : instructions m s (s+0x10f820a48) 1 = some [0x14a1f522]
  code : instructions m s (s+0x11209ded0) 3 = some stub
  cold : instructions m s (s+0x11209ebf0) 2 = some [0x18000050,0x17fffe22]
  index : little (get m (s+0x11209ebf0+8) 4) = 0xdcd
  binder : instructions m s (s+0x11209e47c) 6 = some DeployBind.common

theorem fetched (ok : check disk = true) (img : Image disk m h s) : Fetched m s := by
  have bind := DeployAdmission.base (DeployFlow.Normal.base
    (DeployFlow.Normal.Copy.base (DeployFlow.Normal.HashReturn.base (base ok)).2))
  have shared := (DeployBind.fetched bind img.text img.layout.page img.layout.fits).shared
  simp only [check,Bool.and_eq_true_iff] at ok
  refine ⟨DeployVerify.readCode img (by decide) (by decide) (by decide) ok.1.1.1.2,
    executable img ok.1.1.2 (by decide) (by decide) rfl (by decide) 3 (by decide),
    executable img ok.1.2 (by decide) (by decide) rfl (by decide) 2 (by decide),?_,shared⟩
  rw [DeployFile.slice (wordsAt img ok.1.2 (by decide) (by decide)) _ _ (by decide)]
  rfl

theorem raw (ok : check disk = true) :
    little (original disk) = 0x11209ebf0 := by
  rw [eq_of_beq (Bool.and_eq_true_iff.mp ok).2]
  rfl

theorem inputs (img : Image disk m h s) :
    DeployFile.prefixBytes disk = DeployMach.header ∧
    get disk image.lazyBind.1 DeployMachFix.lazyBindBytes.length = DeployMachFix.lazyBindBytes := by
  obtain ⟨_,head,streams⟩ := DeployFile.observed (Bool.and_eq_true_iff.mp img.accepted).1
  exact ⟨DeployFile.prefix_eq head,streams (image.lazyBind.1,DeployMachFix.lazyBindBytes)
    (.tail _ (.tail _ (.head _)))⟩

theorem record : DeployBind.lazyAt 0xdcd DeployMachFix.lazyBytes =
    some ⟨0x117e8c4e8,2,DispatchMemcmpLink.name⟩ ∧
    DeployMachFix.pinned.later[157]? = some 0x117e8c4e8 := by decide +kernel

#print axioms base
#print axioms fetched
#print axioms raw
#print axioms inputs
#print axioms record
end Fastpq.Security.AuthorityNative.Binding
