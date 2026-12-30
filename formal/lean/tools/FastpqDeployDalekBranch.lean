import FastpqDeployDalekGraph

/-! Encode each direct inter-function branch from a symbol layout.
The displacement is a signed word count relative to the instruction PC.
The range test uses exact natural-number inequalities, including at the
lower end of the address space. No truncated subtraction can turn a
negative destination into a branch to zero. -/
namespace Fastpq.Security.DeployDalekBranch
open DeployDalekGraph
set_option maxHeartbeats 2400000
set_option maxRecDepth 32000

def opcode (link : Bool) : Nat := if link then 37 else 5

def fits (pc dst : Nat) : Prop :=
  pc%4 = 0 ∧ dst%4 = 0 ∧ pc ≤ dst+2^27 ∧ dst < pc+2^27
  deriving Decidable

/-- Alignment and the signed displacement are the constraints for a
direct fixup. A separate image condition bounds PC, PC+4 and targets. -/
def encode (link : Bool) (pc dst : Nat) : Option Nat :=
  if fits pc dst then some (opcode link * 2^26 + (dst+2^28-pc)%2^28/4) else none

def resolves (link : Bool) (pc dst w : Nat) : Prop :=
  pc%4 = 0 ∧ w/2^26 = opcode link ∧
    if w%2^26 < 2^25 then dst = pc+4*(w%2^26)
    else dst+2^28 = pc+4*(w%2^26)

theorem correct (link : Bool) (pc dst w : Nat) :
    encode link pc dst = some w ↔ resolves link pc dst w := by
  by_cases h : fits pc dst <;> by_cases k : w%2^26 < 2^25 <;>
    simp only [encode,h,resolves,k,↓reduceIte,Option.some.injEq,reduceCtorEq] <;>
    unfold fits at h <;> constructor <;> intro hw <;> first | contradiction | omega

theorem observed (link : Bool) (pc dst w : Nat) (h : resolves link pc dst w) :
    w < 2^32 ∧ GuardControl.target pc w = dst := by
  simp only [resolves,opcode,GuardControl.target] at *
  split at h <;> split at h <;> split <;> omega

theorem unambiguous {link : Bool} {pc dst x y : Nat}
    (a : resolves link pc dst x) (b : resolves link pc dst y) : x = y :=
  Option.some.inj (((correct _ _ _ _).mpr a).symm.trans ((correct _ _ _ _).mpr b))

theorem shifted (link : Bool) (pc dst slide : Nat) (aligned : slide%4 = 0) :
    encode link (slide+pc) (slide+dst) = encode link pc dst := by
  have range : fits (slide+pc) (slide+dst) ↔ fits pc dst := by unfold fits;omega
  simp only [encode,range,show slide+dst+2^28-(slide+pc) = dst+2^28-pc by omega]

/-- Each relocation uses the index within its source symbol. The observed
word is read separately and never enters the encoder. -/
structure Edge where
  source : Option Fn
  index : Nat
  link : Bool
  dest : Fn

def base : Option Fn → Nat
  | none => DeployWords.validateEntry
  | some f => entry f

def text : Option Fn → List Nat
  | none => DeployWords.validate
  | some f => code f

def edges : List Edge :=
  [⟨none,31,true,.decompress⟩,⟨none,54,true,.smallOrder⟩] ++
  (all.flatMap fun f => (calls f).map fun (i,g) => ⟨some f,i,true,g⟩) ++
  [⟨some .ctEq,213,false,.blackBox⟩]

abbrev Layout := Option Fn → Nat
def pc (layout : Layout) (e : Edge) := layout e.source+4*e.index
def destination (layout : Layout) (e : Edge) := layout (some e.dest)
def word (layout : Layout) (e : Edge) := encode e.link (pc layout e) (destination layout e)
def read (e : Edge) := (text e.source)[e.index]?
def expected (e : Edge) := (read e).getD 0
def install (layout : Layout) (xs : List Edge) := xs.mapM (word layout)

def Installed (layout : Layout) : List Edge → List Nat → Prop
  | [],[] => True
  | e::es,w::ws => resolves e.link (pc layout e) (destination layout e) w ∧ Installed layout es ws
  | _,_ => False

theorem exactWords (layout : Layout) (xs : List Edge) (ws : List Nat) :
    install layout xs = some ws ↔ Installed layout xs ws := by
  induction xs generalizing ws with
  | nil => cases ws <;> simp [install,Installed]
  | cons e es ih =>
    have step : install layout (e::es) =
        (word layout e).bind fun w => (install layout es).map (w :: ·) := by
      simp only [install,List.mapM_cons]
      cases word layout e <;> cases List.mapM (word layout) es <;> rfl
    rw [step]
    cases ws with
    | nil => simp [Installed,Option.bind_eq_some_iff,Option.map_eq_some_iff]
    | cons w ws =>
      simp only [Installed,← ih,← correct,Option.bind_eq_some_iff,Option.map_eq_some_iff,
        List.cons.injEq,word]
      constructor
      · rintro ⟨_,he,_,hs,rfl,rfl⟩
        exact ⟨he,hs⟩
      · rintro ⟨he,hs⟩
        exact ⟨w,he,ws,hs,rfl,rfl⟩

theorem possible (layout : Layout) (xs : List Edge) :
    (∃ ws, Installed layout xs ws) ↔
      ∀ e ∈ xs, fits (pc layout e) (destination layout e) := by
  induction xs with
  | nil => exact ⟨by simp,fun _ => ⟨[],trivial⟩⟩
  | cons e es ih =>
    simp only [List.forall_mem_cons]
    constructor
    · rintro ⟨_|⟨w,ws⟩,h⟩
      · contradiction
      rw [Installed,← correct] at h
      refine ⟨?_,ih.mp ⟨ws,h.2⟩⟩
      have eq := h.1
      unfold encode at eq
      split at eq <;> first | assumption | contradiction
    · rintro ⟨ok,rest⟩
      obtain ⟨ws,hs⟩ := ih.mpr rest
      refine ⟨(opcode e.link * 2^26 +
        (destination layout e+2^28-pc layout e)%2^28/4)::ws,?_,hs⟩
      rw [← correct]; simp only [encode,ok,↓reduceIte]

theorem uniqueWords {layout : Layout} {xs : List Edge} {a b : List Nat}
    (ha : Installed layout xs a) (hb : Installed layout xs b) : a = b :=
  Option.some.inj (((exactWords _ _ _).mpr ha).symm.trans ((exactWords _ _ _).mpr hb))

theorem pinned : edges.length = 96 ∧
    edges.all (fun e => (read e).isSome && word base e == read e &&
      pc base e + 4 < limit && destination base e < limit) = true ∧
    (edges.map (pc base)).eraseDups.length = 96 := by decide +kernel

def placed (slide : Nat) : Layout := fun f => slide+base f

theorem relocated (slide : Nat) (aligned : slide%4096 = 0) (e : Edge) (h : e ∈ edges) :
    word (placed slide) e = some (expected e) := by
  have a := List.all_eq_true.mp pinned.2.1 e h
  simp only [Bool.and_eq_true,beq_iff_eq] at a
  have eq : word (placed slide) e = word base e := by
    simp only [word,pc,destination,placed,Nat.add_assoc]
    exact shifted _ _ _ _ (by omega)
  rw [eq,a.1.1.2,expected]
  cases k : read e with
  | none => rw [k] at a; simp at a
  | some w => rfl

theorem target (slide : Nat) (aligned : slide%4096 = 0) (room : slide+limit ≤ 2^64)
    (e : Edge) (h : e ∈ edges) :
    pc (placed slide) e + 4 < 2^64 ∧ expected e < 2^32 ∧
    GuardControl.target (pc (placed slide) e) (expected e) = destination (placed slide) e ∧
    destination (placed slide) e < 2^64 := by
  have a := List.all_eq_true.mp pinned.2.1 e h
  simp only [Bool.and_eq_true,decide_eq_true_eq] at a
  have res := observed _ _ _ _ ((correct _ _ _ _).mp (relocated slide aligned e h))
  refine ⟨?_,res.1,res.2,?_⟩ <;> simp only [pc,placed,destination] at * <;> omega

theorem rebuilt (slide : Nat) (aligned : slide%4096 = 0) :
    Installed (placed slide) edges (edges.map expected) := by
  suffices ∀ xs : List Edge, xs ⊆ edges → Installed (placed slide) xs (xs.map expected) from
    this edges (List.Subset.refl _)
  intro xs
  induction xs with
  | nil => exact fun _ => trivial
  | cons e es ih =>
    intro sub
    rw [List.map_cons,Installed,← correct]
    exact ⟨relocated _ aligned e (sub (by simp)),ih (fun _ h => sub (List.mem_cons_of_mem _ h))⟩

#print axioms correct
#print axioms observed
#print axioms unambiguous
#print axioms shifted
#print axioms exactWords
#print axioms possible
#print axioms uniqueWords
#print axioms pinned
#print axioms relocated
#print axioms target
#print axioms rebuilt

structure Certificate (slide : Nat) : Prop where
  reconstructed : install (placed slide) edges = some (edges.map expected)
  unique : ∀ ws, Installed (placed slide) edges ws → ws = edges.map expected
  rebased : ∀ layout : Layout, (∃ ws, install layout edges = some ws) ↔
    ∀ e ∈ edges, fits (pc layout e) (destination layout e)
  bounded : slide+limit ≤ 2^64 → ∀ e ∈ edges,
    pc (placed slide) e + 4 < 2^64 ∧ expected e < 2^32 ∧
    GuardControl.target (pc (placed slide) e) (expected e) = destination (placed slide) e ∧
    destination (placed slide) e < 2^64

theorem certified (slide : Nat) (aligned : slide%4096 = 0) : Certificate slide := by
  have done := rebuilt slide aligned
  refine ⟨(exactWords _ _ _).mpr done,fun _ h => uniqueWords h done,?_,target slide aligned⟩
  intro layout
  simp only [exactWords,possible]

#print axioms certified
end Fastpq.Security.DeployDalekBranch
