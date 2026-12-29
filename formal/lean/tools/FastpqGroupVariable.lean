import FastpqGroupPointBase
import FastpqGroupRecode

/-! Graviola's two scans of the variable-point table. X22 advances by
128 bytes per row. The loop forms the sign mask in X21 and negates X and W
independently, reusing X16 for the low-word correction. The table occupies
SP + 416 through SP + 1439. The selected row goes immediately below it. -/
namespace Fastpq.Security.GroupVariable
open IteratorMapping (Process)
open GroupText (entry text)
open GroupScan (Pair Field one zero unpack csel)
open GroupWords (Fits bound)
open GroupPointBase (Extended Tight Bounded Signed val view)
open GroupLookup (Stack adjust mask index negative sign Valid)
open SignatureInput (prime)
set_option maxRecDepth 16384
set_option maxHeartbeats 1300000

def identity : Extended := ⟨zero,one,one,zero⟩

theorem neutral : Bounded identity ∧ view identity = SignatureInput.affine 0 1 := by
  unfold Bounded Tight Fits
  exact ⟨by decide,rfl⟩

def pair (s : Stack) (p : Nat) : Pair := (s p,s (p+8))

def field (s : Stack) (p : Nat) : Field := (pair s p,pair s (p+16))

def load (s : Stack) (p : Nat) : Extended :=
  ⟨field s p,field s (p+32),field s (p+64),field s (p+96)⟩

def row (s : Stack) (i : Nat) := load s (416+128*i)

def Table (s : Stack) : Prop := ∀ i, i < 8 → Bounded (row s i)

theorem reads (i j : Nat) (hi : i < 8) (hj : j < 8) :
    416 + 128*i + 16*j + 16 ≤ 1440 ∧ (416 + 128*i + 16*j)%16 = 0 := by omega

def choose (ne : Bool) (r t : Field) : Field :=
  (csel ne r.1 t.1,csel ne r.2 t.2)

def visit (s : Stack) (k : Nat) (r : Extended) (i : Nat) : Extended :=
  let ne := decide (k ≠ i+1)
  let t := row s i
  ⟨choose ne r.x t.x,choose ne r.y t.y,choose ne r.z t.z,choose ne r.w t.w⟩

theorem step (s : Stack) (k : Nat) (r : Extended) (i : Nat) :
    visit s k r i = if k = i+1 then row s i else r := by
  by_cases h : k = i+1 <;> simp [visit,h,choose,csel]

def scan (s : Stack) (k n : Nat) := (List.range n).foldl (visit s k) identity

theorem rows (s : Stack) (k n : Nat) : scan s k n =
    if 0 < k ∧ k ≤ n then row s (k-1) else identity := by
  induction n with
  | zero => simp [scan]; omega
  | succ n ih =>
    rw [scan,List.range_succ,List.foldl_append,List.foldl_cons,List.foldl_nil,step,
      ← scan,ih]
    by_cases h : k = n+1
    · simp [h]
    · have same : k ≤ n+1 ↔ k ≤ n := by omega
      simp only [same,h,↓reduceIte]

def selected (s : Stack) (k : Nat) := if k = 0 then identity else row s (k-1)

theorem selection (s : Stack) (k : Nat) (hk : k < 9) :
    scan s k 8 = selected s k := by
  rw [rows,selected]
  by_cases h : k = 0
  · simp [h]
  · simp [h,show 0 < k by omega,show k ≤ 8 by omega]

theorem bounded (s : Stack) (k : Nat) (hk : k < 9) (h : Table s) :
    Bounded (selected s k) := by
  unfold selected
  split
  · exact neutral.1
  · exact h _ (by omega)

/-- Four EORs followed by SUBS, SBCS, SBCS, SBC. -/
def flip (cf : Nat) (x : Field) : Field :=
  ((x.1.1 ^^^ cf,x.1.2 ^^^ cf),(x.2.1 ^^^ cf,x.2.2 ^^^ cf))

def correct (cf x16 : Nat) (x : Field) : Field :=
  (GroupLinear.diff (flip cf x) (GroupLinear.low x16)).1

def changeSign (cf : Nat) (p : Extended) : Extended :=
  let x16 := 37 &&& cf
  ⟨correct cf x16 p.x,p.y,p.z,correct cf x16 p.w⟩

private theorem complement (x : Nat) (hx : x < 2^64) :
    x ^^^ (2^64-1) = 2^64-1-x := by
  have h := BitVec.toNat_xor (BitVec.ofNat 64 x) (BitVec.allOnes 64)
  rw [BitVec.xor_allOnes,BitVec.toNat_not,BitVec.toNat_allOnes,
    BitVec.toNat_ofNat,Nat.mod_eq_of_lt hx] at h
  exact h.symm

theorem flipped (neg : Bool) (x : Field) (h : Fits x) :
    Fits (flip (mask neg) x) ∧ unpack (flip (mask neg) x) =
      if neg then 2^256-1-unpack x else unpack x := by
  cases neg
  · simpa [flip,mask] using h
  · obtain ⟨a,b,c,d⟩ := h
    simp only [Fits,flip,mask,unpack,↓reduceIte,complement _ a,complement _ b,
      complement _ c,complement _ d]
    omega

theorem corrected (neg : Bool) (x : Field) (h : Tight x) :
    let y := correct (mask neg) (37 &&& mask neg) x
    Fits y ∧ unpack y = (if neg then 2*prime-unpack x else unpack x) ∧
      unpack y ≤ 2*prime ∧ val y = (if neg then SignatureInput.neg (val x) else val x) := by
  obtain ⟨fits,lt⟩ := h
  obtain ⟨ok,e⟩ := flipped neg x fits
  let t := GroupLinear.low (37 &&& mask neg)
  have tfit : Fits t := by unfold Fits; cases neg <;> decide
  have tn : unpack t = if neg then 37 else 0 := by cases neg <;> rfl
  obtain ⟨out,c,f⟩ := GroupLinear.diff_eq _ t ok tfit
  have lim := bound out
  let y := correct (mask neg) (37 &&& mask neg) x
  have eq : unpack y = (if neg then 2*prime-unpack x else unpack x) := by
    change unpack (GroupLinear.diff (flip (mask neg) x) t).1 = _
    unfold prime at lt ⊢
    cases neg <;> simp only [Bool.false_eq_true,↓reduceIte] at tn e ⊢ <;> omega
  refine ⟨out,eq,?_,?_⟩
  · rw [eq]
    split <;> omega
  · unfold val
    rw [eq]
    cases neg
    · rfl
    · simp only [↓reduceIte,SignatureInput.neg]
      unfold prime at lt ⊢
      omega

/-- The upper bound for a negated zero is inclusive. Y and Z retain
their original four words. -/
def Exact (neg : Bool) (p q : Extended) : Prop :=
  unpack q.x = (if neg then 2*prime-unpack p.x else unpack p.x) ∧
  q.y = p.y ∧ q.z = p.z ∧
  unpack q.w = (if neg then 2*prime-unpack p.w else unpack p.w)

theorem signed (neg : Bool) (p : Extended) (h : Bounded p) :
    let q := changeSign (mask neg) p
    Exact neg p q ∧ Signed q ∧ view q = sign neg (view p) := by
  obtain ⟨hx,ex,lx,vx⟩ := corrected neg _ h.1
  obtain ⟨hw,ew,lw,vw⟩ := corrected neg _ h.2.2.2
  refine ⟨⟨ex,rfl,rfl,ew⟩,⟨⟨hx,lx⟩,h.2.1,h.2.2.1,hw,lw⟩,?_⟩
  simp only [view,changeSign,vx,vw]
  cases neg <;> rfl

def raw (loop : Bool) (s : Stack) (d : Nat) : Extended :=
  if loop then changeSign (adjust d).2 (scan s (adjust d).1 8) else scan s d 8

theorem values (loop : Bool) (s : Stack) (d : Nat) (ok : Valid loop d) (h : Table s) :
    let p := selected s (index loop d)
    let q := raw loop s d
    Exact (negative loop d) p q ∧ Signed q ∧ view q = sign (negative loop d) (view p) := by
  have hk := GroupLookup.magnitude _ _ ok
  have hp := bounded s _ hk h
  cases loop
  · simp only [raw,Bool.false_eq_true,↓reduceIte,selection s d ok]
    exact ⟨⟨rfl,rfl,rfl,rfl⟩,GroupPointBase.signed hp,rfl⟩
  · simp only [raw,↓reduceIte,GroupLookup.digit d ok,selection _ _ hk]
    exact signed _ _ hp

def loaded (s : Stack) := load s 288

/-- STP X0,X1 through STP X14,X15. Offsets are measured in bytes. -/
def store (s : Stack) (p : Extended) : Stack := fun i =>
  match i with
  | 288 => p.x.1.1
  | 296 => p.x.1.2
  | 304 => p.x.2.1
  | 312 => p.x.2.2
  | 320 => p.y.1.1
  | 328 => p.y.1.2
  | 336 => p.y.2.1
  | 344 => p.y.2.2
  | 352 => p.z.1.1
  | 360 => p.z.1.2
  | 368 => p.z.2.1
  | 376 => p.z.2.2
  | 384 => p.w.1.1
  | 392 => p.w.1.2
  | 400 => p.w.2.1
  | 408 => p.w.2.2
  | _ => s i

theorem stored (s : Stack) (p : Extended) : loaded (store s p) = p ∧
    ∀ i, i < 288 ∨ 416 ≤ i → store s p i = s i := by
  refine ⟨rfl,?_⟩
  intro i h
  unfold store
  split <;> first | rfl | omega

theorem sameRows (s t : Stack) (unchanged : ∀ i, 416 ≤ i → t i = s i) (i : Nat) :
    row t i = row s i := by
  simp only [row,load,field,pair]
  simp (disch := omega) only [unchanged]

def initial : List Nat :=
  [0x910683f6] ++ (List.range 16).map fun i =>
    (if i = 4 ∨ i = 8 then 0xd2800020 else 0xaa1f03e0) + i

/-- LDP X16, X17, [X22, #16j] and two CSEL NE instructions. -/
def pairCode (j : Nat) : List Nat :=
  [0xa9400000 + 2*j*32768 + 17*1024 + 22*32 + 16,
   0x9a801000 + 16*65536 + 2*j*32 + 2*j,
   0x9a801000 + 17*65536 + (2*j+1)*32 + 2*j+1]

def rowCode (i : Nat) : List Nat :=
  [0xf100029f + (i+1)*1024] ++ (List.range 8).flatMap pairCode ++
    if i = 7 then [] else [0x910002d6 + 128*1024]

def invert : List Nat := [
  0xca150000,0xca150021,0xca150042,0xca150063,0xd28004b0,0x8a150210,
  0xeb100000,0xfa1f0021,0xfa1f0042,0xda1f0063,
  0xca15018c,0xca1501ad,0xca1501ce,0xca1501ef,
  0xeb10018c,0xfa1f01ad,0xfa1f01ce,0xda1f01ef]

def stores : List Nat :=
  (List.range 8).map fun i =>
    0xa9000000 + (36+2*i)*32768 + (2*i+1)*1024 + 31*32 + 2*i

/-- The preceding two or four instructions extract the digit. GroupRecode
checks those sites and their scalar slots. -/
def start (loop : Bool) := if loop then 827 else 377

def program (loop : Bool) :=
  (if loop then GroupLookup.recode else []) ++ initial ++ (List.range 8).flatMap rowCode ++
    (if loop then invert else []) ++ stores

def matchesCode (ws : List Nat) (loop : Bool) : Prop :=
  (ws.drop (start loop)).take (program loop).length = program loop
  deriving Decidable

theorem sites (loop : Bool) : matchesCode text loop := by cases loop <;> rfl

theorem sizes : (program false).length = 232 ∧ (program true).length = 253 := by
  exact ⟨rfl,rfl⟩

def execute (m : Process) (slide : Nat) (loop : Bool) (d : Nat) (s : Stack) : Option Stack := do
  let ws ← ContextLink.words m (slide+entry) 5546
  guard (matchesCode ws loop)
  return store s (raw loop s d)

theorem fetch {m : Process} {slide : Nat} (h : GroupLink.Mapped m slide)
    (v : ScalarLink.Valid slide) (loop : Bool) (d : Nat) (s : Stack) :
    execute m slide loop d s = some (store s (raw loop s d)) := by
  simp only [execute,GroupLink.group h v,bind,Option.bind_some,guard,sites,↓reduceIte,pure]

def Checked : Prop :=
  ∀ m slide, GroupLink.Mapped m slide → ScalarLink.Valid slide →
  ∀ loop d, Valid loop d → ∀ s, Table s →
    ∃ t, execute m slide loop d s = some t ∧
      (∀ i, i < 288 ∨ 416 ≤ i → t i = s i) ∧
      Signed (loaded t) ∧ view (loaded t) = sign (negative loop d) (view (selected s (index loop d)))

theorem checked : Checked := by
  intro m slide h v loop d ok s table
  obtain ⟨get,frame⟩ := stored s (raw loop s d)
  refine ⟨_,fetch h v loop d s,frame,?_⟩
  rw [get]
  exact (values loop s d ok table).2

/-- At a digit read from the challenge slot, the variable lookup preserves
both digit streams, the fixed-generator triple and all eight source rows. -/
def Window (m : Process) (slide : Nat) (s : Stack) (i : Nat) : Prop :=
  let loop := GroupRecode.loop i
  let d := GroupRecode.digit s false i
  let p := selected s (index loop d)
  ∃ t, execute m slide loop d s = some t ∧
    (∀ j, j < 288 ∨ 416 ≤ j → t j = s j) ∧
    (∀ base j, j < 64 → GroupRecode.digit t base j = GroupRecode.digit s base j) ∧
    GroupLookup.loaded t = GroupLookup.loaded s ∧ (∀ j, row t j = row s j) ∧ Table t ∧
    Exact (negative loop d) p (loaded t) ∧
    Signed (loaded t) ∧ view (loaded t) = sign (negative loop d) (view p)

theorem fromStream {m : Process} {slide : Nat} (h : GroupLink.Mapped m slide)
    (v : ScalarLink.Valid slide) {s : Stack} {k : Nat} (stream : GroupRecode.Stream s false k)
    (table : Table s) (i : Nat) (hi : i < 64) : Window m slide s i := by
  let loop := GroupRecode.loop i
  let d := GroupRecode.digit s false i
  let p := raw loop s d
  obtain ⟨get,frame⟩ := stored s p
  have same := sameRows s (store s p) (fun j hj => frame j (.inr hj))
  refine ⟨_,fetch h v loop d s,frame,GroupRecode.stable s _ (fun j hj => frame j (.inl (by omega))),
    ?_,same,?_,?_⟩
  · rfl
  · intro j hj
    rw [same]
    exact table j hj
  · rw [get]
    exact values loop s d (stream.2 i hi) table

end Fastpq.Security.GroupVariable
