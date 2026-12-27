import Fastpq.Security.BodyImage
import Fastpq.Security.TextLink

/-! arm64 calls from the committed verifier into the three captured
bodies. The body fetcher selects the relation and routine from the PC.
The statements describe branch targets at these sites. A failing check
can return before the next site executes. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_decoded(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(

namespace Fastpq.Security.BodyLink
open BodyDecoder BodyImage Link Native.Abi
set_option maxRecDepth 16384
set_option maxHeartbeats 24000000

def records : Code → List Record
  | .closure => closureWords
  | .decoded => decodedWords
  | .bound => boundWords

def bases : Code → Bases
  | .closure => closureBase
  | .decoded => decodedBase
  | .bound => boundBase

def size : Code → Nat
  | .closure => 128
  | .decoded => 69
  | .bound => 1353

theorem extent (c : Code) : (records c).length = size c := by cases c <;> rfl

def choose : Relation → Nat → Nat → Nat
  | .transfer, a, _ => a
  | .effect, _, b => b

def base (r : Relation) (c : Code) := choose r (bases c).axt (bases c).effect

def linked (r : Relation) : Record → Nat
  | .same w => w
  | .page _ a b | .call a b .. => choose r a b

def pc (offset : UInt64) (r : Relation) (c : Code) (i : Nat) :=
  (base r c + 4*i).toUInt64 + offset

def sections : List (Relation × Code) :=
  [(.transfer,.closure),(.effect,.closure),(.transfer,.decoded),(.effect,.decoded),
    (.transfer,.bound),(.effect,.bound)]

def locate (pos : Nat) :=
  sections.find? fun (r,c) => decide (base r c ≤ pos ∧ pos < base r c + 4 * size c)

theorem locate_pc (r : Relation) (c : Code) {i : Nat} (lt : i < size c) :
    locate (base r c + 4*i) = some (r,c) := by
  have member : (r,c) ∈ sections := by
    cases r <;> cases c <;> simp [sections]
  unfold locate
  cases h : sections.find? (fun (r',c') => decide
      (base r' c' ≤ base r c + 4*i ∧ base r c + 4*i < base r' c' + 4 * size c')) with
  | none =>
    exact False.elim ((List.find?_eq_none.mp h) _ member (decide_eq_true (by omega)))
  | some pair =>
    obtain ⟨r',c'⟩ := pair
    have selected := List.find?_some h
    have found := of_decide_eq_true selected
    change base r' c' ≤ base r c + 4*i ∧ base r c + 4*i < base r' c' + 4 * size c' at found
    cases r <;> cases c <;> cases r' <;> cases c' <;>
      simp only [base,bases,closureBase,decodedBase,boundBase,choose,size] at lt found <;>
      first | rfl | omega

def bytes (r : Relation) (rs : List Record) : TextLink.Text :=
  rs.flatMap fun row => LoadedImage.little (linked r row)

def fetch (offset current : UInt64) : Option UInt32 := do
  let pos := (current - offset).toNat
  let (r,c) ← locate pos
  let tail := (bytes r (records c)).drop (pos - base r c)
  (TextLink.readWord tail 0).map Nat.toUInt32

private theorem at_offset (r : Relation) {rs : List Record} {i : Nat} {v : Record}
    (h : rs[i]? = some v) :
    (TextLink.readWord ((bytes r rs).drop (4*i)) 0).map Nat.toUInt32 =
      some (linked r v).toUInt32 := by
  induction rs generalizing i with
  | nil => simp at h
  | cons u rest ih =>
    cases i with
    | zero =>
      have same : u = v := Option.some.inj h
      subst u
      change (some (LoadedImage.decode (linked r v).toUInt8
        (linked r v / 256).toUInt8 (linked r v / 65536).toUInt8
        (linked r v / 16777216).toUInt8).toNat).map Nat.toUInt32 = _
      simp only [LoadedImage.little_endian,Option.map_some,Nat.toUInt32,UInt32.ofNat_toNat]
    | succ j =>
      have step : (bytes r (u::rest)).drop (4*(j+1)) = (bytes r rest).drop (4*j) := by
        rw [show 4*(j+1) = 4+4*j by omega,← List.drop_drop]
        rfl
      rw [step]
      exact ih h

theorem fetch_word (offset : UInt64) (r : Relation) (c : Code)
    {i : Nat} {v : Record} (h : (records c)[i]? = some v) :
    fetch offset (pc offset r c i) = some (linked r v).toUInt32 := by
  have lt := (List.getElem?_eq_some_iff.mp h).choose
  rw [extent] at lt
  have room : base r c + 4 * size c < 2^64 := by cases r <;> cases c <;> decide
  have pos : (pc offset r c i - offset).toNat = base r c + 4*i := by
    rw [pc,UInt64.add_sub_cancel,Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt (by omega)]
  simp only [fetch,pos,locate_pc r c lt,bind,Option.bind_some,Nat.add_sub_cancel_left]
  exact at_offset r h

def operand (pos w dest : Nat) : Bool :=
  pos % 4 == 0 && Link.patch pos dest == some w && BodyDecoder.goes pos w dest

def checked (b : Bases) (i : Nat) : Record → Bool
  | .call a e x y _ => operand (b.axt + 4*i) a x && operand (b.effect + 4*i) e y
  | _ => true

def scanCalls (b : Bases) : Nat → List Record → Bool
  | _, [] => true
  | i, v::vs => checked b i v && scanCalls b (i+1) vs

theorem all_checked (c : Code) : scanCalls (bases c) 0 (records c) = true := by
  cases c <;> rfl

private theorem checked_at {b : Bases} {start i : Nat} {rs : List Record} {v : Record}
    (scan : scanCalls b start rs = true) (h : rs[i]? = some v) :
    checked b (start+i) v = true := by
  induction rs generalizing start i with
  | nil => simp at h
  | cons u us ih =>
    simp only [scanCalls,Bool.and_eq_true] at scan
    cases i with
    | zero =>
      have eq : u = v := Option.some.inj h
      subst u
      exact scan.1
    | succ j =>
      rw [show start + (j+1) = start+1+j by omega]
      exact ih scan.2 h

private theorem patch_bytes {pos w dest : Nat} (h : operand pos w dest = true) :
    TextLink.link pos (LoadedImage.little 0x94000000) [(0,dest)] =
      some (LoadedImage.little w) := by
  simp only [operand,Bool.and_eq_true,beq_iff_eq] at h
  obtain ⟨⟨align,patched⟩,_⟩ := h
  have bounds := (Link.range pos dest).mp (by simp [patched])
  obtain ⟨aligned,lo,hi⟩ := bounds
  have fits := (Link.displacement pos dest aligned (by omega) (by omega)).1
  have eq : Link.encode pos dest = w := Option.some.inj (fits.symm.trans patched)
  have ok : TextLink.valid pos (LoadedImage.little 0x94000000) [(0,dest)] = true := by
    rw [TextLink.valid_iff]
    refine ⟨align,by simp,?_⟩
    intro off d member
    obtain ⟨rfl,rfl⟩ := Prod.mk.inj (List.mem_singleton.mp member)
    exact ⟨rfl,by decide,rfl,by omega,by omega,by omega⟩
  rw [(TextLink.link_ok ok).1]
  change some (TextLink.output pos ([0x94000000].flatMap LoadedImage.little) [(0,dest)]) = _
  rw [TextLink.output_words]
  simp [TextLink.emitWords,eq]

/-- At each call, the byte linker reproduces the exact linked instruction
from the zero-addend object word. A fetch at its physical address reaches
the named target and writes the following instruction address to X30. -/
theorem every_call (offset : UInt64) (r : Relation) (c : Code)
    {i a e x y : Nat} {role : Role} (h : (records c)[i]? = some (.call a e x y role)) :
    let pos := base r c + 4*i
    let dest := choose r x y
    let w := choose r a e
    TextLink.link pos (LoadedImage.little (word (.call a e x y role))) [(0,dest)] =
      some (LoadedImage.little w) ∧
    Link.patch pos dest = some w ∧
    fetch offset (pc offset r c i) = some w.toUInt32 ∧
    LoadedImage.bl (pc offset r c i) w.toUInt32 =
      some (dest.toUInt64 + offset,pc offset r c (i+1)) := by
  have check := checked_at (all_checked c) h
  simp only [Nat.zero_add,checked,Bool.and_eq_true] at check
  have site : operand (base r c + 4*i) (choose r a e) (choose r x y) = true := by
    cases r
    · exact check.1
    · exact check.2
  refine ⟨patch_bytes site,?_,fetch_word offset r c h,?_⟩
  · simp only [operand,Bool.and_eq_true,beq_iff_eq] at site
    exact site.1.2
  · simp only [operand,Bool.and_eq_true] at site
    have branch := BodyDecoder.shifted site.2 offset
    rw [pc,pc,show base r c + 4 * (i+1) = base r c + 4*i + 4 by omega]
    simp only [Nat.toUInt64,UInt64.ofNat_add] at branch ⊢
    exact branch

theorem wrapper (offset : UInt64) (r : Relation) :
    let s := Link.slot r .committed
    ∃ w, LoadedImage.fetch offset (LoadedImage.pc offset s 14) = some w ∧
      LoadedImage.bl (LoadedImage.pc offset s 14) w =
        some (pc offset r .closure 0,LoadedImage.pc offset s 15) := by
  have call : ∃ w, (Link.words (Link.slot r .committed))[14]? = some w ∧
      Link.clean w = 0x94000000 ∧
      Link.branch (Live.pcAt (Link.slot r .committed) 14) w = base r .closure := by
    cases r <;> exact ⟨_,rfl,rfl,rfl⟩
  obtain ⟨w,atWord,op,dest⟩ := call
  refine ⟨w.toUInt32,LoadedImage.fetch_word offset _ atWord,?_⟩
  rw [(LoadedImage.decoded offset _ atWord).2.2,op,dest]
  rfl

def forward (offset : UInt64) (r : Relation) (fromCode : Code) (i : Nat) (toCode : Code) : Prop :=
  ∃ w, fetch offset (pc offset r fromCode i) = some w ∧
    LoadedImage.bl (pc offset r fromCode i) w =
      some (pc offset r toCode 0,pc offset r fromCode (i+1))

theorem closure_to_decoded (offset : UInt64) (r : Relation) :
    forward offset r .closure 108 .decoded := by
  have site : ∃ a b, (records .closure)[108]? =
      some (.call a b decodedBase.axt decodedBase.effect (.forward .decoded)) :=
    ⟨_,_,rfl⟩
  obtain ⟨a,b,h⟩ := site
  have hit := (every_call offset r .closure h).2.2
  exact ⟨_,hit.1,hit.2⟩

theorem decoded_to_bound (offset : UInt64) (r : Relation) :
    forward offset r .decoded 50 .bound := by
  have site : ∃ a b, (records .decoded)[50]? =
      some (.call a b boundBase.axt boundBase.effect (.forward .bound)) :=
    ⟨_,_,rfl⟩
  obtain ⟨a,b,h⟩ := site
  have hit := (every_call offset r .decoded h).2.2
  exact ⟨_,hit.1,hit.2⟩

/-- The link registers refer to the next instructions in the callers.
All three edges are in the same monomorphization under the same slide. -/
theorem forward_chain (offset : UInt64) (r : Relation) :
    let s := Link.slot r .committed
    (∃ w, LoadedImage.fetch offset (LoadedImage.pc offset s 14) = some w ∧
      LoadedImage.bl (LoadedImage.pc offset s 14) w =
        some (pc offset r .closure 0,LoadedImage.pc offset s 15)) ∧
    forward offset r .closure 108 .decoded ∧ forward offset r .decoded 50 .bound :=
  ⟨wrapper offset r,closure_to_decoded offset r,decoded_to_bound offset r⟩

end Fastpq.Security.BodyLink
