import FastpqDeployObjectFile

/-! Resolve the verifier definition, the next text definition and all
nine symbols used by the verifier. A name is checked with its NUL at
the string offset in the member's actual nlist_64 record. -/
namespace Fastpq.Security.DeployObject
open NoritoProof (Bytes)
open WideStack (Stack get)
open DecoderRefinement (writeLE)
open DeployFile (Regions)
set_option maxRecDepth 20000
set_option maxHeartbeats 1500000

structure Symbol where
  index : Nat
  strx : Nat
  kind : Nat
  sectionId : Nat
  desc : Nat
  value : Nat
  name : String

def verify : Symbol :=
  ⟨36,21,31,1,0,22848,
    "__RNvMs0_NtNtCsjPcASPCj4je_8graviola3mid7ed25519NtB5_12VerifyingKey6verify"⟩
def limit : Symbol :=
  ⟨37,6695,31,1,1024,46136,
    "__RNvMs5_NtCs8Hh7wWMBHrQ_5alloc7raw_vecNtB5_11RawVecInner11finish_growCsjPcASPCj4je_8graviola.llvm.3907955374513687561"⟩
def sym16 : Symbol :=
  ⟨16,6862,14,2,0,48128,
    "lCPI9_0"⟩
def sym17 : Symbol :=
  ⟨17,6537,14,2,0,48144,
    "lCPI9_1"⟩
def sym18 : Symbol :=
  ⟨18,6465,14,2,0,48160,
    "lCPI9_2"⟩
def sym19 : Symbol :=
  ⟨19,6326,14,2,0,48176,
    "lCPI9_3"⟩
def sym20 : Symbol :=
  ⟨20,6174,14,4,0,48400,
    "l_anon.f2b67bb3e3bea32ac6b034074884b4e9.6"⟩
def sym72 : Symbol :=
  ⟨72,6065,1,0,0,0,
    "__RNvMNtNtNtCsjPcASPCj4je_8graviola3low7generic9blockwiseINtB2_9BlockwiseKj80_E18md_pad_with_lengthB8_"⟩
def sym73 : Symbol :=
  ⟨73,1231,1,0,0,0,
    "__RNvMs0_NtNtCsjPcASPCj4je_8graviola3mid4sha2NtB5_13Sha512Context6update"⟩
def sym79 : Symbol :=
  ⟨79,280,1,0,0,0,
    "__RNvNtNtNtCsjPcASPCj4je_8graviola3low7aarch6428edwards25519_scalarmuldouble41edwards25519_scalarmuldouble_alt_constant"⟩
def sym80 : Symbol :=
  ⟨80,447,1,0,0,0,
    "__RNvNtNtNtCsjPcASPCj4je_8graviola3low7generic6sha51222sha512_compress_blocks"⟩

def references := [sym16,sym17,sym18,sym19,sym20,sym72,sym73,sym79,sym80]
def anchors := [sym16,sym17,sym18,sym19,sym20,verify,limit,sym72,sym73,sym79,sym80]
def names := [verify,sym79,sym80,sym73,sym72,sym20,sym19,sym18,sym17,limit,sym16]

def entry (s : Symbol) : Nat × Bytes :=
  (layout.symtab + 16*s.index,
    writeLE 4 s.strx ++ writeLE 1 s.kind ++ writeLE 1 s.sectionId ++
    writeLE 2 s.desc ++ writeLE 8 s.value)

def label (s : Symbol) : Nat × Bytes :=
  (layout.strings + s.strx,ascii s.name ++ [0])

def symbolRegions : Regions := anchors.map entry ++ names.map label

def Matches (m : Stack) (rs : Regions) :=
  ∀ item ∈ rs, get m item.1 item.2.length = item.2

def lookup (m : Stack) (x : Layout) (s : Symbol) : Option Nat := do
  guard (s.index < x.symbols)
  let b := get m (x.symtab + 16*s.index) 16
  let offset := field b 0
  let str := ascii s.name ++ [0]
  guard (field b 4 1 = s.kind ∧ field b 5 1 = s.sectionId ∧ field b 6 2 = s.desc)
  guard (offset + str.length ≤ x.extent)
  guard (get m (x.strings + offset) str.length = str)
  return field b 8 8

private def exactEntry (s : Symbol) : Prop :=
  let b := (entry s).2
  s.index < layout.symbols ∧ b.length = 16 ∧ field b 0 = s.strx ∧
    field b 4 1 = s.kind ∧ field b 5 1 = s.sectionId ∧ field b 6 2 = s.desc ∧
    s.strx + (label s).2.length ≤ layout.extent ∧ field b 8 8 = s.value

private instance (s : Symbol) : Decidable (exactEntry s) := by
  unfold exactEntry
  infer_instance

private theorem fields : anchors.all (fun s => decide (exactEntry s)) = true := by
  decide +kernel

private theorem hasName {s : Symbol} (mem : s ∈ anchors) : s ∈ names := by
  simp only [anchors,names,List.mem_cons,List.not_mem_nil,or_false] at mem ⊢
  rcases mem with rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl <;> simp

theorem resolved {m : Stack} (h : Matches m symbolRegions) {s : Symbol} (mem : s ∈ anchors) :
    lookup m layout s = some s.value := by
  have a := h (entry s) (List.mem_append_left _ (List.mem_map_of_mem mem))
  have b := h (label s) (List.mem_append_right _ (List.mem_map_of_mem (hasName mem)))
  obtain ⟨i,len,k,t,sec,d,room,v⟩ := of_decide_eq_true (List.all_eq_true.mp fields s mem)
  rw [len] at a
  change get m (layout.symtab + 16*s.index) 16 = (entry s).2 at a
  change get m (layout.strings + s.strx) (ascii s.name ++ [0]).length = _ at b
  change s.strx + (ascii s.name ++ [0]).length ≤ layout.extent at room
  change get m _ _ = ascii s.name ++ [0] at b
  simp only [lookup,a,k,t,sec,d,b,i,room,v,and_self,guard,↓reduceIte,
    Option.pure_def,Option.bind_eq_bind,Option.bind_some]

/-- The two section definitions supply the half-open verifier interval. -/
def range (m : Stack) (x : Layout) : Option (Nat × Nat) := do
  let first ← lookup m x verify
  let last ← lookup m x limit
  guard (first % 4 = 0 ∧ last % 4 = 0 ∧ x.code.addr ≤ first ∧ first < last ∧
    last ≤ x.code.addr + x.code.size)
  return (first,last)

theorem located {m : Stack} (h : Matches m symbolRegions) :
    range m layout = some (0x5940,0xb438) ∧
    ∀ s ∈ references, lookup m layout s = some s.value := by
  constructor
  · have a := resolved h (s := verify) (by simp [anchors])
    have b := resolved h (s := limit) (by simp [anchors])
    simp only [range,a,b,Option.bind_eq_bind,Option.bind_some]
    rfl
  · intro s mem
    apply resolved h
    simp only [references,anchors,List.mem_cons,List.not_mem_nil,or_false] at mem ⊢
    rcases mem with rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl <;> simp

#print axioms resolved
#print axioms located
end Fastpq.Security.DeployObject
