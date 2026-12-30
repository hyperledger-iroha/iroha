import Kotodama.Arith

/-!
# The certificate checker

`check o c` evaluates in Lean's kernel. It checks, in this order, that

* every node of the table (the obligation's nodes, continued by the certificate's) refers to earlier
  nodes, and the claimed sets of free bound variables are right;
* every axiom instance of the certificate fits its schema, where literals state the atoms of the
  schema: a literal is compared with the polynomial of its atom up to a positive factor, and up to
  tightening when the atom is over the integers;
* every row is the packed form of its linear atom;
* the proof tree refutes the assumptions together with the negated goal.

Axiom instances hold in every model, so they are checked once and may be used anywhere in the tree.
The native kernel scopes them to a branch, which accepts fewer trees.

Deciding the same formula twice, or a formula that is not an atom, is harmless here: a decision is a
hypothesis about a node.
-/

namespace Kotodama

noncomputable section

/-! ## Literals

`leLit T s x l` accepts only if the literal `l` states `x ≤ 0`; `ltLit` is for `x < 0` and `eqLit`
for `x = 0`. `s` is the set of nodes known to be integer valued: atoms over the integers may be
tightened. -/

/-- `a·x + b·r` is this constant, for `a = lead r` and `b = ± lead x` (both nonzero). -/
def align (neg : Bool) (x r : IPoly) : Option Int :=
  bif Nat.ble 1 r.lead then
    bif Nat.ble 1 x.lead then
      ((x.smul (.ofNat r.lead)).add
        (r.smul (bif neg then inegNat x.lead else .ofNat x.lead))).asConst
    else none
  else none

/-- `x ≤ 0` says `r ≤ 0`. -/
def leMatch (s : Nat) (x r : IPoly) : Bool :=
  match align true x r with
  | some (.ofNat k) => Nat.beq k 0
  | some (.negSucc k) => bif Nat.ble (Nat.succ (Nat.succ k)) x.lead then r.allIn s else false
  | none => false

/-- `x < 0` says `r ≤ 0`. -/
def ltMatch (s : Nat) (x r : IPoly) : Bool :=
  match align true x r with
  | some (.negSucc k) => bif Nat.ble (Nat.succ k) x.lead then r.allIn s else false
  | _ => false

/-- `x < 0` says `¬ r ≤ 0`. -/
def gtMatch (x r : IPoly) : Bool :=
  match align false x r with
  | some k => isZero k
  | none => false

/-- `x = 0` says `r = 0`. -/
def eqMatch (x r : IPoly) : Bool :=
  match align true x r with
  | some k => bif isZero k then true else gtMatch x r
  | none => gtMatch x r

/-- The literal states `x ≤ 0`. -/
def leLit (T : Tree Node) (s : Nat) (x : IPoly) : Lit → Bool
  | .pos j =>
    match T.get j with
    | .le r => leMatch s x r
    | .tt => match x.asConst with
      | some k => !isPos k
      | none => false
    | .ff => match x.asConst with
      | some k => isPos k
      | none => false
    | _ => false
  | .top => match x.asConst with
    | some k => !isPos k
    | none => false
  | .bot => match x.asConst with
    | some k => isPos k
    | none => false
  | .neg _ => false

/-- The literal states `x < 0`. -/
def ltLit (T : Tree Node) (s : Nat) (x : IPoly) : Lit → Bool
  | .pos j =>
    match T.get j with
    | .le r => ltMatch s x r
    | _ => false
  | .neg j =>
    match T.get j with
    | .le r => gtMatch x r
    | _ => false
  | .top => match x.asConst with
    | some k => !isNonneg k
    | none => false
  | .bot => match x.asConst with
    | some k => isNonneg k
    | none => false

/-- `x ≠ 0`, because it is a nonzero constant or the coefficients of integer terms have a common
divisor that does not divide the constant. -/
def neverZero (s : Nat) (x : IPoly) : Bool :=
  bif x.allIn s then !(Nat.beq (Nat.mod (iabs x.cst) x.gcd) 0)
  else match x.asConst with
    | some k => !isZero k
    | none => false

/-- The literal states `x = 0`. -/
def eqLit (T : Tree Node) (s : Nat) (x : IPoly) : Lit → Bool
  | .pos j =>
    match T.get j with
    | .eq r => eqMatch x r
    | .tt => x.isNull
    | .ff => neverZero s x
    | _ => false
  | .top => x.isNull
  | .bot => neverZero s x
  | .neg _ => false

/-- Literals state the pairwise equality of tuples. -/
def eqTuple (T : Tree Node) (s : Nat) : List Poly → List Poly → List Lit → Bool
  | [], [], [] => true
  | p :: ps, q :: qs, l :: ls => bif eqLit T s (p.diff q) l then eqTuple T s ps qs ls else false
  | _, _, _ => false

/-! ## Forms: the statements of axiom instances -/

/-- A Boolean combination of literals. -/
inductive Form where
  | lit (l : Lit)
  | and (a b : Form)
  | or (a b : Form)
  | iff (i j : Nat)

/-- Negation of a literal. -/
def Lit.not : Lit → Lit
  | .top => .bot
  | .bot => .top
  | .pos i => .neg i
  | .neg i => .pos i

/-- `(⋀ ls) → f`. -/
def Form.unless : List Lit → Form → Form
  | [], f => f
  | l :: ls, f => .or (.lit l.not) (Form.unless ls f)

/-- `(⋀ ls) ∨ f`. -/
def Form.conj : List Lit → Form
  | [] => .lit .top
  | l :: ls => .and (.lit l) (Form.conj ls)

/-- `if c then a else b`, for a literal `c`. -/
def Form.cond (c a b : Form) (notC : Form) : Form := .and (.or notC a) (.or c b)

/-! ## Instances -/

/-- The value of a lookup of the key in the map, if the claim is right. -/
def findSelect (T : Tree Node) (m : Nat) (key : List Poly) : Found → Option Poly
  | .node j =>
    match T.get j with
    | .select m' key' =>
      bif Nat.beq m m' then bif sameAll key key' then some (.term j) else none else none
    | _ => none
  | .stored =>
    match T.get m with
    | .store _ key' v => bif sameAll key key' then some v else none
    | _ => none
  | .empty =>
    match T.get m with
    | .mapEmpty => some .zero
    | _ => none

/-- The value of the sum of the map, if the claim is right. -/
def findSum (T : Tree Node) (m : Nat) : Found → Option Poly
  | .node j =>
    match T.get j with
    | .sum m' => bif Nat.beq m m' then some (.term j) else none
    | _ => none
  | .empty =>
    match T.get m with
    | .mapEmpty => some .zero
    | _ => none
  | .stored => none

/-- Distinctness cases of a list of keys, against the literals of their pairwise equations. -/
def pairsWith (T : Tree Node) (s : Nat) (key : List Poly) :
    List Nat → List (List Lit) → Option (List (List Lit))
  | [], lits => some lits
  | t :: ts, ls :: lits =>
    match T.get t with
    | .select _ key' => bif eqTuple T s key key' ls then pairsWith T s key ts lits else none
    | _ => none
  | _ :: _, [] => none

/-- All pairs. -/
def pairs (T : Tree Node) (s : Nat) : List Nat → List (List Lit) → Bool
  | [], [] => true
  | [], _ :: _ => false
  | t :: ts, lits =>
    match T.get t with
    | .select _ key =>
      match pairsWith T s key ts lits with
      | some rest => pairs T s ts rest
      | none => false
    | _ => false

/-- The node is a lookup in the map. -/
def isSelectOf (T : Tree Node) (m t : Nat) : Bool :=
  match T.get t with
  | .select m' _ => Nat.beq m m'
  | _ => false

/-- Sum of terms. -/
def sumTerms : List Nat → IPoly
  | [] => .const 0
  | t :: ts => (IPoly.term t).add (sumTerms ts)

/-- Disjunction of conjunctions and a final form. -/
def Form.cases : List (List Lit) → Form → Form
  | [], f => f
  | ls :: rest, f => .or (Form.conj ls) (Form.cases rest f)

/-! ## Substitution -/

/-- A substitution for the bound variables in the bit set `vars`, and the images found so far. -/
structure Subst where
  values : List (Nat × Poly)
  vars : Nat
  images : List Step

/-- Value of a substituted variable. -/
def lookupValue (v : Nat) : List (Nat × Poly) → Option Poly
  | [] => none
  | (w, p) :: rest => bif Nat.beq v w then some p else lookupValue v rest

/-- Image of a node. -/
def lookupImage (i : Nat) : List Step → Option Image
  | [] => none
  | ⟨j, image⟩ :: rest => bif Nat.beq i j then some image else lookupImage i rest

/-- Whether the node does not mention a substituted variable. -/
def untouched (free : Tree Nat) (σ : Subst) (i : Nat) : Bool :=
  Nat.beq (Nat.land (free.get i) σ.vars) 0

/-- Image of a term. -/
def imageTerm (free : Tree Nat) (σ : Subst) (i : Nat) : Option Poly :=
  bif untouched free σ i then some (.term i)
  else match lookupImage i σ.images with
    | some (.val p) => some p
    | some (.term j) => some (.term j)
    | _ => none

/-- Image of a map. -/
def imageMap (free : Tree Nat) (σ : Subst) (i : Nat) : Option Nat :=
  bif untouched free σ i then some i
  else match lookupImage i σ.images with
    | some (.map j) => some j
    | _ => none

/-- Image of a formula. -/
def imageProp (free : Tree Nat) (σ : Subst) (i : Nat) : Option Nat :=
  bif untouched free σ i then some i
  else match lookupImage i σ.images with
    | some (.prop j) => some j
    | _ => none

/-- Image of a monomial. -/
def imageMono (free : Tree Nat) (σ : Subst) : List Nat → Option Poly
  | [] => some ⟨.const 1, 0⟩
  | t :: ts =>
    match imageTerm free σ t, imageMono free σ ts with
    | some p, some q => some (p.mul q)
    | _, _ => none

/-- Image of a polynomial. -/
def imageIPoly (free : Tree Nat) (σ : Subst) : IPoly → Option Poly
  | .const c => some ⟨.const c, 0⟩
  | .cons c m r =>
    match imageMono free σ m, imageIPoly free σ r with
    | some p, some q => some ((p.smul c).add q)
    | _, _ => none

/-- Image of a polynomial. -/
def imagePoly (free : Tree Nat) (σ : Subst) (p : Poly) : Option Poly :=
  match imageIPoly free σ p.num with
  | some q => some ⟨q.num, Poly.mulDm q.dm p.dm⟩
  | none => none

/-- Images of polynomials. -/
def imagePolys (free : Tree Nat) (σ : Subst) : List Poly → Option (List Poly)
  | [] => some []
  | p :: ps =>
    match imagePoly free σ p, imagePolys free σ ps with
    | some q, some qs => some (q :: qs)
    | _, _ => none

/-- Images of formulas. -/
def imageProps (free : Tree Nat) (σ : Subst) : List Nat → Option (List Nat)
  | [] => some []
  | i :: is =>
    match imageProp free σ i, imageProps free σ is with
    | some j, some js => some (j :: js)
    | _, _ => none

/-- The formula nodes are negations of each other. -/
def opposite (T : Tree Node) (i j : Nat) : Bool :=
  match T.get i, T.get j with
  | .tt, .ff => true
  | .ff, .tt => true
  | .not k, .not l => bif Nat.beq k j then true else Nat.beq l i
  | .not k, _ => Nat.beq k j
  | _, .not l => Nat.beq l i
  | _, _ => false

/-- The node is `true`. -/
def isTrue (T : Tree Node) (i : Nat) : Bool :=
  match T.get i with
  | .tt => true
  | _ => false

/-- The node is `false`. -/
def isFalse (T : Tree Node) (i : Nat) : Bool :=
  match T.get i with
  | .ff => true
  | _ => false

/-- Conjuncts of a formula, as a bit set. -/
def conjuncts (T : Tree Node) (i : Nat) : Nat :=
  match T.get i with
  | .tt => 0
  | .and as => mask as
  | _ => insert 0 i

/-- Disjuncts of a formula, as a bit set. -/
def disjuncts (T : Tree Node) (i : Nat) : Nat :=
  match T.get i with
  | .ff => 0
  | .or as => mask as
  | _ => insert 0 i

/-- Union over a list. -/
def unions (f : Nat → Nat) : List Nat → Nat
  | [] => 0
  | i :: is => Nat.lor (f i) (unions f is)

/-- Formula `j` is the conjunction of the formulas. -/
def isAnd (T : Tree Node) (js : List Nat) (j : Nat) : Bool :=
  bif isFalse T j then anyB (isFalse T) js
  else Nat.beq (unions (conjuncts T) js) (conjuncts T j)

/-- Formula `j` is the disjunction of the formulas. -/
def isOr (T : Tree Node) (js : List Nat) (j : Nat) : Bool :=
  bif isTrue T j then anyB (isTrue T) js
  else Nat.beq (unions (disjuncts T) js) (disjuncts T j)

/-- Formula `j` is the equivalence of the formulas. -/
def isIff (T : Tree Node) (a b j : Nat) : Bool :=
  bif isTrue T a then Nat.beq b j
  else bif isTrue T b then Nat.beq a j
  else bif isFalse T a then opposite T b j
  else bif isFalse T b then opposite T a j
  else match T.get j with
    | .tt => Nat.beq a b
    | .iff c d =>
      bif Nat.beq a c then Nat.beq b d else bif Nat.beq a d then Nat.beq b c else false
    | _ => false

/-- The polynomial tuples are equal. -/
def sameOpt (ps : Option (List Poly)) (qs : List Poly) : Bool :=
  match ps with
  | some ps => sameAll ps qs
  | none => false

/-- The polynomials are equal. -/
def sameOpt1 (p : Option Poly) (q : Poly) : Bool :=
  match p with
  | some p => p.same q
  | none => false

/-- The indices are equal. -/
def eqOpt (i : Option Nat) (j : Nat) : Bool :=
  match i with
  | some i => Nat.beq i j
  | none => false

/-- Equality of lists of indices. -/
def eqNats : List Nat → List Nat → Bool
  | [], [] => true
  | a :: as, b :: bs => bif Nat.beq a b then eqNats as bs else false
  | _, _ => false

/-- Equality of sorts. -/
def Srt.beq : Srt → Srt → Bool
  | .int, .int => true
  | .rat, .rat => true
  | _, _ => false

/-- The node is this conditional map. -/
def mapIteIs (n : Node) (c t e : Nat) : Bool :=
  match n with
  | .mapIte c' t' e' =>
    bif Nat.beq c c' then bif Nat.beq t t' then Nat.beq e e' else false else false
  | _ => false

/-- The image of the node is right, if the earlier images are. -/
def imageOk (T : Tree Node) (s : Nat) (free : Tree Nat) (σ : Subst) (n : Node) (im : Image) :
    Bool :=
  match n, im with
  | .bound v, .val p =>
    match lookupValue v σ.values with
    | some q => q.same p
    | none => false
  | .app t f args, .term j =>
    match T.get j with
    | .app t' f' args' =>
      bif Srt.beq t t' then
        bif Nat.beq f f' then sameOpt (imagePolys free σ args) args' else false
      else false
    | _ => false
  | .select m key, .term j =>
    match T.get j with
    | .select m' key' =>
      bif eqOpt (imageMap free σ m) m' then sameOpt (imagePolys free σ key) key' else false
    | _ => false
  | .select m key, .val p =>
    match imageMap free σ m with
    | some m' =>
      match T.get m' with
      | .store _ key' v => bif sameOpt (imagePolys free σ key) key' then v.same p else false
      | .mapEmpty => Poly.zero.same p
      | _ => false
    | none => false
  | .sum m, .term j =>
    match T.get j with
    | .sum m' => eqOpt (imageMap free σ m) m'
    | _ => false
  | .sum m, .val p =>
    match imageMap free σ m with
    | some m' =>
      match T.get m' with
      | .mapEmpty => Poly.zero.same p
      | _ => false
    | none => false
  | .ite c t e, .term j =>
    match T.get j with
    | .ite c' t' e' =>
      match imageProp free σ c with
      | some d =>
        bif Nat.beq d c' then
          bif sameOpt1 (imagePoly free σ t) t' then sameOpt1 (imagePoly free σ e) e' else false
        else bif opposite T d c' then
          bif sameOpt1 (imagePoly free σ t) e' then sameOpt1 (imagePoly free σ e) t' else false
        else false
      | none => false
    | _ => false
  | .ite c t e, .val p =>
    match imageProp free σ c with
    | some d =>
      bif (bif isFalse T d then true else sameOpt1 (imagePoly free σ t) p) then
        (bif isTrue T d then true else sameOpt1 (imagePoly free σ e) p)
      else false
    | none => false
  | .div a b, .term j =>
    match T.get j with
    | .div a' b' =>
      bif sameOpt1 (imagePoly free σ a) a' then sameOpt1 (imagePoly free σ b) b' else false
    | _ => false
  | .rem a b, .term j =>
    match T.get j with
    | .rem a' b' =>
      bif sameOpt1 (imagePoly free σ a) a' then sameOpt1 (imagePoly free σ b) b' else false
    | _ => false
  | .store m key v, .map j =>
    match T.get j with
    | .store m' key' v' =>
      bif eqOpt (imageMap free σ m) m' then
        bif sameOpt (imagePolys free σ key) key' then sameOpt1 (imagePoly free σ v) v' else false
      else false
    | _ => false
  | .mapIte c t e, .map j =>
    match imageProp free σ c, imageMap free σ t, imageMap free σ e with
    | some d, some t', some e' =>
      bif (bif isFalse T d then true else Nat.beq t' j) then
        bif (bif isTrue T d then true else Nat.beq e' j) then true
        else mapIteIs (T.get j) d t' e'
      else mapIteIs (T.get j) d t' e'
    | _, _, _ => false
  | .le p, .prop j =>
    match imageIPoly free σ p with
    | some q => leLit T s q.num (.pos j)
    | none => false
  | .eq p, .prop j =>
    match imageIPoly free σ p with
    | some q => eqLit T s q.num (.pos j)
    | none => false
  | .pred p args, .prop j =>
    match T.get j with
    | .pred p' args' => bif Nat.beq p p' then sameOpt (imagePolys free σ args) args' else false
    | _ => false
  | .not a, .prop j =>
    match imageProp free σ a with
    | some b => opposite T b j
    | none => false
  | .and as, .prop j =>
    match imageProps free σ as with
    | some js => isAnd T js j
    | none => false
  | .or as, .prop j =>
    match imageProps free σ as with
    | some js => isOr T js j
    | none => false
  | .iff a b, .prop j =>
    match imageProp free σ a, imageProp free σ b with
    | some c, some d => isIff T c d j
    | _, _ => false
  | .all vs body, .prop j =>
    bif Nat.beq (Nat.land (mask vs) σ.vars) 0 then
      match imageProp free σ body with
      | some b =>
        match T.get j with
        | .all vs' body' => bif eqNats vs vs' then Nat.beq b body' else false
        | .tt => Nat.beq b j
        | .ff => Nat.beq b j
        | _ => false
      | none => false
    else false
  | _, _ => false

/-- All steps are right. The result maps every step. -/
def runSteps (T : Tree Node) (s : Nat) (free : Tree Nat) : List Step → Subst → Option Subst
  | [], σ => some σ
  | st :: rest, σ =>
    bif imageOk T s free σ (T.get st.i) st.image then
      runSteps T s free rest ⟨σ.values, σ.vars, st :: σ.images⟩
    else none

/-- The image of a formula under a substitution is `g`. -/
def substitutes (T : Tree Node) (s : Nat) (free : Tree Nat) (σ : Subst) (steps : List Step)
    (body g : Nat) : Bool :=
  match runSteps T s free steps σ with
  | some σ => eqOpt (imageProp free σ body) g
  | none => false

/-- Every term has no free bound variable. -/
def IPoly.closed (free : Tree Nat) : IPoly → Bool
  | .const _ => true
  | .cons _ m r =>
    bif allB (fun i => Nat.beq (free.get i) 0) m then r.closed free else false

/-- Values of an instance: closed, and integer valued for an integer variable. -/
def valuesOk (s : Nat) (free : Tree Nat) : List (Nat × Poly) → Bool
  | [] => true
  | (v, p) :: rest =>
    bif p.num.closed free then
      bif (bif Nat.beq (Nat.mod v 2) 0 then p.allIn s else true) then valuesOk s free rest
      else false
    else false

/-- Values of a witness: the components of the witness of `f`, without free variables. -/
def witnessesOk (T : Tree Node) (free : Tree Nat) (f : Nat) : List (Nat × Nat) → Bool
  | [] => true
  | (v, w) :: rest =>
    match T.get w with
    | .witness f' v' =>
      bif Nat.beq f f' then
        bif Nat.beq v v' then
          bif Nat.beq (free.get w) 0 then witnessesOk T free f rest else false
        else false
      else false
    | _ => false

/-- Values of a witness, as polynomials. -/
def witnessValues : List (Nat × Nat) → List (Nat × Poly)
  | [] => []
  | (v, w) :: rest => (v, .term w) :: witnessValues rest

/-- The variables of a list of values. -/
def valueVars : List (Nat × Poly) → List Nat
  | [] => []
  | (v, _) :: rest => v :: valueVars rest

/-! ## Lemmas -/

/-- The literal for `¬ i`. -/
def notForm (i : Nat) : Form := .lit (.neg i)

/-- The parameters fit the schema and the literals state its atoms. -/
def Lemma.ok (T : Tree Node) (s : Nat) (free : Tree Nat) : Lemma → Bool
  | .trivial => true
  | .trichotomy a below above =>
    match T.get a with
    | .eq p => bif ltLit T s p below then ltLit T s p.neg above else false
    | _ => false
  | .ite t l1 l2 =>
    match T.get t with
    | .ite _ p q =>
      bif eqLit T s ((Poly.term t).diff p) l1 then eqLit T s ((Poly.term t).diff q) l2 else false
    | _ => false
  | .congr t u ls l =>
    bif eqLit T s ((Poly.term t).diff (.term u)) l then
      match T.get t, T.get u with
      | .app c f args, .app c' f' args' =>
        bif Srt.beq c c' then bif Nat.beq f f' then eqTuple T s args args' ls else false else false
      | .select m key, .select m' key' =>
        bif Nat.beq m m' then eqTuple T s key key' ls else false
      | _, _ => false
    else false
  | .congrPred p q ls =>
    match T.get p, T.get q with
    | .pred f args, .pred f' args' =>
      bif Nat.beq f f' then eqTuple T s args args' ls else false
    | _, _ => false
  | .selectStore t same here old there =>
    match T.get t with
    | .select m key =>
      match T.get m with
      | .store base stored value =>
        match findSelect T base key old with
        | some o =>
          bif eqTuple T s stored key same then
            bif eqLit T s ((Poly.term t).diff value) here then
              eqLit T s ((Poly.term t).diff o) there
            else false
          else false
        | none => false
      | _ => false
    | _ => false
  | .selectIte t a l1 b l2 =>
    match T.get t with
    | .select m key =>
      match T.get m with
      | .mapIte _ x y =>
        match findSelect T x key a, findSelect T y key b with
        | some p, some q =>
          bif eqLit T s ((Poly.term t).diff p) l1 then eqLit T s ((Poly.term t).diff q) l2
          else false
        | _, _ => false
      | _ => false
    | _ => false
  | .selectEmpty t l =>
    match T.get t with
    | .select m _ =>
      match T.get m with
      | .mapEmpty => eqLit T s (.term t) l
      | _ => false
    | _ => false
  | .selectNonneg t l =>
    match T.get t with
    | .select m _ =>
      match T.get m with
      | .mapVar _ true _ => leLit T s (IPoly.term t).neg l
      | _ => false
    | _ => false
  | .sumStore t old total l =>
    match T.get t with
    | .sum m =>
      match T.get m with
      | .store base key value =>
        match findSelect T base key old, findSum T base total with
        | some o, some q => eqLit T s (((Poly.term t).add o).diff (q.add value)) l
        | _, _ => false
      | _ => false
    | _ => false
  | .sumIte t a l1 b l2 =>
    match T.get t with
    | .sum m =>
      match T.get m with
      | .mapIte _ x y =>
        match findSum T x a, findSum T y b with
        | some p, some q =>
          bif eqLit T s ((Poly.term t).diff p) l1 then eqLit T s ((Poly.term t).diff q) l2
          else false
        | _, _ => false
      | _ => false
    | _ => false
  | .sumEmpty t l =>
    match T.get t with
    | .sum m =>
      match T.get m with
      | .mapEmpty => eqLit T s (.term t) l
      | _ => false
    | _ => false
  | .sumNonneg t l =>
    match T.get t with
    | .sum m =>
      match T.get m with
      | .mapVar _ true _ => leLit T s (IPoly.term t).neg l
      | _ => false
    | _ => false
  | .sumBound m ts same t l =>
    match T.get m, T.get t with
    | .mapVar _ true _, .sum m' =>
      bif Nat.beq m m' then
        bif allB (isSelectOf T m) ts then
          bif pairs T s ts same then leLit T s ((sumTerms ts).add (IPoly.term t).neg) l else false
        else false
      else false
    | _, _ => false
  | .product a b la lb l =>
    bif leLit T s a la then bif leLit T s b lb then leLit T s (a.mul b).neg l else false else false
  | .eqProduct a q l =>
    match T.get a with
    | .eq p => eqLit T s (p.mul q) l
    | _ => false
  | .division q r zero identity leftNonneg remNonneg leftNonpos remNonpos positive below1 above1
      negative below2 above2 =>
    match T.get q, T.get r with
    | .div a b, .rem a' b' =>
      bif a.same a' then bif b.same b' then bif a.allIn s then bif b.allIn s then
        let rem := IPoly.term r
        bif eqLit T s b.num zero then
        bif eqLit T s (a.num.add (((IPoly.term q).mul b.num).add rem).neg) identity then
        bif leLit T s a.num.neg leftNonneg then
        bif leLit T s rem.neg remNonneg then
        bif leLit T s a.num leftNonpos then
        bif leLit T s rem remNonpos then
        bif ltLit T s b.num.neg positive then
        bif ltLit T s (rem.add b.num.neg) below1 then
        bif ltLit T s (rem.neg.add b.num.neg) above1 then
        bif ltLit T s b.num negative then
        bif ltLit T s (rem.add b.num) below2 then
        ltLit T s (rem.neg.add b.num) above2
        else false else false else false else false else false else false else false else false
        else false else false else false else false else false else false else false
    | _, _ => false
  | .inst f values steps g =>
    match T.get f with
    | .all bound body =>
      force (mask (valueVars values)) fun vars =>
        bif Nat.beq (Nat.lor vars (mask bound)) (mask bound) then
          bif valuesOk s free values then substitutes T s free ⟨values, vars, []⟩ steps body g
          else false
        else false
    | _ => false
  | .witness f values steps g =>
    match T.get f with
    | .all bound body =>
      force (mask bound) fun vars =>
        bif Nat.beq (mask (valueVars (witnessValues values))) vars then
          bif witnessesOk T free f values then
            substitutes T s free ⟨witnessValues values, vars, []⟩ steps body g
          else false
        else false
    | _ => false

/-- The statement of an instance. -/
def Lemma.form (T : Tree Node) : Lemma → Form
  | .trivial => .lit .top
  | .trichotomy a below above => .or (.lit below) (.or (.lit (.pos a)) (.lit above))
  | .ite t l1 l2 =>
    match T.get t with
    | .ite c _ _ => .and (.or (.lit (.neg c)) (.lit l1)) (.or (.lit (.pos c)) (.lit l2))
    | _ => .lit .top
  | .congr _ _ ls l => Form.unless ls (.lit l)
  | .congrPred p q ls => Form.unless ls (.iff p q)
  | .selectStore _ same here _ there =>
    .and (Form.unless same (.lit here)) (.or (Form.conj same) (.lit there))
  | .selectIte t _ l1 _ l2 =>
    match T.get t with
    | .select m _ =>
      match T.get m with
      | .mapIte c _ _ => .and (.or (.lit (.neg c)) (.lit l1)) (.or (.lit (.pos c)) (.lit l2))
      | _ => .lit .top
    | _ => .lit .top
  | .selectEmpty _ l => .lit l
  | .selectNonneg _ l => .lit l
  | .sumStore _ _ _ l => .lit l
  | .sumIte t _ l1 _ l2 =>
    match T.get t with
    | .sum m =>
      match T.get m with
      | .mapIte c _ _ => .and (.or (.lit (.neg c)) (.lit l1)) (.or (.lit (.pos c)) (.lit l2))
      | _ => .lit .top
    | _ => .lit .top
  | .sumEmpty _ l => .lit l
  | .sumNonneg _ l => .lit l
  | .sumBound _ _ same _ l => Form.cases same (.lit l)
  | .product _ _ la lb l => .or (.lit la.not) (.or (.lit lb.not) (.lit l))
  | .eqProduct a _ l => .or (.lit (.neg a)) (.lit l)
  | .division _ _ zero identity leftNonneg remNonneg leftNonpos remNonpos positive below1 above1
      negative below2 above2 =>
    .or (.lit zero) (.and (.lit identity) (.and
      (.or (.and (.lit leftNonneg) (.lit remNonneg)) (.and (.lit leftNonpos) (.lit remNonpos)))
      (.and
        (.or (.lit positive.not) (.and (.lit below1) (.lit above1)))
        (.or (.lit negative.not) (.and (.lit below2) (.lit above2))))))
  | .inst f _ _ g => .or (.lit (.neg f)) (.lit (.pos g))
  | .witness f _ _ g => .or (.lit (.neg g)) (.lit (.pos f))

/-! ## Evaluation under decisions

The functions are split into small definitions, because the kernel copies the body of a function
whenever it applies it. -/

/-- What evaluation needs to know of a node. -/
inductive Shape where
  | atom
  | other
  | const (value : Bool)
  | not (a : Nat)
  | and (as : List Nat)
  | or (as : List Nat)
  | iff (a b : Nat)

/-- The shape of a node. -/
def Node.shape (n : Node) : Shape :=
  @Node.rec (fun _ => Shape)
    (fun _ _ => .other) (fun _ => .other) (fun _ _ _ => .other) (fun _ _ => .other)
    (fun _ => .other) (fun _ _ _ => .other) (fun _ _ => .other) (fun _ _ => .other)
    (fun _ _ => .other) (fun _ _ _ => .other) .other (fun _ _ _ => .other) (fun _ _ _ => .other)
    (.const true) (.const false) (fun _ => .atom) (fun _ => .atom) (fun _ => .atom)
    (fun _ _ => .atom) .not .and .or .iff (fun _ _ => .atom) n

/-- The atom is decided as wanted. -/
def decided (yes no : Nat) (want : Bool) (i : Nat) : Bool := has (ite' want yes no) i

/-- A conjunction, from the values of its parts. -/
def evalAnd (ev : Bool → Nat → Bool) (want : Bool) (as : List Nat) : Bool :=
  ite' want (allB (ev true) as) (anyB (ev false) as)

/-- A disjunction. -/
def evalOr (ev : Bool → Nat → Bool) (want : Bool) (as : List Nat) : Bool :=
  ite' want (anyB (ev true) as) (allB (ev false) as)

/-- An equivalence. -/
def evalIff (ev : Bool → Nat → Bool) (want : Bool) (a b : Nat) : Bool :=
  ite' (ev true a) (ev want b) (ite' (ev false a) (ev (Bool.not want) b) false)

/-- A node, from the values of the nodes it refers to. -/
def evalShape (yes no : Nat) (ev : Bool → Nat → Bool) (want : Bool) (i : Nat) (shape : Shape) :
    Bool :=
  @Shape.rec (fun _ => Bool) (decided yes no want i) false
    (fun value => ite' want value (Bool.not value))
    (fun a => ev (Bool.not want) a)
    (fun as => evalAnd ev want as)
    (fun as => evalOr ev want as)
    (fun a b => evalIff ev want a b) shape

/-- The decided atoms (`yes` and `no` are bit sets) make node `i` true, or false, as asked. -/
def eval (T : Tree Node) (yes no depth : Nat) : Bool → Nat → Bool :=
  @Nat.rec (fun _ => Bool → Nat → Bool) (decided yes no)
    (fun _ ih want i => evalShape yes no ih want i (T.get i).shape) depth

/-- A formula that may be a decided atom. -/
def evalNode (T : Tree Node) (yes no depth : Nat) (want : Bool) (i : Nat) : Bool :=
  ite' (decided yes no want i) true (eval T yes no depth want i)

/-- Evaluation of a literal. -/
def Lit.eval (T : Tree Node) (yes no depth : Nat) (want : Bool) (l : Lit) : Bool :=
  @Lit.rec (fun _ => Bool) want (Bool.not want)
    (fun i => evalNode T yes no depth want i)
    (fun i => evalNode T yes no depth (Bool.not want) i) l

/-- A conjunction. -/
def Form.evalAnd (a b : Bool → Bool) (want : Bool) : Bool :=
  ite' want (ite' (a true) (b true) false) (ite' (a false) true (b false))

/-- A disjunction. -/
def Form.evalOr (a b : Bool → Bool) (want : Bool) : Bool :=
  ite' want (ite' (a true) true (b true)) (ite' (a false) (b false) false)

/-- Evaluation of a statement. -/
def Form.eval (T : Tree Node) (yes no depth : Nat) (f : Form) : Bool → Bool :=
  @Form.rec (fun _ => Bool → Bool)
    (fun l want => l.eval T yes no depth want)
    (fun _ _ a b => Form.evalAnd a b)
    (fun _ _ a b => Form.evalOr a b)
    (fun i j want => evalIff (evalNode T yes no depth) want i j) f

/-! ## Linear combinations -/

/-- The packed form of a polynomial, after accumulators, is what `k` accepts. -/
def packs (w : Nat) (slots : Tree (List Nat)) (k : Nat → Nat → Nat → Bool) (r : IPoly) :
    List Nat → Nat → Nat → Nat → Bool :=
  @IPoly.rec (fun _ => List Nat → Nat → Nat → Nat → Bool)
    (fun c _ p n s =>
      @Int.rec (fun _ => Bool)
        (fun a => k (Nat.add p a) n (Nat.add s a))
        (fun a => k p (Nat.add n (Nat.succ a)) (Nat.add s (Nat.succ a))) c)
    (fun c m _ ih ss p n s =>
      @List.rec Nat (fun _ => Bool) false
        (fun x xs _ =>
          ite' (Nat.ble 1 x)
            (ite' (eqNats m (slots.get x))
              (@Int.rec (fun _ => Bool)
                (fun a => ih xs (Nat.add p (Nat.shiftLeft a (Nat.mul w x))) n (Nat.add s a))
                (fun a => ih xs p (Nat.add n (Nat.shiftLeft (Nat.succ a) (Nat.mul w x)))
                  (Nat.add s (Nat.succ a))) c)
              false)
            false) ss) r

/-- The row is the packed form of its atom. -/
def rowOk (T : Tree Node) (s w : Nat) (slots : Tree (List Nat)) : Row → Bool
  | .none => true
  | .eq j ss p n norm =>
    match T.get j with
    | .eq r =>
      packs w slots (fun p' n' s' => ite' (Nat.beq p' p) (ite' (Nat.beq n' n) (Nat.beq s' norm)
        false) false) r ss 0 0 0
    | _ => false
  | .le int j ss p n norm =>
    match T.get j with
    | .le r =>
      ite' (ite' int (mem s j) true)
        (packs w slots (fun p' n' s' => ite' (Nat.beq p' p) (ite' (Nat.beq n' n) (Nat.beq s' norm)
          false) false) r ss 0 0 0)
        false
    | _ => false

/-- Every row is right. -/
def rowsOk (T : Tree Node) (s w : Nat) (slots : Tree (List Nat)) : Tree Row → Bool
  | .leaf r => rowOk T s w slots r
  | .node _ l r => ite' (rowsOk T s w slots l) (rowsOk T s w slots r) false

/-- The end of a combination. -/
def farkasEnd (w p n s : Nat) (strict : Bool) : Bool :=
  ite' (Nat.ble n p)
    (ite' (Nat.ble (Nat.succ (Nat.add s (Nat.sub p n))) (Nat.shiftLeft 1 w))
      (ite' (Nat.ble 1 (Nat.sub p n)) true strict)
      false)
    false

/-- `p + m·r`. The tag makes the expression specific to its branch of the proof for the hash tables
of the kernel. -/
def addMul (_tag p m r : Nat) : Nat := Nat.add p (Nat.mul m r)

/-- The sum with `m` times a row. -/
def farkasAdd (tag : Nat) (next : Nat → Nat → Nat → Bool → Bool) (p n s : Nat) (strict : Bool)
    (m rp rn rs : Nat) : Bool :=
  next (addMul tag p m rp) (addMul tag n m rn) (addMul tag s m rs) strict

/-- The sum with `m` times a negated inequality. -/
def farkasNegated (tag : Nat) (next : Nat → Nat → Nat → Bool → Bool) (p n s : Nat)
    (strict int : Bool) (m rp rn rs : Nat) : Bool :=
  ite' int
    (farkasAdd tag next (Nat.add p m) n (Nat.add s m) strict m rn rp rs)
    (farkasAdd tag next p n s (ite' (Nat.ble 1 m) true strict) m rn rp rs)

/-- The sum with `m` times a decided inequality. -/
def farkasLe (yes no : Nat) (next : Nat → Nat → Nat → Bool → Bool) (p n s : Nat)
    (strict int : Bool) (j m rp rn rs : Nat) : Bool :=
  ite' (has yes j) (farkasAdd yes next p n s strict m rp rn rs)
    (ite' (has no j) (farkasNegated no next p n s strict int m rp rn rs) false)

/-- The sum with `m` times a decided row. -/
def farkasRow (yes no : Nat) (next : Nat → Nat → Nat → Bool → Bool) (p n s : Nat) (strict : Bool)
    (m : Nat) (row : Row) : Bool :=
  @Row.rec (fun _ => Bool) false
    (fun j _ rp rn rs => ite' (has yes j) (farkasAdd yes next p n s strict m rp rn rs) false)
    (fun int j _ rp rn rs => farkasLe yes no next p n s strict int j m rp rn rs) row

/-- The sum with `m` times a negated equation. -/
def farkasSwapped (yes : Nat) (next : Nat → Nat → Nat → Bool → Bool) (p n s : Nat) (strict : Bool)
    (m : Nat) (row : Row) : Bool :=
  @Row.rec (fun _ => Bool) false
    (fun j _ rp rn rs => ite' (has yes j) (farkasAdd yes next p n s strict m rn rp rs) false)
    (fun _ _ _ _ _ _ => false) row

/-- The combination, after accumulators, is contradictory. -/
def farkas (w : Nat) (rows : Tree Row) (yes no : Nat) (c : Comb) : Nat → Nat → Nat → Bool → Bool :=
  @Comb.rec (fun _ => Nat → Nat → Nat → Bool → Bool) (farkasEnd w)
    (fun row m _ next p n s strict => farkasRow yes no next p n s strict m (rows.get row))
    (fun row m _ next p n s strict => farkasSwapped yes next p n s strict m (rows.get row)) c

/-! ## Proofs -/

/-- What the checker of proofs knows. -/
structure Context where
  T : Tree Node
  hyps : Nat
  goal : Nat
  lemmas : Tree Lemma
  width : Nat
  rows : Tree Row
  depth : Nat

/-- The proof refutes the assumptions, the negated goal and the decisions. -/
def Proof.check (X : Context) (proof : Proof) : Nat → Nat → Bool :=
  @Proof.rec (fun _ => Nat → Nat → Bool)
    (fun a _ _ p q yes no =>
      ite' (force (put yes a) fun y => p y no) (force (put no a) fun n => q yes n) false)
    (fun a _ _ q p yes no =>
      ite' (force (put no a) fun n => q yes n) (force (put yes a) fun y => p y no) false)
    (fun i yes no => ite' (mem X.hyps i) (evalNode X.T yes no X.depth false i) false)
    (fun yes no => evalNode X.T yes no X.depth true X.goal)
    (fun k yes no => ((X.lemmas.get k).form X.T).eval X.T yes no X.depth false)
    (fun c yes no => Kotodama.farkas X.width X.rows yes no c 0 0 0 false)
    proof

/-! ## Tables -/

/-- Every reference of a polynomial is below the bound. -/
def IPoly.refsBelow (b : Nat) : IPoly → Bool
  | .const _ => true
  | .cons _ m r => bif allB (fun i => Nat.blt i b) m then r.refsBelow b else false

/-- Every reference is below the bound. -/
def polysBelow (b : Nat) (ps : List Poly) : Bool := allB (fun p => p.num.refsBelow b) ps

/-- Every reference of a node is below the bound. -/
def Node.refsBelow (b : Nat) : Node → Bool
  | .var _ _ | .bound _ | .mapVar _ _ _ | .mapEmpty | .tt | .ff | .bool _ => true
  | .app _ _ args => polysBelow b args
  | .select m key => bif Nat.blt m b then polysBelow b key else false
  | .sum m => Nat.blt m b
  | .ite c t e =>
    bif Nat.blt c b then bif t.num.refsBelow b then e.num.refsBelow b else false else false
  | .div x y | .rem x y => bif x.num.refsBelow b then y.num.refsBelow b else false
  | .witness f _ => Nat.blt f b
  | .store m key v =>
    bif Nat.blt m b then bif polysBelow b key then v.num.refsBelow b else false else false
  | .mapIte c t e => bif Nat.blt c b then bif Nat.blt t b then Nat.blt e b else false else false
  | .le p | .eq p => p.refsBelow b
  | .pred _ args => polysBelow b args
  | .not a => Nat.blt a b
  | .and as | .or as => allB (fun a => Nat.blt a b) as
  | .iff x y => bif Nat.blt x b then Nat.blt y b else false
  | .all _ body => Nat.blt body b

/-- Every node of the table refers to earlier nodes. `lo` is the first index of the subtree. -/
def Tree.ordered (lo : Nat) : Tree Node → Bool
  | .leaf n => n.refsBelow lo
  | .node mid l r => bif l.ordered lo then r.ordered mid else false

/-- `a ⊆ b` for bit sets. -/
def subset (a b : Nat) : Bool := Nat.beq (Nat.lor a b) b

/-- The free variables of a polynomial are in the set. -/
def IPoly.freeIn (free : Tree Nat) (b : Nat) : IPoly → Bool
  | .const _ => true
  | .cons _ m r => bif allB (fun i => subset (free.get i) b) m then r.freeIn free b else false

/-- The free variables of polynomials are in the set. -/
def polysFreeIn (free : Tree Nat) (b : Nat) (ps : List Poly) : Bool :=
  allB (fun p => p.num.freeIn free b) ps

/-- The free variables of a node are in the set. -/
def Node.freeIn (free : Tree Nat) (b : Nat) : Node → Bool
  | .var _ _ | .mapVar _ _ _ | .mapEmpty | .tt | .ff | .bool _ => true
  | .bound v => mem b v
  | .app _ _ args => polysFreeIn free b args
  | .select m key => bif subset (free.get m) b then polysFreeIn free b key else false
  | .sum m => subset (free.get m) b
  | .ite c t e =>
    bif subset (free.get c) b then
      bif t.num.freeIn free b then e.num.freeIn free b else false
    else false
  | .div x y | .rem x y => bif x.num.freeIn free b then y.num.freeIn free b else false
  | .witness f _ => subset (free.get f) b
  | .store m key v =>
    bif subset (free.get m) b then
      bif polysFreeIn free b key then v.num.freeIn free b else false
    else false
  | .mapIte c t e =>
    bif subset (free.get c) b then bif subset (free.get t) b then subset (free.get e) b else false
    else false
  | .le p | .eq p => p.freeIn free b
  | .pred _ args => polysFreeIn free b args
  | .not a => subset (free.get a) b
  | .and as | .or as => allB (fun a => subset (free.get a) b) as
  | .iff x y => bif subset (free.get x) b then subset (free.get y) b else false
  | .all vs body => subset (free.get body) (Nat.lor b (mask vs))

/-- The claimed free variables are right. The trees have the same shape, except that a leaf may
stand for a whole subtree. -/
def freeOk (free : Tree Nat) : Tree Node → Tree Nat → Bool
  | .leaf n, .leaf b => n.freeIn free b
  | .node _ l r, .leaf b => bif freeOk free l (.leaf b) then freeOk free r (.leaf b) else false
  | .node mid l r, .node mid' l' r' =>
    bif Nat.beq mid mid' then bif freeOk free l l' then freeOk free r r' else false else false
  | .leaf _, .node _ _ _ => false

/-- The node is integer valued, or a map of integers, if the nodes in the set are. -/
def Node.isInt (s : Nat) : Node → Bool
  | .var .int _ => true
  | .bound v => Nat.beq (Nat.mod v 2) 0
  | .app .int _ _ => true
  | .select m _ => mem s m
  | .sum m => mem s m
  | .ite _ t e => bif t.allIn s then e.allIn s else false
  | .div _ _ | .rem _ _ => true
  | .witness _ v => Nat.beq (Nat.mod v 2) 0
  | .mapVar .int _ _ => true
  | .mapEmpty => true
  | .store m _ v => bif mem s m then v.allIn s else false
  | .mapIte _ t e => bif mem s t then mem s e else false
  | .le p | .eq p => p.allIn s
  | _ => false

/-- The integer valued nodes of a list. -/
def intNodes (T : Tree Node) : List Nat → Nat → Nat
  | [], s => s
  | i :: is, s => bif (T.get i).isInt s then intNodes T is (insert s i) else intNodes T is s

/-- Every lemma of the tree is a valid instance. -/
def lemmasOk (T : Tree Node) (s : Nat) (free : Tree Nat) : Tree Lemma → Bool
  | .leaf l => l.ok T s free
  | .node _ l r => bif lemmasOk T s free l then lemmasOk T s free r else false

/-- Check that a certificate proves an obligation. -/
def check (o : Obligation) (c : Certificate) : Bool :=
  let T := Tree.node o.size o.nodes c.ext
  bif T.ordered 0 then
    bif freeOk c.free T c.free then
      bif allB (fun a => Nat.blt a o.size) o.assumptions then
        bif Nat.blt o.goal o.size then
          force (intNodes T c.ints 0) fun ints =>
            force (mask o.assumptions) fun hyps =>
              bif lemmasOk T ints c.free c.lemmas then
                bif rowsOk T ints c.width c.slots c.rows then
                  c.proof.check ⟨T, hyps, o.goal, c.lemmas, c.width, c.rows, c.depth⟩ 0 0
                else false
              else false
        else false
      else false
    else false
  else false

end

end Kotodama
