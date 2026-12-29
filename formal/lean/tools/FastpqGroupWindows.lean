import FastpqGroupBuild
import FastpqGroupFlow

/-! Graviola's unsigned top digit and 63 signed lower windows.
The fixed triple occupies SP+64, the accumulator SP+160 and the variable
selection SP+288. Each of the six calls in a lower window reads the
result of the previous writes, including the in-place mixed addition. -/
namespace Fastpq.Security.GroupWindows
open GroupLookup (Stack index negative sign)
open GroupPointBase (Extended Bounded view val signed)
open GroupRecode (digit loop Stream)
open GroupVariable (Table row)
open GroupScan (Registers triple unpack)
open GroupDouble (window pdouble epdouble)
open GroupPoint (pepadd epadd)
open SignatureInput (Point affine mul prime add basePoint scale)
open GroupText (constants text)
open IteratorMapping (Process)
set_option maxRecDepth 16384
set_option maxHeartbeats 1800000

def variableRow (s : Stack) (i : Nat) := GroupVariable.raw (loop i) s (digit s false i)
def fixedRow (s : Stack) (i : Nat) := GroupLookup.raw (loop i) constants (digit s true i)
def entry (s : Stack) (i : Nat) := pepadd (variableRow s i) (fixedRow s i)

def variablePoint (s : Stack) (i : Nat) :=
  let d := digit s false i
  sign (negative (loop i) d) (view (GroupVariable.selected s (index (loop i) d)))

def fixedPoint (s : Stack) (i : Nat) :=
  let d := digit s true i
  sign (negative (loop i) d) (scale (index (loop i) d) basePoint)

/-- Recover affine coordinates from the signed Y−X and Y+X fields. -/
def coordinates (t : GroupBase.Triple) :=
  affine (mul (SignatureInput.sub t.plus t.minus) ((prime+1)/2))
    (mul (t.plus+t.minus) ((prime+1)/2))

def fixedAffine (s : Stack) (i : Nat) :=
  let d := digit s true i
  coordinates (GroupLookup.fields (negative (loop i) d) (index (loop i) d))

def summand (s : Stack) (i : Nat) := add (variablePoint s i) (fixedAffine s i)

private theorem prepared (r : Registers) (q : Point) (hr : GroupPoint.Three r)
    (h : GroupBase.Represents (GroupLookup.reduced (triple r)) q) :
    let a := coordinates (triple r)
    GroupPoint.AffineOf a.x a.y q ∧ GroupPoint.Precomputed r a.x a.y := by
  let x := mul (SignatureInput.sub (unpack r.2.1) (unpack r.1)) ((prime+1)/2)
  let y := mul (unpack r.2.1 + unpack r.1) ((prime+1)/2)
  obtain ⟨lo,hi,em,ep,ew,hx,hy,ht⟩ := h
  have lt (u v : Nat) : mul u v < prime := Nat.mod_lt _ (by decide : 0 < prime)
  change GroupPoint.AffineOf x y q ∧ GroupPoint.Precomputed r x y
  refine ⟨⟨lt _ _,lt _ _,lo,hi,hx,hy,ht⟩,⟨hr.1,?_⟩,⟨hr.2.1,?_⟩,hr.2.2,ew⟩
  · change unpack r.1 = SignatureInput.sub y x at em
    rw [val,em,SignatureInput.sub,Nat.mod_mod]
  · change unpack r.2.1 = (x+y)%prime at ep
    rw [val,ep,Nat.mod_mod]

theorem fixed (s : Stack) (i : Nat) (ok : GroupLookup.Valid (loop i) (digit s true i)) :
    let a := fixedAffine s i
    GroupPoint.AffineOf a.x a.y (fixedPoint s i) ∧
    GroupPoint.Precomputed (fixedRow s i) a.x a.y := by
  have rep : GroupBase.Represents (GroupLookup.reduced (triple (fixedRow s i))) (fixedPoint s i) := by
    rw [fixedRow,GroupLookup.values _ _ ok]
    exact GroupLookup.multiple _ _ (GroupLookup.magnitude _ _ ok)
  have ready := prepared _ _ (GroupPoint.lookupFits _ _ ok) rep
  rw [GroupLookup.values _ _ ok] at ready
  exact ready

theorem entry_eq (s : Stack) (i : Nat) (table : Table s)
    (v : GroupLookup.Valid (loop i) (digit s false i))
    (b : GroupLookup.Valid (loop i) (digit s true i)) :
    Bounded (entry s i) ∧ view (entry s i) = summand s i := by
  obtain ⟨_,ok,eq⟩ := GroupVariable.values _ _ _ v table
  obtain ⟨bound,e⟩ := GroupPoint.mixed _ _ _ _ ok (fixed _ _ b).2
  exact ⟨bound,e.trans (congrArg (fun p => add p (fixedAffine s i)) eq)⟩

def acc (s : Stack) : Nat → Extended
  | 0 => entry s 63
  | n+1 => epadd (window (acc s n)) (entry s (62-n))

def four (p : Point) : Point :=
  let f := GroupDouble.formula
  f (f (f (f p)))

def formula (s : Stack) : Nat → Point
  | 0 => summand s 63
  | n+1 => add (four (formula s n)) (summand s (62-n))

theorem evaluated (s : Stack) (k t : Nat) (table : Table s)
    (hk : Stream s false k) (ht : Stream s true t) (n : Nat) (hn : n ≤ 63) :
    Bounded (acc s n) ∧ view (acc s n) = formula s n := by
  have select (i : Nat) (hi : i < 64) := entry_eq s i table (hk.2 i hi) (ht.2 i hi)
  induction n with
  | zero => exact select 63 (by decide)
  | succ n ih =>
    obtain ⟨a,ea⟩ := ih (by omega)
    obtain ⟨d,ed⟩ := GroupDouble.window_eq _ a
    obtain ⟨b,eb⟩ := select (62-n) (by omega)
    obtain ⟨ok,e⟩ := GroupPoint.correct _ _ (signed d) (signed b)
    change view (window (acc s n)) = four (view (acc s n)) at ed
    rw [ed,ea,eb] at e
    exact ⟨ok,e⟩

/-- Shift the eight paired stores from the selected point at SP+288
to the accumulator at SP+160. -/
def put (s : Stack) (p : Extended) : Stack := fun i =>
  GroupVariable.store (fun j => s (j-128)) p (i+128)

def loaded (s : Stack) := GroupVariable.load s 160

def Stable (s t : Stack) := ∀ j, j < 64 ∨ 416 ≤ j → t j = s j

theorem stored (s : Stack) (p : Extended) :
    loaded (put s p) = p ∧
    (∀ j, j < 160 ∨ 288 ≤ j → put s p j = s j) ∧
    GroupVariable.loaded (put s p) = GroupVariable.loaded s ∧
    GroupLookup.loaded (put s p) = GroupLookup.loaded s := by
  refine ⟨rfl,?_,rfl,rfl⟩
  intro j hj
  unfold put
  rw [(GroupVariable.stored _ _).2 _ (by omega),Nat.add_sub_cancel]

private theorem afterPut {s t : Stack} (h : Stable s t) (p : Extended) :
    Stable s (put t p) :=
  fun j hj => ((stored _ _).2.1 j (by omega)).trans (h j hj)

private theorem afterBase {s t : Stack} (h : Stable s t) (r : Registers) :
    Stable s (GroupLookup.store t r) :=
  fun j hj => ((GroupLookup.stored _ _).2 j (by omega)).trans (h j hj)

private theorem afterTable {s t : Stack} (h : Stable s t) (p : Extended) :
    Stable s (GroupVariable.store t p) :=
  fun j hj => ((GroupVariable.stored _ _).2 j (by omega)).trans (h j hj)

private theorem sameFixed {s t : Stack} (h : Stable s t) (i : Nat) (hi : i < 64) :
    fixedRow t i = fixedRow s i := by
  rw [fixedRow,fixedRow,GroupRecode.stable _ _ (fun j hj => h j (.inl hj)) _ _ hi]

private theorem sameVariable {s t : Stack} (h : Stable s t) (i : Nat) (hi : i < 64) :
    variableRow t i = variableRow s i := by
  rw [variableRow,variableRow,GroupRecode.stable _ _ (fun j hj => h j (.inl hj)) _ _ hi]
  have same := GroupVariable.sameRows s t (fun j hj => h j (.inr hj))
  simp only [GroupVariable.raw,GroupVariable.rows,same]

def lookups (s : Stack) (i : Nat) :=
  let t := GroupLookup.store s (fixedRow s i)
  GroupVariable.store t (variableRow t i)

def mixed (s : Stack) := pepadd (GroupVariable.loaded s) (GroupLookup.loaded s)

theorem inputs {s t : Stack} (h : Stable s t) (i : Nat) (hi : i < 64) :
    Stable s (lookups t i) ∧ loaded (lookups t i) = loaded t ∧
    mixed (lookups t i) = entry s i := by
  let u := GroupLookup.store t (fixedRow t i)
  have b := afterBase h (fixedRow t i)
  have v : GroupVariable.loaded (lookups t i) = variableRow s i :=
    (GroupVariable.stored u (variableRow u i)).1.trans (sameVariable b i hi)
  have f : GroupLookup.loaded (lookups t i) = fixedRow s i := by
    change GroupLookup.loaded u = _
    exact (GroupLookup.stored _ _).1.trans (sameFixed h i hi)
  refine ⟨afterTable b _,rfl,?_⟩
  rw [mixed,v,f,entry]

/-- First initialize the accumulator directly from the mixed sum.
Each later iteration executes pdouble, both scans, pdouble, pepadd,
pdouble, epdouble and epadd in that order. -/
def top (s : Stack) :=
  let t := lookups s 63
  put t (mixed t)

def turn (s : Stack) (i : Nat) :=
  let s := put s (pdouble (loaded s))
  let s := lookups s i
  let s := put s (pdouble (loaded s))
  let s := GroupVariable.store s (mixed s)
  let s := put s (pdouble (loaded s))
  let s := put s (epdouble (loaded s))
  put s (epadd (loaded s) (GroupVariable.loaded s))

def run (s : Stack) : Nat → Stack
  | 0 => top s
  | n+1 => turn (run s n) (62-n)

private theorem readAcc (s : Stack) (p : Extended) : loaded (put s p) = p := (stored s p).1
private theorem keepAcc (s : Stack) (p : Extended) :
    loaded (GroupVariable.store s p) = loaded s := rfl
private theorem keepTable (s : Stack) (p : Extended) :
    GroupVariable.loaded (put s p) = GroupVariable.loaded s := (stored s p).2.2.1
private theorem readTable (s : Stack) (p : Extended) :
    GroupVariable.loaded (GroupVariable.store s p) = p := (GroupVariable.stored s p).1
private theorem keepMixed (s : Stack) (p : Extended) : mixed (put s p) = mixed s := by
  rw [mixed,keepTable,(stored s p).2.2.2,mixed]

theorem turn_eq {s t : Stack} (h : Stable s t) (i : Nat) (hi : i < 64) :
    Stable s (turn t i) ∧
    loaded (turn t i) = epadd (window (loaded t)) (entry s i) := by
  let a := pdouble (loaded t)
  let t1 := put t a
  let t2 := lookups t1 i
  let b := pdouble (loaded t2)
  let t3 := put t2 b
  let c := mixed t3
  let t4 := GroupVariable.store t3 c
  let d := pdouble (loaded t4)
  let t5 := put t4 d
  let e := epdouble (loaded t5)
  let t6 := put t5 e
  let f := epadd (loaded t6) (GroupVariable.loaded t6)
  obtain ⟨frame,r2,m2⟩ := inputs (afterPut h a) i hi
  have rb : b = pdouble a := congrArg pdouble (r2.trans (readAcc t a))
  have rc : c = entry s i := (keepMixed t2 b).trans m2
  have rd : d = pdouble (pdouble a) :=
    congrArg pdouble (((keepAcc t3 c).trans (readAcc t2 b)).trans rb)
  have re : loaded t6 = window (loaded t) :=
    (readAcc t5 e).trans (congrArg epdouble ((readAcc t4 d).trans rd))
  have rm : GroupVariable.loaded t6 = entry s i :=
    (keepTable t5 e).trans ((keepTable t4 d).trans ((readTable t3 c).trans rc))
  have out : loaded (put t6 f) = epadd (window (loaded t)) (entry s i) :=
    (readAcc t6 f).trans ((congrArg (fun p => epadd p (GroupVariable.loaded t6)) re).trans
      (congrArg (epadd (window (loaded t))) rm))
  exact ⟨afterPut (afterPut (afterPut (afterTable (afterPut frame b) c) d) e) f,out⟩

theorem history (s : Stack) (n : Nat) (hn : n ≤ 63) :
    Stable s (run s n) ∧ loaded (run s n) = acc s n := by
  induction n with
  | zero =>
    obtain ⟨frame,_,e⟩ := inputs (s := s) (t := s) (fun _ _ => rfl) 63 (by decide)
    exact ⟨afterPut frame _,(readAcc _ _).trans e⟩
  | succ n ih =>
    obtain ⟨h,e⟩ := ih (by omega)
    obtain ⟨frame,out⟩ := turn_eq h (62-n) (by omega)
    rw [e] at out
    exact ⟨frame,out⟩

theorem result (s : Stack) (k t : Nat) (table : Table s)
    (hk : Stream s false k) (ht : Stream s true t) :
    loaded (run s 63) = acc s 63 ∧ Bounded (acc s 63) ∧ view (acc s 63) = formula s 63 :=
  ⟨(history s 63 (by decide)).2,evaluated s k t table hk ht 63 (by decide)⟩

/-- Decode each block between scans. A caller must set both pointers
for a doubling and all three for an addition. The two mixed calls
differ in their destinations. -/
inductive Action where
  | initialize
  | partialDouble
  | combine
  | fullDouble
  | accumulate
  deriving DecidableEq

private def ptr (r off : Nat) := 0x910003e0 + 1024*off + r

def decode : Nat → List Nat → Option (List Action)
  | _, [] => some []
  | pc, a::b::c::rest => do
    if a = ptr 22 160 ∧ b = ptr 23 160 then
      if GroupBuild.branches (pc+2) 3099 c then
        return .partialDouble :: (← decode (pc+3) rest)
      else if GroupBuild.branches (pc+2) 2338 c then
        return .fullDouble :: (← decode (pc+3) rest)
      else
        let br::tail := rest | none
        guard (c = ptr 24 288 ∧ GroupBuild.branches (pc+3) 3766 br)
        return .accumulate :: (← decode (pc+4) tail)
    else
      let br::tail := rest | none
      guard (b = ptr 23 288 ∧ c = ptr 24 64 ∧ GroupBuild.branches (pc+3) 4775 br)
      guard (a = ptr 22 160 ∨ a = ptr 22 288)
      let op := if a = ptr 22 160 then Action.initialize else Action.combine
      return op :: (← decode (pc+4) tail)
  | _, _ => none

def beginCalls : List Action := [.initialize]
def before : List Action := [.partialDouble]
def after : List Action := [.partialDouble,.combine,.partialDouble,.fullDouble,.accumulate]

def calls (ws : List Nat) (pc n : Nat) := decode pc ((ws.drop pc).take n)

theorem sites : calls text 609 4 = some beginCalls ∧ calls text 614 3 = some before ∧
    calls text 1080 17 = some after := by decide +kernel

open GroupBuild (Frame)

@[noinline] def applyCall (s : Frame) : Action → Frame
  | .initialize => ⟨put s.cells (mixed s.cells)⟩
  | .partialDouble => ⟨put s.cells (pdouble (loaded s.cells))⟩
  | .combine => ⟨GroupVariable.store s.cells (mixed s.cells)⟩
  | .fullDouble => ⟨put s.cells (epdouble (loaded s.cells))⟩
  | .accumulate => ⟨put s.cells (epadd (loaded s.cells) (GroupVariable.loaded s.cells))⟩

@[noinline] def select (s : Frame) (i : Nat) : Frame :=
  let t := GroupLookup.store s.cells (fixedRow s.cells i)
  ⟨GroupVariable.store t (variableRow t i)⟩

/-- Read the digit streams and table directly from their unchanged slots.
Only the three scratch regions need the preceding iteration's stores. -/
def reuse (s : Stack) (t : Frame) : Frame :=
  ⟨fun j => if j < 64 ∨ 416 ≤ j then s j else t.cells j⟩

private theorem reuse_eq (s t : Stack) (h : Stable s t) : reuse s ⟨t⟩ = ⟨t⟩ := by
  unfold reuse
  congr 1
  funext j
  split
  · exact (h j (by assumption)).symm
  · rfl

def chain (init pre post : List Action) (s : Stack) : Nat → Frame
  | 0 => init.foldl applyCall (select ⟨s⟩ 63)
  | n+1 =>
    let t := pre.foldl applyCall (reuse s (chain init pre post s n))
    post.foldl applyCall (select t (62-n))

theorem dispatch (s : Stack) (n : Nat) (hn : n ≤ 63) :
    chain beginCalls before after s n = ⟨run s n⟩ := by
  induction n with
  | zero =>
    simp only [chain,beginCalls,List.foldl_cons,List.foldl_nil,applyCall,run,top,select,lookups]
  | succ n ih =>
    rw [chain,ih (by omega),reuse_eq s _ (history s n (by omega)).1,run]
    simp only [before,after,List.foldl_cons,List.foldl_nil,applyCall,turn,select,lookups]

def Code (ws : List Nat) : Prop :=
  GroupRecode.Code ws ∧ GroupLookup.matchesCode ws false ∧ GroupLookup.matchesCode ws true ∧
  GroupVariable.matchesCode ws false ∧ GroupVariable.matchesCode ws true
  deriving Decidable

theorem code : Code text :=
  ⟨GroupRecode.sites,GroupLookup.sites false,GroupLookup.sites true,
    GroupVariable.sites false,GroupVariable.sites true⟩

def program (m : Process) (slide : Nat) : Option (List Action × List Action × List Action × Nat) := do
  let ws ← ContextLink.words m (slide+GroupText.entry) 5546
  guard (Code ws)
  let init ← calls ws 609 4
  let pre ← calls ws 614 3
  let post ← calls ws 1080 17
  let cost ← GroupFlow.analyze (GroupDecode.scan 0 ws)
  return (init,pre,post,cost.windows)

theorem linked {m : Process} {slide : Nat} (h : GroupLink.Mapped m slide)
    (v : ScalarLink.Valid slide) :
    program m slide = some (beginCalls,before,after,63) := by
  obtain ⟨a,b,c⟩ := sites
  have cost : GroupFlow.analyze (GroupDecode.scan 0 text) = some GroupFlow.exactCost := by
    rw [GroupDecode.projected,GroupFlow.counted]
  simp only [program,GroupLink.group h v,bind,Option.bind_some,guard,code,↓reduceIte,pure,
    a,b,c,cost,GroupFlow.exactCost]

def execute (m : Process) (slide : Nat) (s : Stack) : Option Stack :=
  (program m slide).map fun p => (chain p.1 p.2.1 p.2.2.1 s p.2.2.2).cells

theorem fetch {m : Process} {slide : Nat} (h : GroupLink.Mapped m slide)
    (v : ScalarLink.Valid slide) (s : Stack) :
    execute m slide s = some (run s 63) := by
  rw [execute,linked h v,Option.map_some]
  rw [dispatch s 63 (by decide)]

theorem count :
    (List.range 7).length + beginCalls.length +
      GroupFlow.exactCost.windows * (before.length + after.length) = GroupFlow.exactCost.calls ∧
    GroupFlow.exactCost.calls = 386 := ⟨rfl,rfl⟩

/-- The two input streams and the original table are live through the
last iteration. Every earlier accumulator satisfies the same bounds. -/
def Invariant (s : Stack) (n : Nat) :=
  Stable s (run s n) ∧ Table (run s n) ∧
  (∀ i, row (run s n) i = row s i) ∧
  (∀ b i, i < 64 → digit (run s n) b i = digit s b i) ∧
  loaded (run s n) = acc s n ∧ Bounded (acc s n) ∧ view (acc s n) = formula s n

theorem invariant (s : Stack) (k t : Nat) (table : Table s)
    (hk : Stream s false k) (ht : Stream s true t) (n : Nat) (hn : n ≤ 63) :
    Invariant s n := by
  obtain ⟨frame,read⟩ := history s n hn
  have same := GroupVariable.sameRows s (run s n) (fun j hj => frame j (.inr hj))
  refine ⟨frame,?_,same,GroupRecode.stable s _ (fun j hj => frame j (.inl hj)),
    read,evaluated s k t table hk ht n hn⟩
  intro i hi
  rw [same]
  exact table i hi

def Checked : Prop :=
  (List.range 7).length + beginCalls.length +
    GroupFlow.exactCost.windows * (before.length + after.length) = GroupFlow.exactCost.calls ∧
  GroupFlow.exactCost.calls = 386 ∧
  ∀ m slide, GroupLink.Mapped m slide → ScalarLink.Valid slide →
  GroupFlow.trace m slide = some GroupFlow.exactCost ∧
  program m slide = some (beginCalls,before,after,63) ∧
  ∀ s k t, Table s → Stream s false k → Stream s true t →
    execute m slide s = some (run s 63) ∧
    (∀ i, i < 64 → GroupPoint.AffineOf (fixedAffine s i).x (fixedAffine s i).y
      (fixedPoint s i) ∧ Bounded (entry s i) ∧ view (entry s i) = summand s i) ∧
    (∀ n, n ≤ 63 → Invariant s n) ∧
    view (loaded (run s 63)) = formula s 63

theorem checked : Checked := by
  refine ⟨count.1,count.2,?_⟩
  intro m slide h v
  refine ⟨GroupFlow.linked h v,linked h v,?_⟩
  intro s k t table hk ht
  obtain ⟨out,_,eq⟩ := result s k t table hk ht
  exact ⟨fetch h v s,fun i hi => ⟨(fixed _ _ (ht.2 i hi)).1,
    entry_eq _ _ table (hk.2 i hi) (ht.2 i hi)⟩,invariant s k t table hk ht,
    (congrArg view out).trans eq⟩

end Fastpq.Security.GroupWindows
