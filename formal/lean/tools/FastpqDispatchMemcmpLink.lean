import FastpqDispatchMemcmpWords
import FastpqPlatformLink

/-! Follow the _memcmp re-export and place the retained literal and text.
The comparison uses three more export nodes than the SHA-512 imports.
A missing edge is distinguishable from a missing node. The original
sixteen image descriptions and ordered dependency prefix are shared.

TODO: derive image selection, cache placement, interposition policy and
the host page mappings from a full loader execution. -/

-- Rust: crates/iroha_crypto/src/hash.rs::impl<T> PartialEq for HashOf<T>
namespace Fastpq.Security.DispatchMemcmpLink
open DispatchMemcmpWords
open ImportProviderData (Image libc dependencies system reexports)
open ImportProvider (ascii dependency search direct first field uleb stringZ)
open IteratorMapping (Cell Process readX readR fetch combine)
open ImportLoader (platform)
open PlatformLink (Block put cell byte)
set_option maxRecDepth 16384
set_option maxHeartbeats 1350000

def cRows : List (Nat × List Nat) :=
  [(12744,[20,8,6,95,95,112,108,97,116,102,111,114,109,95,109,101,109,99,109,112,0,0])]
def pRows : List (Nat × List Nat) :=
  [(1464,[3,0,240,34,1,95,122,101,114,111,95,97,108,105,103,110,101,100,56,0,178,11]),
   (1486,[0,3,99,112,121,0,167,11,104,114,0,173,11,109,112,0,184,11])]

def extra (img : Image) (rows : List (Nat × List Nat)) : Image :=
  {img with rows := img.rows ++ rows}

def providerList := reexports.map fun e =>
  (e.1, if e.2.path = libc.path then extra e.2 cRows else e.2)

def provider (name : List Nat) : Option (String × List Nat) := do
  guard (system.path == "/usr/lib/libSystem.B.dylib")
  guard (field system.header 24 / 2^20 % 2 == 0)
  let [] ← search system name | none
  first name providerList

def resolve (name : List Nat) : Option Nat := do
  let (owner,term) ← provider name
  guard (owner == libc.path)
  let (8,tail) ← uleb 5 term | none
  let (ordinal,rest) ← uleb 5 tail
  guard (ordinal > 0)
  let (symbol,[]) ← stringZ rest | none
  let cmd ← dependencies[ordinal-1]?
  let path ← dependency cmd 12
  let image := extra ImportProviderData.platform pRows
  guard (path == ascii image.path)
  direct image (← search image symbol)

def name := ascii "_memcmp"

theorem aliasPath :
    provider name = some ("/usr/lib/system/libsystem_c.dylib",
      [8,6] ++ ascii "__platform_memcmp" ++ [0]) := by rfl

theorem target : resolve name = some offset := by
  unfold resolve
  rw [aliasPath]
  rfl

theorem coverage :
    (libc.rows ++ cRows).Pairwise (fun a b => a.1 ≠ b.1) ∧
    (ImportProviderData.platform.rows ++ pRows).Pairwise (fun a b => a.1 ≠ b.1) ∧
    ImportProvider.codeStart ImportProviderData.platform = textStart ∧
    ImportProvider.codeEnd ImportProviderData.platform = textEnd ∧
    textStart + 16 ≤ offset ∧ offset + 4*code.length ≤ textEnd ∧
    literal.length = 16 ∧ code.length = 35 := by decide +kernel

def entry (slide : Nat) := platform slide + offset

structure Valid (slide : Nat) : Prop where
  pages : slide % 4096 = 0
  room : slide+0x1855e7000+0x9554 ≤ 2^64

def lookup (slide : Nat) (key : List Nat) :=
  (resolve key).map fun value => (platform slide + value).toUInt64

theorem address {slide : Nat} (v : Valid slide) :
    (lookup slide name).map UInt64.toNat = some (entry slide) ∧
    entry slide % 4 = 0 ∧ platform slide ≤ entry slide-16 ∧
    entry slide+140 ≤ platform slide+0x9554 ∧ platform slide+0x9554 ≤ 2^64 := by
  obtain ⟨align,_,room,_⟩ := (ImportProvider.shared slide v.pages v.room).2.1
  change platform slide % 4 = 0 at align
  change platform slide+0x9554 ≤ 2^64 at room
  simp only [lookup,target,Option.map_some,Nat.toUInt64,UInt64.toNat_ofNat',
    entry,offset,Option.some.injEq]
  exact ⟨Nat.mod_eq_of_lt (by omega),by omega,by omega,by omega,room⟩

/-- Byte placement at a dynamic address. The reader always fetches from
the process, including the PC-relative data load on the mismatch path. -/
def place (m : Process) (slide : Nat) : Process :=
  let pc := entry slide
  let data : Process := fun p =>
    if pc-16 ≤ p ∧ p < pc then some ⟨(literal[p-(pc-16)]?.getD 0).toUInt8,5,none⟩
    else m p
  put data pc code

structure Mapped (m : Process) (slide : Nat) : Prop where
  body : Block m (entry slide) code
  ramp : ∀ i, i < 16 → m (entry slide-16+i) = some ⟨i.toUInt8,5,none⟩

variable {m : Process} {slide : Nat}

theorem mapped (prior : Process) (v : Valid slide) : Mapped (place prior slide) slide := by
  obtain ⟨_,a,_,hi,room⟩ := address v
  have len : code.length = 35 := rfl
  have lo : 16 ≤ entry slide := by unfold entry offset; omega
  refine ⟨⟨a,by omega,?_⟩,?_⟩
  · intro j hj
    simp only [place,put,show entry slide ≤ entry slide+j ∧
      entry slide+j < entry slide+4*code.length by omega,and_self,↓reduceIte,Nat.add_sub_cancel_left]
  · intro i h
    have val : literal[i]?.getD 0 = i :=
      (by decide +kernel : ∀ k : Fin 16, literal[k.val]?.getD 0 = k.val) ⟨i,h⟩
    simp only [place,put,show ¬(entry slide ≤ entry slide-16+i ∧
        entry slide-16+i < entry slide+4*code.length) by omega,
      show entry slide-16 ≤ entry slide-16+i ∧ entry slide-16+i < entry slide by omega,
      and_self,↓reduceIte,Nat.add_sub_cancel_left,val]

theorem outside (prior : Process) (slide p : Nat)
    (sep : p < entry slide-16 ∨ entry slide+140 ≤ p) :
    place prior slide p = prior p := by
  simp only [place,put,show code.length = 35 from rfl]
  split <;> first | omega | split <;> first | omega | rfl

theorem retained {n : Process} (h : Mapped m slide)
    (same : ∀ p c, m p = some c → IteratorMapping.writable c.perm = false → n p = m p) :
    Mapped n slide := by
  refine ⟨⟨h.body.align,h.body.limit,?_⟩,?_⟩
  · intro j hj
    rw [same _ _ (h.body.cells j hj) (by simp [cell,IteratorMapping.writable]),h.body.cells j hj]
  · intro i hi
    rw [same _ _ (h.ramp i hi) (by simp [IteratorMapping.writable]),h.ramp i hi]

/-- Executable fetch for any little-endian instruction block, also
used by the caller and its linker stub. -/
theorem fetched {pc : Nat} {ws : List Nat} (h : Block m pc ws)
    {i w : Nat} (hit : ws[i]? = some w) (limit : w < 2^32) :
    fetch m (pc+4*i) = some w := by
  have lt := (List.getElem?_eq_some_iff.mp hit).choose
  have atByte (k : Nat) (hk : k < 4) :
      readX m (pc+4*i+k) = some (byte w k).toNat := by
    rw [Nat.add_assoc,readX,h.cells _ (by omega)]
    simp only [cell,show (4*i+k)/4 = i by omega,hit,Option.getD_some,byte,
      show (4*i+k)%4 = k%4 by omega,Option.bind_eq_bind,Option.bind_some,
      show IteratorMapping.executable 5 = true by decide,↓reduceIte]
  have head : readX m (pc+4*i) = some (byte w 0).toNat := atByte 0 (by decide)
  have ok : (pc+4*i)%4 = 0 ∧ pc+4*i+4 ≤ 2^64 := by have := h.align; have := h.limit; omega
  simp only [fetch,ok,and_self,↓reduceIte]
  rw [head,atByte 1 (by decide),atByte 2 (by decide),atByte 3 (by decide)]
  simp only [combine,Option.bind_eq_bind,Option.bind_some,Option.pure_def,byte,
    Nat.toUInt8,UInt8.toNat_ofNat',Nat.div_one,Nat.reduceMod,Nat.reducePow]
  congr 1
  omega

theorem instruction (h : Mapped m slide) (i : Nat) (lt : i < 35) :
    fetch m (entry slide+4*i) = code[i]? := by
  have ix : i < code.length := lt
  rw [List.getElem?_eq_getElem ix]
  exact fetched h.body (List.getElem?_eq_getElem ix)
    ((by decide +kernel : ∀ w ∈ code, w < 2^32) _ (List.getElem_mem ix))

theorem lane (h : Mapped m slide) (i : Nat) (lt : i < 16) :
    readR m (entry slide-16+i) = literal[i]? := by
  rw [readR,h.ramp i lt]
  exact (by decide +kernel : ∀ k : Fin 16,
    (do let c ← some (Cell.mk k.val.toUInt8 5 none)
        if IteratorMapping.readable c.perm then some c.value.toNat else none) = literal[k.val]?) ⟨i,lt⟩

#print axioms aliasPath
#print axioms target
#print axioms coverage
#print axioms address
#print axioms mapped
#print axioms outside
#print axioms retained
#print axioms fetched
#print axioms instruction
#print axioms lane
end Fastpq.Security.DispatchMemcmpLink
