import FastpqImportLink
import FastpqImportProviderData

/-! Search the arm64e shared cache's retained export nodes in libSystem
re-export order. The capture supplies the ordered dependency prefixes and
complete nodes visited for these names. A missing node fails the search
and cannot stand for a negative answer. Image selection and mapping are
inputs. Interposition, binding policy and library execution are separate. -/
namespace Fastpq.Security.ImportProvider
open ImportProviderData (Image system reexports dependencies)
set_option maxRecDepth 16384
set_option maxHeartbeats 1200000

abbrev Bytes := List Nat

def ascii (s : String) := s.toList.map Char.toNat

def le : Nat → Bytes → Nat
  | 0,_ | _,[] => 0
  | n+1,b::bs => b + 256*le n bs

def field (bs : Bytes) (i : Nat) := le 4 (bs.drop i)

def uleb : Nat → Bytes → Option (Nat × Bytes)
  | 0,_ | _,[] => none
  | n+1,b::bs => do
    if b < 128 then return (b,bs)
    guard (b < 256)
    let (v,rest) ← uleb n bs
    return (b-128+128*v,rest)

def stringZ (bs : Bytes) : Option (Bytes × Bytes) := do
  let k := bs.takeWhile (· != 0)
  let 0::rest := bs.drop k.length | none
  return (k,rest)

/-- The nested option distinguishes malformed encodings from a complete
fanout with no matching edge. The rows use the first matching edge. -/
def edges (name : Bytes) : Nat → Bytes → Option (Option (Nat × Bytes))
  | 0,bs => if bs.isEmpty then some none else none
  | n+1,bs => do
    let (label,next) ← stringZ bs
    guard (!label.isEmpty)
    let (child,rest) ← uleb 5 next
    if name.take label.length == label then
      return some (child,name.drop label.length)
    edges name n rest

def walk (img : Image) : Nat → Nat → Bytes → Option Bytes
  | 0,_,_ => none
  | n+1,pos,name => do
    let (_,row) ← img.rows.find? (fun pair => pair.1 == pos)
    guard (pos+row.length ≤ field img.exports 12)
    let (size,rest) ← uleb 5 row
    let count::tail := rest.drop size | none
    if name.isEmpty then return rest.take size
    let some (child,key) ← edges name count tail | return []
    walk img n child key

def search (img : Image) (name : Bytes) : Option Bytes := do
  guard (img.header.take 16 == [207,250,237,254,12,0,0,1,2,0,0,128,6,0,0,0])
  guard (img.exports.take 8 == [51,0,0,128,16,0,0,0])
  walk img (name.length+1) 0 name

/-- Prefix of LC_REEXPORT_DYLIB commands. A member must have the
MH_NO_REEXPORTED_DYLIBS flag before its direct trie can settle a miss. -/
def dependency (cmd : Bytes) (op : Nat) : Option Bytes := do
  guard (field cmd 0 == op && field cmd 4 == cmd.length)
  let (key,_) ← stringZ (cmd.drop (field cmd 8))
  return key

def first (name : Bytes) : List (Bytes × Image) → Option (String × Bytes)
  | [] => none
  | (cmd,img)::tail => do
    let path ← dependency cmd 0x8000001f
    guard (path == ascii img.path)
    guard (field img.header 24 / 2^20 % 2 == 1)
    let t ← search img name
    if t.isEmpty then first name tail else return (img.path,t)

def provider (name : Bytes) : Option (String × Bytes) := do
  guard (system.path == "/usr/lib/libSystem.B.dylib")
  guard (field system.header 24 / 2^20 % 2 == 0)
  let [] ← search system name | none
  first name reexports

def extent (img : Image) := le 8 (img.text.drop 32)

def codeStart (img : Image) := le 8 (img.code.drop 32) - le 8 (img.text.drop 24)
def codeEnd (img : Image) := codeStart img + le 8 (img.code.drop 40)

def executable (img : Image) : Bool :=
  field img.text 0 == 25 && (img.text.drop 8).take 7 == ascii "__TEXT" ++ [0] &&
  field img.text 60 == 5 && img.code.take 7 == ascii "__text" ++ [0] &&
  (img.code.drop 16).take 7 == ascii "__TEXT" ++ [0] && field img.code 64 == 0x80000400 &&
  le 8 (img.text.drop 24) ≤ le 8 (img.code.drop 32) && codeEnd img ≤ extent img

def direct (img : Image) (terminal : Bytes) : Option Nat := do
  let (0,payload) ← uleb 5 terminal | none
  let (value,[]) ← uleb 10 payload | none
  guard (executable img && value % 4 == 0 && codeStart img ≤ value && value+4 ≤ codeEnd img)
  return value

inductive Library where
  | platform | dyld
  deriving DecidableEq, Repr

/-- An ordinary export supplies an image-relative address. A re-export
supplies a one-based dependency ordinal and an alternate symbol name. -/
def destination (name : Bytes) : Option (Library × Nat) := do
  let (path,term) ← provider name
  if path == ImportProviderData.dyld.path then
    return (.dyld, ← direct ImportProviderData.dyld term)
  guard (path == ImportProviderData.libc.path)
  let (8,payload) ← uleb 5 term | none
  let (ord,rest) ← uleb 5 payload
  guard (ord > 0)
  let (aliasName,[]) ← stringZ rest | none
  let cmd ← dependencies[ord-1]?
  let lib ← dependency cmd 12
  let image := ImportProviderData.platform
  guard (lib == ascii image.path)
  let symbol ← search image aliasName
  return (.platform, ← direct image symbol)

def lookup (platform dyld : Nat) (name : Bytes) : Option UInt64 :=
  (destination name).map fun (p,off) => ((if p = .platform then platform else dyld)+off).toUInt64

def zero := ascii "_bzero"
def copy := ascii "_memcpy"
def binder := ascii "dyld_stub_binder"

def Winners : Prop :=
  provider zero = some ("/usr/lib/system/libsystem_c.dylib",
    [8,6] ++ ascii "__platform_bzero" ++ [0]) ∧
  provider copy = some ("/usr/lib/system/libsystem_c.dylib",
    [8,6] ++ ascii "__platform_memmove" ++ [0]) ∧
  provider binder = some ("/usr/lib/system/libdyld.dylib",[0,144,116]) ∧
  dependency dependencies[5]! 12 = some (ascii "/usr/lib/system/libsystem_platform.dylib")

theorem winners : Winners := ⟨rfl,rfl,rfl,rfl⟩

theorem paths :
    destination zero = some (.platform,0x3a30) ∧
    destination copy = some (.platform,0x3d60) ∧
    destination binder = some (.dyld,0x3a10) := by
  unfold destination
  rw [winners.1,winners.2.1,winners.2.2.1]
  exact ⟨rfl,rfl,rfl⟩

theorem resolved (platform dyld : Nat) :
    lookup platform dyld zero = some (platform+0x3a30).toUInt64 ∧
    lookup platform dyld copy = some (platform+0x3d60).toUInt64 ∧
    lookup platform dyld binder = some (dyld+0x3a10).toUInt64 := by
  simp only [lookup,paths.1,paths.2.1,paths.2.2,Option.map_some]
  exact ⟨rfl,rfl,rfl⟩

def Valid (platform dyld : Nat) : Prop :=
  platform%4 = 0 ∧ dyld%4 = 0 ∧ platform+0x9554 ≤ 2^64 ∧ dyld+0x27d24 ≤ 2^64

def Extents : Prop :=
  executable ImportProviderData.platform = true ∧
    codeStart ImportProviderData.platform = 0x920 ∧
    codeEnd ImportProviderData.platform = 0x86c8 ∧
    extent ImportProviderData.platform = 0x9554 ∧
  executable ImportProviderData.dyld = true ∧
    codeStart ImportProviderData.dyld = 0x1c90 ∧
    codeEnd ImportProviderData.dyld = 0x21d74 ∧
    extent ImportProviderData.dyld = 0x27d24

theorem extents : Extents := ⟨rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl⟩

def Entry (answer : Option UInt64) (img : Image) (base off : Nat) : Prop :=
  answer.map UInt64.toNat = some (base+off) ∧ executable img = true ∧
  (base+off)%4 = 0 ∧ base+codeStart img ≤ base+off ∧
  base+off+4 ≤ base+codeEnd img ∧ base+codeEnd img ≤ base+extent img ∧
  base+extent img ≤ 2^64

def Entries (platform dyld : Nat) : Prop :=
  Entry (lookup platform dyld zero) ImportProviderData.platform platform 0x3a30 ∧
  Entry (lookup platform dyld copy) ImportProviderData.platform platform 0x3d60 ∧
  Entry (lookup platform dyld binder) ImportProviderData.dyld dyld 0x3a10

theorem bounded {platform dyld : Nat} (h : Valid platform dyld) : Entries platform dyld := by
  obtain ⟨p,d,a,b⟩ := h
  obtain ⟨px,lo,hi,e,dx,l,u,f⟩ := extents
  obtain ⟨z,c,r⟩ := resolved platform dyld
  simp only [Entries,Entry,z,c,r,Option.map_some,Nat.toUInt64,UInt64.toNat_ofNat',
    px,lo,hi,e,dx,l,u,f,Option.some.injEq]
  refine ⟨⟨Nat.mod_eq_of_lt (by omega),trivial,by omega,by omega,by omega,by omega,a⟩,
    ⟨Nat.mod_eq_of_lt (by omega),trivial,by omega,by omega,by omega,by omega,a⟩,
    ⟨Nat.mod_eq_of_lt (by omega),trivial,by omega,by omega,by omega,by omega,b⟩⟩

/-- The shared-cache image addresses in the retained __TEXT commands.
A common aligned slide leaves the two executable segments disjoint. -/
def base (img : Image) := le 8 (img.text.drop 24)

def Shared (slide : Nat) : Prop :=
  let p := slide+base ImportProviderData.platform
  let d := slide+base ImportProviderData.dyld
  d+extent ImportProviderData.dyld ≤ p ∧ Valid p d ∧ Entries p d

theorem shared (slide : Nat) (aligned : slide%4096 = 0)
    (room : slide+0x1855e7000+0x9554 ≤ 2^64) : Shared slide := by
  have p : base ImportProviderData.platform = 0x1855e7000 := rfl
  have d : base ImportProviderData.dyld = 0x18045f000 := rfl
  have e : extent ImportProviderData.dyld = 0x27d24 := rfl
  simp only [Shared,p,d,e]
  have valid : Valid (slide+0x1855e7000) (slide+0x18045f000) := by unfold Valid; omega
  exact ⟨by omega,valid,bounded valid⟩

structure Checked : Prop where
  ordered : Winners
  segments : Extents
  exports : ∀ platform dyld,
    lookup platform dyld zero = some (platform+0x3a30).toUInt64 ∧
    lookup platform dyld copy = some (platform+0x3d60).toUInt64 ∧
    lookup platform dyld binder = some (dyld+0x3a10).toUInt64
  located : ∀ {platform dyld}, Valid platform dyld → Entries platform dyld
  cache : ∀ slide, slide%4096 = 0 → slide+0x1855e7000+0x9554 ≤ 2^64 → Shared slide

theorem checked : Checked := ⟨winners,extents,resolved,bounded,shared⟩

end Fastpq.Security.ImportProvider
