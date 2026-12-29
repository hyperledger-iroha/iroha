import FastpqDispatchSites

/-! One arm64 text image for the direct calls and both callback addresses.
The input assigns addresses to symbols and supplies the prior instruction
words, indexed by byte address. Branches can share a word exactly when
they agree on the target. A BL cannot share either word of an ADRP/ADD
pair, as their opcodes differ. The two pairs are adjacent.

TODO: derive the symbol addresses, executable mappings, original text and
any veneers from the final linked node. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn with_trigger_lifecycle_origin<
namespace Fastpq.Security.DispatchImage
open DispatchSites (Symbol Layout Row sites emit Compatible)
open DispatchPages (InRange decode)
set_option maxRecDepth 8192
set_option maxHeartbeats 800000

abbrev Text := Nat → Nat

/-- Read the two input instructions at their actual indices in catch_unwind.
The ADRP's own PC determines its page, even if the ADD crosses a page. -/
def pair (l : Layout) (i r : Nat) (dst : Symbol) :=
  DispatchPages.patch (l .catchUnwind + 4*i) (l dst) r
    (DispatchUnwind.catching[i]?.getD 0) (DispatchUnwind.catching[i+1]?.getD 0)

def Callback (l : Layout) (text : Text) (i r : Nat) (dst : Symbol) : Prop :=
  let pc := l .catchUnwind + 4*i
  pair l i r dst = some (text pc,text (pc+4)) ∧
    decode pc r (text pc) (text (pc+4)) = some (l dst)

def Outside (l : Layout) (pc : Nat) : Prop :=
  pc ≠ l .catchUnwind+92 ∧ pc ≠ l .catchUnwind+96 ∧
  pc ≠ l .catchUnwind+100 ∧ pc ≠ l .catchUnwind+104

def Fits (l : Layout) : Prop :=
  (∀ s ∈ sites, s.Fits l) ∧ Compatible l ∧
  (∀ s ∈ sites, s.pc l + 4 ≤ 2^64 ∧ l s.dest < 2^64) ∧
  (InRange (l .catchUnwind+92) (l .doCall) ∧ InRange (l .catchUnwind+100) (l .doCatch)) ∧
  ∀ s ∈ sites, Outside l (s.pc l)

/-- Check the final instructions at the placed addresses. Branch targets
and instruction words must fit the 64-bit address space. -/
structure Installed (l : Layout) (prior text : Text) : Prop where
  calls : ∀ s ∈ sites, Row.Correct ⟨s,text (s.pc l)⟩ l
  width : ∀ s ∈ sites, s.pc l + 4 ≤ 2^64 ∧
    DispatchNative.destination (s.pc l) (text (s.pc l)) < 2^64
  normal : Callback l text 23 0 .doCall
  panic : Callback l text 25 2 .doCatch
  unchanged : ∀ pc, (∀ s ∈ sites, pc ≠ s.pc l) → Outside l pc → text pc = prior pc

/-- An installed BL has bits 31:26 equal to 100101. Neither operand of
an accepted callback pair can have that opcode. -/
theorem distinct {pc r a b dest : Nat} (ok : decode pc r a b = some dest) :
    a / 2^26 ≠ 37 ∧ b / 2^26 ≠ 37 := by
  unfold DispatchPages.decode at ok
  split at ok
  · rename_i args
    obtain ⟨_,_,_,_,hi,_,lo,_,_⟩ := args
    have tag : ∀ q : Nat, q % 32 = 16 → q / 4 ≠ 37 := by
      intro q h
      omega
    constructor
    · rw [show a / 2^26 = a / 2^24 / 4 from (Nat.div_div_eq_div_mul a (2^24) 4).symm]
      exact tag _ hi
    · omega
  · contradiction

theorem necessary {l : Layout} {prior text : Text} (ok : Installed l prior text) : Fits l := by
  obtain ⟨range,agree⟩ := (DispatchSites.image l text).mp ⟨text,ok.calls,fun _ _ => rfl⟩
  obtain ⟨a,b⟩ := ok.normal
  obtain ⟨c,d⟩ := ok.panic
  have ranges := (DispatchSites.callbacks l).mp ⟨⟨_,_,a,b⟩,⟨_,_,c,d⟩⟩
  refine ⟨range,agree,?_,ranges,?_⟩
  · intro s h
    exact ⟨(ok.width s h).1,(ok.calls s h).native ▸ (ok.width s h).2⟩
  · intro s h
    have op : text (s.pc l) / 2^26 = 37 := (ok.calls s h).opcode
    obtain ⟨hi,lo⟩ := distinct b
    obtain ⟨hi',lo'⟩ := distinct d
    exact ⟨fun e => hi (e ▸ op),fun e => lo (e ▸ op),
      fun e => hi' (e ▸ op),fun e => lo' (e ▸ op)⟩

def write (l : Layout) (text : Text) (normal panic : Nat × Nat) : Text :=
  fun pc =>
    if pc = l .catchUnwind+92 then normal.1
    else if pc = l .catchUnwind+96 then normal.2
    else if pc = l .catchUnwind+100 then panic.1
    else if pc = l .catchUnwind+104 then panic.2
    else text pc

theorem kept {l : Layout} {pc : Nat} (free : Outside l pc) (text : Text)
    (normal panic : Nat × Nat) : write l text normal panic pc = text pc := by
  obtain ⟨a,b,c,d⟩ := free
  simp only [write,a,b,c,d,↓reduceIte]

/-- Emit the direct table, install its words and overlay the four callback
instructions. Fits specifies exactly when the resulting image is correct. -/
def install (l : Layout) (prior : Text) : Option Text := do
  let rows ← emit l
  let normal ← pair l 23 0 .doCall
  let panic ← pair l 25 2 .doCatch
  return write l (DispatchSites.install l prior rows) normal panic

theorem applied {l : Layout} (fit : Fits l) (prior : Text) :
    ∃ text, install l prior = some text ∧ Installed l prior text := by
  obtain ⟨range,agree,width,ranges,sep⟩ := fit
  obtain ⟨rows,ready⟩ := Option.isSome_iff_exists.mp ((DispatchSites.placement l).mpr range)
  obtain ⟨⟨a,b,first,call⟩,⟨c,d,second,catcher⟩⟩ := (DispatchSites.callbacks l).mpr ranges
  change pair l 23 0 .doCall = some (a,b) at first
  change pair l 25 2 .doCatch = some (c,d) at second
  let base := DispatchSites.install l prior rows
  let text := write l base (a,b) (c,d)
  obtain ⟨calls,unchanged⟩ := DispatchSites.applied ready agree prior
  refine ⟨text,?_,?_,?_,?_,?_,?_⟩
  · unfold install
    rw [ready,first,second]
    rfl
  · intro s h
    unfold text
    rw [kept (sep s h)]
    exact calls s h
  · intro s h
    have hit : DispatchNative.destination (s.pc l) (base (s.pc l)) = l s.dest :=
      (calls s h).native
    unfold text
    rw [kept (sep s h),hit]
    exact width s h
  · change pair l 23 0 .doCall = some (text (l .catchUnwind+92),text (l .catchUnwind+96)) ∧
      decode (l .catchUnwind+92) 0 (text (l .catchUnwind+92)) (text (l .catchUnwind+96)) = _
    simp [text,write]
    exact ⟨first,call⟩
  · change pair l 25 2 .doCatch = some (text (l .catchUnwind+100),text (l .catchUnwind+104)) ∧
      decode (l .catchUnwind+100) 2 (text (l .catchUnwind+100)) (text (l .catchUnwind+104)) = _
    simp [text,write]
    exact ⟨second,catcher⟩
  · intro pc free outside
    exact (kept outside base (a,b) (c,d)).trans (unchanged pc free)

theorem image (l : Layout) (prior : Text) :
    (∃ text, Installed l prior text) ↔ Fits l := by
  constructor
  · rintro ⟨_,ok⟩
    exact necessary ok
  · intro fit
    obtain ⟨text,_,ok⟩ := applied fit prior
    exact ⟨text,ok⟩

/-- Both callbacks contain BL instructions at word-aligned offsets.
Alignment of these sites forces alignment of each BLR target. -/
theorem aligned {l : Layout} (fit : Fits l) :
    l .doCall % 4 = 0 ∧ l .doCatch % 4 = 0 := by
  have witness (o : Symbol)
      (ok : sites.any (fun s => s.owner == o && s.offset % 4 == 0) = true) : l o % 4 = 0 := by
    obtain ⟨s,h,atSite⟩ := List.any_eq_true.mp ok
    simp only [Bool.and_eq_true,beq_iff_eq] at atSite
    have pc := (fit.1 s h).1
    rw [DispatchSites.Site.pc,atSite.1,Nat.add_mod,atSite.2,Nat.add_zero,Nat.mod_mod] at pc
    exact pc
  exact ⟨witness _ (by decide +kernel),witness _ (by decide +kernel)⟩

/-- With the prior text fixed, no instruction word is ambiguous. -/
theorem unique {l : Layout} {prior x y : Text}
    (a : Installed l prior x) (b : Installed l prior y) : x = y := by
  funext pc
  apply Classical.byContradiction
  intro different
  have free : ∀ s ∈ sites, pc ≠ s.pc l := by
    intro s member eq
    subst pc
    exact different (Option.some.inj ((a.calls s member).emitted.symm.trans
      (b.calls s member).emitted))
  obtain ⟨first,second⟩ := Prod.mk.inj (Option.some.inj (a.normal.1.symm.trans b.normal.1))
  obtain ⟨third,fourth⟩ := Prod.mk.inj (Option.some.inj (a.panic.1.symm.trans b.panic.1))
  have outside : Outside l pc :=
    ⟨fun e => different (e.symm ▸ first),fun e => different (e.symm ▸ second),
     fun e => different (e.symm ▸ third),fun e => different (e.symm ▸ fourth)⟩
  exact different ((a.unchanged pc free outside).trans (b.unchanged pc free outside).symm)

/-- Synthetic placement with a backward page displacement for do_call,
a forward one for do_catch, and the first ADD on the next page. -/
def exampleLayout (s : Symbol) : Nat :=
  match s with
  | .doCall => 0x1000
  | .catchUnwind => 0xffa0
  | _ => 0x20000 + 0x10000*s.ctorIdx

theorem feasible : Fits exampleLayout := by
  unfold Fits DispatchSites.Site.Fits Compatible Outside
  decide +kernel

def Verified : Prop :=
  Fits exampleLayout ∧ ∀ (l : Layout) (prior : Text),
    ((∃ text, Installed l prior text) ↔ Fits l) ∧
    (Fits l → l .doCall % 4 = 0 ∧ l .doCatch % 4 = 0) ∧
    (Fits l → ∃ text, install l prior = some text ∧ Installed l prior text) ∧
    ∀ x y, Installed l prior x → Installed l prior y → x = y

theorem verified : Verified :=
  ⟨feasible, fun l prior => ⟨image l prior,aligned,fun fit => applied fit prior,fun _ _ => unique⟩⟩

#print axioms distinct
#print axioms necessary
#print axioms kept
#print axioms applied
#print axioms image
#print axioms aligned
#print axioms unique
#print axioms feasible
#print axioms verified

end Fastpq.Security.DispatchImage
