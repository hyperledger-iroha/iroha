import FastpqDeployArchiveObject
import FastpqDeployObjectRead
import FastpqDeployRelinkResolve

/-! Tie the BSD index to the Mach-O symbol, then use only the entry PC,
fetched instructions and raw archive as inputs to the relink. The byte
certificate constrains the inspected archive regions separately. -/
namespace Fastpq.Security.DeployObject
open WideStack (Stack)
open DeployArchiveObject (member archiveSize memberSize)
open DeployRelink (object records linkAt recover symbol shift resolve Targets)
set_option maxRecDepth 40000
set_option maxHeartbeats 2200000

def certify (size : Nat) (lib : Stack) :=
  DeployArchiveObject.check size lib && check (member lib)

def extract (size : Nat) (lib : Stack) : Option Body := do
  let h ← DeployArchiveObject.select size lib
  read h.size (fun i => lib (h.start+i))

def rerun (pc : Nat) (linked : List Nat) (size : Nat) (lib : Stack) :
    Option (List Nat) := do
  let (ws,rows) ← extract size lib
  linkAt pc (recover pc rows linked) ws rows

theorem inhabited (other : Stack) :
    ∃ lib, certify archiveSize lib = true ∧ member lib = DeployFile.overlay other regions := by
  obtain ⟨lib,cert,part⟩ := DeployArchiveObject.realize (DeployFile.overlay other regions)
  refine ⟨lib,?_,part⟩
  rw [certify,cert,part,realized]; rfl

/-- The archive and object refer to the same mangled name. The selected
symbols give file offsets for the four 16-byte initializer vectors and
the 32-byte scalar order. The table covers exactly the nine references. -/
theorem identities :
    DeployArchiveObject.verifier = ascii verify.name ∧
    layout.strings + layout.extent = memberSize ∧
    layout.code.off + verify.value - layout.code.addr = 23656 ∧
    limit.value - verify.value = 23288 ∧
    [sym16,sym17,sym18,sym19].map (fun s =>
      layout.vectors.off + s.value - layout.vectors.addr) = [48936,48952,48968,48984] ∧
    layout.constants.off + sym20.value - layout.constants.addr = 49208 ∧
    (records.map symbol).eraseDups = [sym79,sym80,sym72,sym73,sym19,sym18,sym17,sym16,sym20].map Symbol.index := by
  refine ⟨by decide,ordered.2.2.2.2.2.2,rfl,rfl,rfl,rfl,?_⟩
  rw [DeployRelink.symbols]
  rfl

structure Source (size : Nat) (lib : Stack) : Prop where
  selected : DeployArchiveObject.Selected size lib
  raw : Raw (member lib)
  spelling : DeployArchiveObject.verifier = ascii verify.name
  within : layout.strings + layout.extent = memberSize
  start : layout.code.off + verify.value - layout.code.addr = 23656
  extent : limit.value - verify.value = 23288
  vectors : [sym16,sym17,sym18,sym19].map (fun s =>
    layout.vectors.off + s.value - layout.vectors.addr) = [48936,48952,48968,48984]
  modulus : layout.constants.off + sym20.value - layout.constants.addr = 49208
  domain : ∀ i, i ∈ references.map Symbol.index ↔ i ∈ records.map symbol
  body : extract size lib = some (object,records)

theorem source {size lib} (ok : certify size lib = true) : Source size lib := by
  rw [certify,Bool.and_eq_true] at ok
  obtain ⟨archive,contents⟩ := ok
  have a := DeployArchiveObject.selected archive
  have b := raw contents
  obtain ⟨n,x,y,z,v,w,d⟩ := identities
  refine ⟨a,b,n,x,y,z,v,w,?_,?_⟩
  · intro i
    rw [← List.mem_eraseDups (l := records.map symbol),d]
    simp only [references,List.map_cons,List.map_nil,List.mem_cons,List.not_mem_nil,or_false]
    simp only [or_comm,or_left_comm]
  simp only [extract,a.run,Option.bind_eq_bind,Option.bind_some]
  exact b.readback

/-- Uniqueness is confined to referenced symbols. Unrelated definitions,
input outside the checked regions and unused symbol values stay free. -/
structure Connected (slide pc : Nat) (fetched : Option (List Nat)) : Prop where
  realizable : ∀ other, ∃ lib, certify archiveSize lib = true ∧
    member lib = DeployFile.overlay other regions
  relink : ∀ size lib, certify size lib = true → Source size lib ∧
    ∃ ws rows out, extract size lib = some (ws,rows) ∧ fetched = some out ∧
      rerun pc out size lib = fetched ∧
      recover pc rows out = shift slide resolve ∧
      (∀ targets input, linkAt pc targets input rows = fetched →
        ∀ i ∈ references.map Symbol.index, targets i = recover pc rows out i)

private theorem fromLink {s pc out}
    (built : linkAt pc (shift s resolve) object records = some out)
    (same : recover pc records out = shift s resolve) : Connected s pc (some out) := by
  refine ⟨inhabited,?_⟩
  intro size lib ok
  have src := source ok
  refine ⟨src,object,records,out,src.body,rfl,?_,same,?_⟩
  · simp only [rerun,src.body,Option.bind_eq_bind,Option.bind_some]
    exact DeployRelink.relinked built
  · intro targets input link i mem
    rw [src.domain] at mem
    rw [same]
    exact DeployRelink.unique (DeployRelink.decoded link) (DeployRelink.decoded built) mem

theorem connected {s pc fetched} (page : s % 16384 = 0) (fit : s + 0x118d08000 ≤ 2^64)
    (atEntry : pc = s + DeployReloc.entry) (rd : fetched = some DeployReloc.body) :
    Connected s pc fetched := by
  rw [atEntry,rd]
  exact fromLink (DeployRelink.slid page fit) (DeployRelink.deployed page fit)

#print axioms inhabited
#print axioms identities
#print axioms source
#print axioms connected
end Fastpq.Security.DeployObject
