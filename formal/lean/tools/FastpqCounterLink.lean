import Fastpq.Security.CounterMachine

/-! Link the counter windows after applying the observed page fixups.
The object check establishes the input call records and target symbols.
This proof starts with four zero-addend BL bytes at each call, applies
the sparse byte linker, and fetches from the resulting image. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_tree(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.CounterLink
open CounterImage Link Link.TextLink
set_option maxRecDepth 8192
set_option maxHeartbeats 2800000

def windows : List Slice := [tree,save,row,quotient,finishPair,forward,spills,
  CounterImage.clear,result,CounterImage.round,increment,CounterImage.size]

def start (p : Slice) := p.base+4*p.first

def staged : Word → Nat
  | .same w | .page _ w => w
  | .call _ => 0x94000000

def source (p : Slice) := (p.words.map staged).flatMap LoadedImage.little

def site : Word × Nat → Option (Nat × Nat)
  | (.call dest,j) => some (4*j,dest)
  | _ => none

def sites (p : Slice) := p.words.zipIdx.filterMap site

theorem site_iff (p : Slice) (off dest : Nat) :
    (off,dest) ∈ sites p ↔ ∃ j, off = 4*j ∧ p.words[j]? = some (.call dest) := by
  rw [sites,List.mem_filterMap]
  constructor
  · rintro ⟨⟨w,j⟩,h,e⟩
    cases w with
    | same | page => contradiction
    | call d =>
      have eq : (4*j,d) = (off,dest) := Option.some.inj e
      cases eq
      exact ⟨j,rfl,List.mk_mem_zipIdx_iff_getElem?.mp h⟩
  · rintro ⟨j,rfl,h⟩
    exact ⟨(.call dest,j),List.mk_mem_zipIdx_iff_getElem?.mpr h,rfl⟩

/-- Function base, original instruction index, linked destination. -/
def calls : List (Nat × Nat × Nat) :=
  windows.flatMap fun p => (sites p).map fun e => (p.base,p.first+e.1/4,e.2)

theorem catalogue : calls = [
    (2371424,259,2133232),(2371424,264,3915600),(2371424,268,2133232),
    (2371424,280,3520812),(2371424,286,3915600),(2371424,440,3915600),
    (2371424,450,3906264),(2371424,454,3915600),(2373356,19,826256),
    (826256,674,2133232),(826256,679,3915600),(826256,699,475768),
    (826256,703,3915600),(826256,1326,2374236),(826256,1334,3915600)] := by rfl

theorem coverage : calls.length = 15 ∧ (calls.map (fun e => e.1+4*e.2.1)).Nodup := by
  rw [catalogue]
  decide

def machineWords (p : Slice) :=
  p.words.zipIdx.map fun e => CounterMachine.relocate (p.base+4*(p.first+e.2)) e.1

def check (p : Slice) : Bool :=
  valid (start p) (source p) (sites p) &&
  (emitWords (start p) (sites p) 0 (p.words.map staged) == machineWords p) &&
  (machineWords p).all (fun w => decide (w < 2^32)) &&
  p.words.all (fun w => match w with
    | .page before after => BodyDecoder.pageOnly before after
    | _ => true)

theorem checked : windows.all check = true := by rfl

theorem valid_input {p : Slice} (h : p ∈ windows) :
    valid (start p) (source p) (sites p) = true := by
  have v := List.all_eq_true.mp checked _ h
  simp only [check,Bool.and_eq_true] at v
  exact v.1.1.1

def load (p : Slice) := link (start p) (source p) (sites p)

theorem relocated {p : Slice} (h : p ∈ windows) :
    load p = some ((machineWords p).flatMap LoadedImage.little) := by
  have v := List.all_eq_true.mp checked _ h
  simp only [check,Bool.and_eq_true] at v
  rw [load,(link_ok (valid_input h)).1,source,output_words,eq_of_beq v.1.1.2]

private theorem read_back (ws : List Nat) (small : ws.all (fun w => decide (w < 2^32)) = true) :
    ReportTry.read (ws.flatMap LoadedImage.little) = some ws := by
  induction ws with
  | nil => rfl
  | cons w ws ih =>
    simp only [List.all_cons,Bool.and_eq_true,decide_eq_true_eq] at small
    rw [List.flatMap_cons]
    change (ReportTry.read (ws.flatMap LoadedImage.little)).map
      ((LoadedImage.decode w.toUInt8 (w/256).toUInt8 (w/65536).toUInt8
        (w/16777216).toUInt8).toNat :: ·) = _
    rw [ih small.2,LoadedImage.little_endian,Nat.toUInt32,UInt32.toNat_ofNat',
      Nat.mod_eq_of_lt small.1]
    rfl

theorem read_image {p : Slice} (h : p ∈ windows) :
    (load p).bind ReportTry.read = some (machineWords p) := by
  have v := List.all_eq_true.mp checked _ h
  simp only [check,Bool.and_eq_true] at v
  rw [relocated h,Option.bind_some]
  exact read_back _ v.1.2

def fetch (p : Slice) (i : Nat) : Option Nat := do
  guard (p.first ≤ i)
  let words ← (load p).bind ReportTry.read
  words[i-p.first]?

theorem fetched {p : Slice} (h : p ∈ windows) (i : Nat) :
    fetch p i = CounterMachine.fetch p i := by
  by_cases hi : p.first ≤ i
  · simp only [fetch,CounterMachine.fetch,read_image h,guard,hi,↓reduceIte,pure,bind,
      Option.bind_some,machineWords,List.getElem?_map,List.getElem?_zipIdx,
      Nat.zero_add,Option.map_map,Function.comp_def,Nat.add_sub_of_le hi]
    cases p.words[i-p.first]? <;> rfl
  · simp [fetch,CounterMachine.fetch,guard,hi]
    rfl

def checkCall (p : Slice) (e : Word × Nat) : Bool :=
  match e.1 with
  | .call dest =>
    let i := p.first+e.2
    let pc := p.base+4*i
    BodyDecoder.goes pc (encode pc dest) dest &&
      (CounterMachine.code p i == some (.call dest))
  | .same w | .page _ w => decide (w / 2^26 ≠ 37)

theorem decoded : windows.all (fun p => p.words.zipIdx.all (checkCall p)) = true := by rfl

/-- The same word is observed through the linker, the slice fetch and
the counter interpreter. The displacement is signed. The last conjunct
also checks the machine's 64-bit wrapping PC and link register. -/
def Patched (p : Slice) (j dest : Nat) (shift : Int) (slide : UInt64) : Prop :=
  let off := 4*j
  let i := p.first+j
  let pc := p.base+4*i
  let q := ((dest : Int)-pc)/4
  let w := encode pc dest
  readWord (source p) off = some 0x94000000 ∧
  (load p).bind (fun text => readWord text off) = some w ∧
  CounterMachine.fetch p i = some w ∧
  CounterMachine.code p i = some (.call dest) ∧
  -33554432 ≤ q ∧ q < 33554432 ∧
  w / 67108864 = 37 ∧ w % 67108864 = (q % 67108864).toNat ∧
  patch (pc + shift) (dest + shift) = some w ∧
  landing (pc + shift) w = dest + shift ∧
  LoadedImage.bl (pc.toUInt64 + slide) w.toUInt32 =
    some (dest.toUInt64 + slide,pc.toUInt64 + 4 + slide)

theorem patch_target {p : Slice} (h : p ∈ windows) {j dest : Nat}
    (atSite : p.words[j]? = some (.call dest)) (shift : Int) (slide : UInt64) :
    Patched p j dest shift slide := by
  have v := valid_input h
  have mem := (site_iff p (4*j) dest).mpr ⟨j,rfl,atSite⟩
  have linkStep := patch_correct v mem shift
  dsimp only at linkStep
  rw [show start p + 4*j = p.base+4*(p.first+j) by unfold start; omega] at linkStep
  obtain ⟨before,after,lo,hi,opcode,bits,reloc,land⟩ := linkStep
  have test := List.all_eq_true.mp (List.all_eq_true.mp decoded p h)
    (.call dest,j) (List.mk_mem_zipIdx_iff_getElem?.mpr atSite)
  simp only [checkCall,Bool.and_eq_true] at test
  refine ⟨before,?_,?_,eq_of_beq test.2,lo,hi,opcode,bits,reloc,land,
    BodyDecoder.shifted test.1 slide⟩
  · rw [load,(link_ok v).1,Option.bind_some]
    exact after
  · simp [CounterMachine.fetch,guard,Nat.le_add_right,atSite,CounterMachine.relocate]

theorem all_calls {base i dest : Nat} (member : (base,i,dest) ∈ calls)
    (shift : Int) (slide : UInt64) :
    ∃ p ∈ windows, ∃ j, p.base = base ∧ p.first+j = i ∧
      p.words[j]? = some (.call dest) ∧ Patched p j dest shift slide := by
  obtain ⟨p,h,whereAt⟩ := List.mem_flatMap.mp member
  obtain ⟨⟨off,d⟩,mem,e⟩ := List.mem_map.mp whereAt
  obtain ⟨j,rfl,ins⟩ := (site_iff p off d).mp mem
  have same : d = dest := (Prod.mk.inj (Prod.mk.inj e).2).2
  rw [same] at ins
  have idx : p.first+4*j/4 = i := (Prod.mk.inj (Prod.mk.inj e).2).1
  exact ⟨p,h,j,(Prod.mk.inj e).1,by omega,ins,patch_target h ins shift slide⟩

/-- No unchanged instruction or page fixup encodes a hidden BL. -/
theorem complete {p : Slice} (h : p ∈ windows) {i w : Nat}
    (found : CounterMachine.fetch p i = some w) (bl : w / 2^26 = 37) :
    ∃ dest, (p.base,i,dest) ∈ calls ∧ w = encode (p.base+4*i) dest := by
  have hi : p.first ≤ i := by
    apply Decidable.byContradiction
    intro bad
    simp [CounterMachine.fetch,guard,bad,failure] at found
  simp only [CounterMachine.fetch,guard,hi,↓reduceIte,pure,bind,Option.bind_some] at found
  cases hw : p.words[i-p.first]? with
  | none => rw [hw] at found; contradiction
  | some a =>
    rw [hw,Option.bind_some] at found
    have member := List.mk_mem_zipIdx_iff_getElem?.mpr hw
    have test := List.all_eq_true.mp (List.all_eq_true.mp decoded p h) _ member
    cases Option.some.inj found
    cases a with
    | same | page =>
      simp only [checkCall,decide_eq_true_eq] at test
      exact False.elim (test bl)
    | call d =>
      refine ⟨d,List.mem_flatMap.mpr ⟨p,h,?_⟩,rfl⟩
      exact List.mem_map.mpr ⟨(4*(i-p.first),d),
        (site_iff p _ d).mpr ⟨i-p.first,rfl,hw⟩,
        show (p.base,p.first+4*(i-p.first)/4,d) = _ by
          rw [show p.first+4*(i-p.first)/4 = i by omega]⟩

theorem page_observed {p : Slice} (h : p ∈ windows) {j before after : Nat}
    (entry : p.words[j]? = some (.page before after)) :
    BodyDecoder.pageOnly before after = true ∧ fetch p (p.first+j) = some after := by
  have v := List.all_eq_true.mp checked _ h
  simp only [check,Bool.and_eq_true] at v
  have page := List.all_eq_true.mp v.2 _ (List.mem_of_getElem? entry)
  refine ⟨page,?_⟩
  rw [fetched h]
  simp [CounterMachine.fetch,guard,Nat.le_add_right,entry,CounterMachine.relocate]

end Fastpq.Security.CounterLink
