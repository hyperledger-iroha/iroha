import FastpqProcessContinuity

/-! Fixups of the retained arm64 provider. Check a complete file against
the captured commands, text, trie, relocation streams and pointer addends.
Decode its two rebases and two imports. Install the pointers in the byte
map and protect the read-only-after-fixups segment. The proof allows
either deferred or completed binding of the panic stub.

TODO: establish host image selection, reservation, external addresses and
the timing of protection changes from the deployed loader. This interpreter
covers the instruction forms used by this bundle's LC_DYLD_INFO_ONLY. -/
namespace Fastpq.Security.IteratorFixups
open Link.RelocationBytes (Bytes Records field record)
open IteratorMapping (Valid Completion Process Segment load segments writable readable)
open IteratorProcess (store CanStore word)
open MappedSelection (Changes)
set_option maxHeartbeats 950000
set_option maxRecDepth 16384

abbrev File := Array UInt8

-- Additional ranges from the same provider as IteratorExports.file.
def rebaseBytes : Bytes :=
  [17,33,0,81,34,0,81,0]

def bindBytes : Bytes :=
  [17,64,100,121,108,100,95,115,116,117,98,95,98,105,110,100,101,114,0,81,113,24,144,0]

def lazyBytes : Bytes :=
  [114,0,62,64,95,95,82,78,118,78,116,78,116,67,115,51,98,74,69,77,66,88,72,98,
   119,108,95,52,99,111,114,101,57,112,97,110,105,99,107,105,110,103,49,49,112,97,110,105,
   99,95,99,111,110,115,116,50,52,112,97,110,105,99,95,99,111,110,115,116,95,97,100,100,
   95,111,118,101,114,102,108,111,119,0,144,0,0,0,0,0]

def locationBytes : Bytes :=
  [0,7,0,0,0,0,0,0]

def helperBytes : Bytes :=
  [244,6,0,0,0,0,0,0]

def extra : Records :=
  [(49152,rebaseBytes),(49160,bindBytes),(49184,lazyBytes),
   (16384,locationBytes),(32768,helperBytes)]

def raw (data : File) : Completion := fun p => data[p]?.getD 0

def slice (data : File) (p n : Nat) : Bytes :=
  (List.range n).map fun i => (raw data (p+i)).toNat

def accepts (data : File) : Bool :=
  data.size == 50512 && (IteratorExports.file ++ extra).all fun (p,bs) =>
    decide (p+bs.length ≤ data.size) && slice data p bs.length == bs

variable {data : File} {b : Nat} {prior : Process}

theorem checked (ok : accepts data = true) {p : Nat} {bs : Bytes}
    (mem : (p,bs) ∈ IteratorExports.file ++ extra) :
    p+bs.length ≤ data.size ∧ slice data p bs.length = bs := by
  have all := (Bool.and_eq_true_iff.mp ok).2
  have row := List.all_eq_true.mp all _ mem
  simpa using row

private theorem sparse (p : Nat) {rows : Records}
    (ok : ∀ q bs, (q,bs) ∈ rows → slice data q bs.length = bs)
    {x : Nat} (hit : IteratorMapping.sparse p rows = some x) :
    (raw data p).toNat = x := by
  induction rows with
  | nil => contradiction
  | cons row xs ih =>
    rcases row with ⟨q,bs⟩
    rw [IteratorMapping.sparse] at hit
    split at hit
    · rename_i inside
      have eq := ok q bs (.head _)
      rw [← eq] at hit
      simp [slice,show p-q < bs.length by omega,Nat.add_sub_of_le inside.1] at hit
      exact hit
    · exact ih (fun a ys h => ok a ys (.tail _ h)) hit

/-- The prior sparse mapping agrees with the supplied file on all bytes,
including gaps. A valid index never draws on the out-of-bounds default. -/
theorem disk (ok : accepts data = true) (p : Nat) :
    IteratorMapping.disk (raw data) p = raw data p := by
  unfold IteratorMapping.disk
  cases h : IteratorMapping.sparse p IteratorExports.file with
  | none => rfl
  | some x =>
    have eq := sparse (data := data) p
      (fun _ _ mem => (checked ok (List.mem_append_left _ mem)).2) h
    rw [← eq]
    simp

theorem mapped_byte (ok : accepts data = true) (v : Valid b)
    (prior : Process) (i : Nat) (hi : i < 50512) :
    ∃ c, load (raw data) prior b (b+i) = some c ∧
      c.source = some i ∧ data[i]? = some c.value := by
  obtain ⟨c,hit,_,_,src⟩ := IteratorMapping.coverage (raw data) prior v i (by omega)
  simp only [hi,↓reduceIte,disk ok] at src
  have size : data.size = 50512 := by
    exact eq_of_beq (Bool.and_eq_true_iff.mp ok).1
  refine ⟨c,hit,src.1,?_⟩
  rw [src.2,raw,Array.getElem?_eq_getElem (show i < data.size by omega)]
  rfl

/-- Read all dyld program locations from the unique command. The weak
bind stream is absent and the next range is the retained export trie. -/
def streams (rows : Records) : Option (Nat × Nat × Nat × Nat × Nat × Nat) := do
  let h ← record rows 0 32
  let cs ← IteratorExports.commands rows (32 + field h 20) (field h 16) 32
  let [(_,d)] := cs.filter (fun item => field item.2 0 == 0x80000022) | none
  guard (field d 24 = 0 ∧ field d 28 = 0 ∧ field d 40 = 49272 ∧ field d 44 = 512)
  return (field d 8,field d 12,field d 16,field d 20,field d 32,field d 36)

theorem locations : streams IteratorExports.file = some (49152,8,49160,24,49184,88) := by
  decide +kernel

/-- A segment index plus ULEB offset names a complete aligned pointer in
the writable file-backed part of that segment. -/
def target (segment : Nat) (xs : Bytes) : Option (Nat × Bytes) := do
  let s ← segments[segment]?
  let (k,tail) ← IteratorLink.uleb xs
  guard (s.off = s.vm ∧ writable s.initProt = true ∧ k%8 = 0 ∧ k+8 ≤ s.size)
  return (s.vm+k,tail)

/-- SET_SEGMENT_AND_OFFSET_ULEB followed by DO_REBASE_IMM_TIMES(1).
The stream ends with DONE. Only pointer-width rebases are admitted. -/
def rebaseSites : Nat → Bytes → Option (List Nat)
  | 0,_ => none
  | _+1,[0] => some []
  | fuel+1,op::xs => do
    guard (op/16 = 2)
    let (p,0x51::ys) ← target (op%16) xs | none
    return p :: (← rebaseSites fuel ys)
  | _,[] => none

def rebases (xs : Bytes) : Option (List Nat) := do
  let 0x11::ys := xs | none
  rebaseSites ys.length ys

structure Import where
  slot : Nat
  ordinal : Int
  symbol : String
  deriving DecidableEq

def name (xs : Bytes) : Option (String × Bytes) := do
  let 0x40::ys := xs | none
  let label := ys.takeWhile (· != 0)
  let 0::tail := ys.drop label.length | none
  guard (!label.isEmpty && label.all (· < 128))
  return (String.ofList (label.map Char.ofNat),tail)

/-- Non-lazy binding sets a positive library ordinal and explicit pointer
type. The lazy program uses the flat-lookup special ordinal and the
implicit pointer type, then pads its single entry with DONE bytes. -/
def bind (xs : Bytes) : Option Import := do
  let op::ys := xs | none
  guard (op/16 = 1 ∧ op%16 ≠ 0)
  let (sym,0x51::atSeg::tail) ← name ys | none
  guard (atSeg/16 = 7)
  let (p,[0x90,0]) ← target (atSeg%16) tail | none
  return ⟨p,Int.ofNat (op%16),sym⟩

def lazyBind (xs : Bytes) : Option Import := do
  let op::ys := xs | none
  guard (op/16 = 7)
  let (p,0x3e::zs) ← target (op%16) ys | none
  let (sym,0x90::0::tail) ← name zs | none
  guard (tail.all (· == 0))
  return ⟨p,-2,sym⟩

theorem decoded :
    rebases rebaseBytes = some [16384,32768] ∧
    bind bindBytes = some ⟨16408,1,"dyld_stub_binder"⟩ ∧
    lazyBind lazyBytes = some ⟨32768,-2,IteratorImage.panicName⟩ := by
  decide +kernel

structure Plan where
  first : Nat × Nat
  second : Nat × Nat
  eager : Import
  deferred : Import
  deriving DecidableEq

def plan (bytes : File) : Option Plan := do
  let (r,n,e,k,l,j) ← streams IteratorExports.file
  let [a,c] ← rebases (slice bytes r n) | none
  let eager ← bind (slice bytes e k)
  let deferred ← lazyBind (slice bytes l j)
  return ⟨(a,field (slice bytes a 8) 0 8),(c,field (slice bytes c 8) 0 8),eager,deferred⟩

def expected : Plan :=
  ⟨(16384,1792),(32768,1780),⟨16408,1,"dyld_stub_binder"⟩,
    ⟨32768,-2,IteratorImage.panicName⟩⟩

theorem planned (ok : accepts data = true) : plan data = some expected := by
  have row {p n bs} (mem : (p,bs) ∈ extra) (size : bs.length = n) :
      slice data p n = bs := by
    rw [← size]
    exact (checked ok (List.mem_append_right _ mem)).2
  have r := row (p := 49152) (bs := rebaseBytes) (by decide) (show rebaseBytes.length = 8 from rfl)
  have e := row (p := 49160) (bs := bindBytes) (by decide) (show bindBytes.length = 24 from rfl)
  have l := row (p := 49184) (bs := lazyBytes) (by decide) (show lazyBytes.length = 88 from rfl)
  have a := row (p := 16384) (bs := locationBytes) (by decide) (show locationBytes.length = 8 from rfl)
  have c := row (p := 32768) (bs := helperBytes) (by decide) (show helperBytes.length = 8 from rfl)
  simp only [plan,locations,Bind.bind,Option.bind_some,r,e,l,decoded.1,decoded.2.1,
    decoded.2.2,a,c]
  rfl

def replay (path : System.FilePath) : IO Unit := do
  let data := (← IO.FS.readBinFile path).data
  unless accepts data && plan data == some expected do
    throw (IO.userError "provider capture or dyld program mismatch")
  IO.println "Matched Mach-O headers, 72 code words, exports, two rebases and both bind programs."


noncomputable section

/-- External symbol addresses are the result of host lookup. Leaving the
panic import unresolved retains its rebased stub helper. -/
structure Imports where
  binder : UInt64
  panic : Option UInt64

/-- Apply SG_READ_ONLY after relocation. The segment with flags 16 in
the parsed image is __DATA_CONST. -/
def protect (b : Nat) (m : Process) : Process := fun p =>
  if b+16384 ≤ p ∧ p < b+32768 then (m p).map fun c => {c with perm := 1} else m p

theorem protected_segment :
    segments.filter (fun s => s.flags/16%2 == 1) = [IteratorMapping.constants] ∧
      IteratorMapping.constants.vm = 16384 ∧
      IteratorMapping.constants.vm + IteratorMapping.constants.span = 32768 := by
  rw [IteratorMapping.decoded]
  decide

def rebase (b : Nat) (m : Process) (x : Nat × Nat) :=
  store m (b+x.1) (b+x.2)

def patch (b : Nat) (m : Process) (q : Plan) (links : Imports) : Process :=
  let a := rebase b m q.first
  let c := rebase b a q.second
  let d := store c (b+q.eager.slot) links.binder.toNat
  let m' := match links.panic with
    | none => d
    | some address => store d (b+q.deferred.slot) address.toNat
  protect b m'

def image (data : File) (prior : Process) (b : Nat) (links : Imports) : Option Process := do
  guard (accepts data = true ∧ b%16384 = 0 ∧ b+65536 ≤ 2^64)
  let q ← plan data
  guard (q.eager.ordinal = 1 ∧ q.eager.symbol = "dyld_stub_binder" ∧
    q.deferred.ordinal = -2 ∧ q.deferred.symbol = IteratorImage.panicName)
  return patch b (load (raw data) prior b) q links

theorem installed (ok : accepts data = true) (v : Valid b) (prior : Process) (links : Imports) :
    image data prior b links = some (patch b (load (raw data) prior b) expected links) := by
  simp only [image,guard,ok,v.aligned,v.room,and_self,↓reduceIte,Bind.bind,pure,
    Option.bind_some,planned ok,expected]

def InData (b p : Nat) := b+16384 ≤ p ∧ p < b+49152
def Writable (b : Nat) (m : Process) :=
  ∀ p, InData b p → ∃ c, m p = some c ∧ c.perm = 3

variable {m init : Process} {p : Nat}

theorem writable_image (rest : Completion) (prior : Process) (b : Nat) :
    Writable b (load rest prior b) := by
  intro p inside
  unfold InData at inside
  have slot : ∃ s ∈ segments, s.initProt = 3 ∧ b+s.vm ≤ p ∧ p < b+s.vm+s.span := by
    by_cases lo : p < b+32768
    · exact ⟨IteratorMapping.constants,by simp [IteratorMapping.decoded],rfl,inside.1,by
        change p < b+16384+16384; omega⟩
    · exact ⟨IteratorMapping.data,by simp [IteratorMapping.decoded],rfl,Nat.le_of_not_gt lo,by
        change p < b+32768+16384; omega⟩
  obtain ⟨s,mem,perm,lo,hi⟩ := slot
  have h := IteratorMapping.mapped rest prior (b := b) mem
    (i := p-(b+s.vm)) (by omega)
  rw [Nat.add_sub_of_le lo] at h
  refine ⟨_,h,?_⟩
  unfold IteratorMapping.materialize
  split <;> exact perm

def Slot (b a : Nat) := b+16384 ≤ a ∧ a+8 ≤ b+49152

theorem permitted (rw : Writable b m) (atSlot : Slot b p) : CanStore m p := by
  intro i hi
  obtain ⟨c,hit,perm⟩ := rw (p+i) (by unfold InData; unfold Slot at atSlot; omega)
  exact ⟨_,hit,by rw [perm]; decide,by rw [perm]; decide⟩

private theorem writable_store (rw : Writable b m) (a n : Nat) : Writable b (store m a n) := by
  intro p inside
  obtain ⟨c,hit,perm⟩ := rw _ inside
  unfold store
  split <;> rw [hit] <;> exact ⟨_,rfl,perm⟩

private theorem away (rw : Writable b init) {c : IteratorMapping.Cell} (hit : init p = some c)
    (ro : writable c.perm = false) : p < b+16384 ∨ b+49152 ≤ p := by
  by_cases inside : InData b p
  · obtain ⟨c',hit',perm⟩ := rw _ inside
    cases Option.some.inj (hit.symm.trans hit')
    rw [perm] at ro
    exact False.elim ((by decide : writable 3 ≠ false) ro)
  unfold InData at inside
  omega

private theorem changed_store (rw : Writable b init) (keep : Changes b init m) {a : Nat}
    (slot : Slot b a) (n : Nat) : Changes b init (store m a n) := by
  intro p c lo hi hit ro
  have far := away rw hit ro
  unfold Slot at slot
  unfold store
  split
  · omega
  exact keep _ _ lo hi hit ro

private theorem changed_protect (rw : Writable b init) (keep : Changes b init m) :
    Changes b init (protect b m) := by
  intro p c lo hi hit ro
  have far := away rw hit ro
  unfold protect
  split
  · omega
  exact keep _ _ lo hi hit ro

theorem stable (rw : Writable b init) (links : Imports) :
    Changes b init (patch b init expected links) := by
  have one := changed_store rw (MappedSelection.unchanged b init)
    (a := b+16384) (by unfold Slot; omega) (b+1792)
  have two := changed_store rw one (a := b+32768) (by unfold Slot; omega) (b+1780)
  have three := changed_store rw two (a := b+16408) (by unfold Slot; omega) links.binder.toNat
  apply changed_protect rw
  simp only [rebase,expected]
  cases links.panic with
  | none => exact three
  | some addr => exact changed_store rw three (a := b+32768) (by unfold Slot; omega) addr.toNat

def MayWrite (m : Process) (p n : Nat) :=
  IteratorFlat.safe p ∧ n < 2^64 ∧ CanStore m p

/-- Check permission on the preceding state, including for the optional
second write of the lazy cell. The two additions of the slide cannot wrap. -/
def Allowed (b : Nat) (init : Process) (links : Imports) :=
  let m1 := store init (b+16384) (b+1792)
  let m2 := store m1 (b+32768) (b+1780)
  let m3 := store m2 (b+16408) links.binder.toNat
  MayWrite init (b+16384) (b+1792) ∧
  MayWrite m1 (b+32768) (b+1780) ∧
  MayWrite m2 (b+16408) links.binder.toNat ∧
  ∀ addr, links.panic = some addr → MayWrite m3 (b+32768) addr.toNat

theorem allowed (v : Valid b) (rw : Writable b init) (links : Imports) : Allowed b init links := by
  have align := v.aligned
  have upper := v.room
  have one := writable_store rw (b+16384) (b+1792)
  have two := writable_store one (b+32768) (b+1780)
  have three := writable_store two (b+16408) links.binder.toNat
  refine ⟨⟨?_,?_,permitted rw ?_⟩,⟨?_,?_,permitted one ?_⟩,
    ⟨?_,links.binder.toNat_lt,permitted two ?_⟩,
    fun addr _ => ⟨?_,addr.toNat_lt,permitted three ?_⟩⟩
  all_goals first | (unfold IteratorFlat.safe; omega) | (unfold Slot; omega) | omega

private theorem protect_word (rw : Writable b m) (p : Nat) :
    word (protect b m) p = word m p := by
  have eq : IteratorProcess.byte (protect b m) = IteratorProcess.byte m := by
    funext q
    unfold IteratorProcess.byte protect
    split
    · rename_i inside
      obtain ⟨c,hit,perm⟩ := rw q (by unfold InData; omega)
      simp [hit,perm,readable]
    · rfl
  rw [word,eq]
  rfl

private theorem different (m : Process) (a n p : Nat)
    (apart : p+8 ≤ a ∨ a+8 ≤ p) :
    word (store m a n) p = word m p := by
  apply IteratorProcess.untouched
  intro i hi
  unfold store
  split
  · omega
  rfl

private theorem written {m : Process} {p n : Nat} (ok : MayWrite m p n) :
    word (store m p n) p = some n := IteratorProcess.stored ok.2.2 ok.2.1

/-- The first relocated word points at the location string and the second
points at either the lazy helper or its resolved external function. -/
def Values (m : Process) (b : Nat) (links : Imports) :=
  word m (b+16384) = some (b+1792) ∧
  word m (b+16408) = some links.binder.toNat ∧
  word m (b+32768) = some ((links.panic.map UInt64.toNat).getD (b+1780))

theorem values (v : Valid b) (rw : Writable b init) (links : Imports) :
    Values (patch b init expected links) b links := by
  obtain ⟨a,c,d,e⟩ := allowed v rw links
  have one := writable_store rw (b+16384) (b+1792)
  have two := writable_store one (b+32768) (b+1780)
  have three := writable_store two (b+16408) links.binder.toNat
  have left := written a
  have right := written c
  have got := written d
  simp only [Values,patch,rebase,expected]
  cases h : links.panic with
  | none =>
    simp only [Option.map_none,Option.getD_none,protect_word three]
    refine ⟨?_,got,?_⟩
    · rw [different _ _ _ _ (by omega),different _ _ _ _ (by omega),left]
    · rw [different _ _ _ _ (by omega),right]
  | some addr =>
    have four := writable_store three (b+32768) addr.toNat
    simp only [Option.map_some,Option.getD_some,protect_word four]
    refine ⟨?_,?_,written (e addr h)⟩
    · rw [different _ _ _ _ (by omega),different _ _ _ _ (by omega),
        different _ _ _ _ (by omega),left]
    · rw [different _ _ _ _ (by omega),got]

def FinalPermissions (b : Nat) (m : Process) :=
  ∀ p, InData b p → ∃ c, m p = some c ∧ c.perm = if p < b+32768 then 1 else 3

theorem permissions (rw : Writable b init) (links : Imports) :
    FinalPermissions b (patch b init expected links) := by
  have done : ∀ m, Writable b m → FinalPermissions b (protect b m) := by
    intro m valid p inside
    obtain ⟨c,hit,perm⟩ := valid p inside
    unfold protect
    split
    · rename_i h
      rw [hit]
      exact ⟨_,rfl,by simp [h.2]⟩
    · rename_i h
      have high : ¬ p < b+32768 := by unfold InData at inside; omega
      exact ⟨_,hit,by simp [high,perm]⟩
  have one := writable_store rw (b+16384) (b+1792)
  have two := writable_store one (b+32768) (b+1780)
  have three := writable_store two (b+16408) links.binder.toNat
  apply done
  simp only [rebase,expected]
  cases links.panic with
  | none => exact three
  | some addr => exact writable_store three (b+32768) addr.toNat

structure Installed (data : File) (prior : Process) (b : Nat) (links : Imports) (m : Process) : Prop where
  generated : image data prior b links = some m
  safe : Allowed b (load (raw data) prior b) links
  cells : Values m b links
  protectedData : FinalPermissions b m
  changes : Changes b (load (raw data) prior b) m
  resolver : IteratorMapping.resolver m b = IteratorExports.resolver b
  code : ∀ i, i < 72 → IteratorMapping.fetch m (IteratorFlat.pc b i) = IteratorImage.code[i]?

theorem initialized (ok : accepts data = true) (v : Valid b) (prior : Process) (links : Imports) :
    ∃ m, Installed data prior b links m := by
  have rw := writable_image (raw data) prior b
  have keep := stable rw links
  exact ⟨_,installed ok v prior links,allowed v rw links,values v rw links,permissions rw links,
    keep,MappedSelection.resolved v keep,MappedSelection.fetched v keep⟩

open FieldRealization FixedAirInputs
open ProcessContinuity (Separate Space Caller mounted Agrees run)
open IteratorFlat (Bank)

/-- The continuous admitted loop starts with the actual post-fixup map.
The caller supplies the external import targets and address reservations.
The provider process, unchanged-code property and resolver follow from
the checked file. -/
theorem executed {σ : Type} (v : Verifier.Profile Base Extension)
    (code : RustLib.Failure → Fin 13 → Nat) (f : VerifierReport.Event → σ)
    (p : NoritoProof.Bytes) (h : StatementVerifier.Program)
    (q : IteratorExecution.Request) (table : Oracle.Table) {d state}
    (base : Valid q.base) (ok : IteratorExecution.execute v p h code f q table = some (d,state))
    (file : File) (checkedFile : accepts file = true) (prior : Process) (links : Imports) :
    ∃ a t m, IteratorExecution.Verified v p h code f q table a t d state ∧
      Installed file prior q.base links m ∧
      a.env.provider = q.base ∧ a.input.slide = q.slide ∧
      (∃ sp ptr, Space a.input t q.base sp ptr) ∧
      (Separate a.input t q.base →
        ∀ sp ptr, Space a.input t q.base sp ptr →
        ∀ fill regs : Bank, (∀ k, fill k < 2^64) → regs 29 < 2^64 →
        ∀ caller : Caller,
          let process := mounted m q.base sp ptr a.input t fill
          a.env.resolver = IteratorMapping.resolver process q.base ∧ Agrees a.input t process ∧
          run v code f q.base sp ptr a.input t (IteratorBatch.contextAt p h a.input a.env table t.wire)
            state caller t.wire.frames.length 0 process regs BundleWork.initial) := by
  obtain ⟨m,loaded⟩ := initialized checkedFile base prior links
  obtain ⟨a,t,verified,provider,slide,space,all⟩ :=
    ProcessContinuity.executed v code f p h q table base ok
  exact ⟨a,t,m,verified,loaded,provider,slide,space,fun sep =>
    all sep (raw file) prior m loaded.changes⟩

end
end Fastpq.Security.IteratorFixups
