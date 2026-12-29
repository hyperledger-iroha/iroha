import FastpqDecodedStorage

/-! Lower retained Vec values to their concrete slots. The same value can
first live in two decoder outputs, then in the assembled DecodedProof.
Children always live in the heap slice. The theorem below recovers the
drop order by following the program extracted from the destructor. -/

-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct DecodedProof {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct FriRound {
namespace Fastpq.Security.HeapPlan
open DecodedHeap (Request Header read header visit gather)
open DecodedRecipe (Field Task)
open ReturnBytes (Memory)
set_option maxRecDepth 4096
set_option maxHeartbeats 800000

abbrev Address := Nat → Nat
abbrev Pairs := Fin 5 → Header × Header

inductive Item where
  | vector (f : Field) (value : Header)
  | rounds (ptr : Nat) (parts : Pairs)

def outer : Field := ⟨192,8,48⟩
def groups : Field := ⟨0,8,496⟩
def siblings : Field := ⟨24,1,32⟩

def atField (addr : Address) (f : Field) (h : Header) : Request :=
  ⟨addr f.offset,f.alignment,f.stride,h⟩

def task : Item → Task
  | .vector f _ => ⟨f,[]⟩
  | .rounds _ _ => ⟨outer,[groups,siblings]⟩

def base (p : Nat) : Address := (p + ·)

def children (p : Nat) (parts : Pairs) (i : Fin 5) :=
  let loc := base (p+i.val*48)
  [atField loc groups (parts i).1, atField loc siblings (parts i).2]

def fields (addr : Address) : Item → List Request
  | .vector f h => [atField addr f h]
  | .rounds p parts =>
    (List.ofFn (children p parts)).flatten ++ [atField addr outer ⟨p,5,5⟩]

def requests (addr : Address) (items : List Item) := items.flatMap (fields addr)

/-- Local Layout::array and address checks. The pointer for a zero
capacity Vec must still be aligned and non-null. -/
def Valid (q : Request) :=
  q.slot%8 = 0 ∧ q.slot+24 ≤ 2^64 ∧
  0 < q.header.pointer ∧ 0 < q.alignment ∧ 0 < q.stride ∧
  q.header.pointer % q.alignment = 0 ∧ q.header.length ≤ q.header.capacity ∧
  q.bytes < 2^63 ∧ q.header.pointer+q.bytes ≤ 2^64

instance (q : Request) : Decidable (Valid q) := by unfold Valid; infer_instance

def Initialized (m : Memory) (q : Request) :=
  Valid q ∧ header m q.slot = some q.header

theorem read_field {m : Memory} {p : Nat} {f : Field} {h : Header}
    (ok : Initialized m (atField (base p) f h)) :
    read m p f = some (atField (base p) f h) :=
  (DecodedHeap.read_iff ..).mpr ⟨rfl,rfl,rfl,ok.1.1,ok.1.2.1,ok.2,ok.1.2.2⟩

theorem rows {m : Memory} {ptr : Nat} {parts : Pairs}
    (ok : ∀ q ∈ (List.ofFn (children ptr parts)).flatten, Initialized m q) :
    (List.ofFn (fun i : Fin 5 => ptr+i.val*48)).mapM
      (fun a => [groups,siblings].mapM (read m a)) =
      some (List.ofFn (children ptr parts)) := by
  have one (i : Fin 5) :
      [groups,siblings].mapM (read m (ptr+i.val*48)) = some (children ptr parts i) := by
    have onRow (q) (mem : q ∈ children ptr parts i) :=
      ok q (List.mem_flatten.mpr ⟨_,List.mem_ofFn.mpr ⟨i,rfl⟩,mem⟩)
    have left := read_field (m := m) (p := ptr+i.val*48) (f := groups) (h := (parts i).1)
      (onRow _ List.mem_cons_self)
    have right := read_field (m := m) (p := ptr+i.val*48) (f := siblings) (h := (parts i).2)
      (onRow _ (List.mem_cons_of_mem _ List.mem_cons_self))
    rw [List.mapM_cons,left,List.mapM_cons,right]
    rfl
  have lift {α β : Type} {n : Nat} (f : Fin n → α) (g : α → Option β) (ys : Fin n → β)
      (each : ∀ i, g (f i) = some (ys i)) :
      (List.ofFn f).mapM g = some (List.ofFn ys) := by
    induction n with
    | zero => simp
    | succ n ih =>
      rw [List.ofFn_succ,List.ofFn_succ,List.mapM_cons,each,
        ih (fun i => f i.succ) (fun i => ys i.succ) (fun i => each i.succ)]
      rfl
  exact lift _ _ _ one

theorem visit_eq (m : Memory) (p : Nat) (x : Item)
    (ok : ∀ q ∈ fields (base p) x, Initialized m q) :
    visit m p (task x) = some (fields (base p) x) := by
  cases x with
  | vector f v =>
    have hit := read_field (p := p) (f := f) (h := v) (ok _ List.mem_cons_self)
    simp only [visit,task,hit,bind,Option.bind_some]; rfl
  | rounds ptr parts =>
    have last := read_field (p := p) (f := outer) (h := ⟨ptr,5,5⟩)
      (ok _ (List.mem_append_right _ List.mem_cons_self))
    have loop := DecodedHeap.elements _ _ _ _ last
    have aligned := rows (m := m) (ptr := ptr) (parts := parts) fun q mem =>
      ok q (List.mem_append_left _ mem)
    simp only [visit,task,last,bind,Option.bind_some,List.isEmpty_cons,
      Bool.false_eq_true,↓reduceIte,loop]
    simp only [atField,outer]
    rw [aligned]
    rfl

theorem gather_eq (m : Memory) (p : Nat) (items : List Item)
    (ok : ∀ q ∈ requests (base p) items, Initialized m q) :
    gather m p (items.map task) = some (requests (base p) items) := by
  have build (xs : List Item) (all : ∀ q ∈ requests (base p) xs, Initialized m q) :
      (xs.map task).mapM (visit m p) = some (xs.map (fields (base p))) := by
    induction xs with
    | nil => rfl
    | cons x xs ih =>
      simp only [requests,List.flatMap_cons] at all
      have first := visit_eq m p x fun q mem => all q (List.mem_append_left _ mem)
      have rest := ih fun q mem => all q (List.mem_append_right _ mem)
      rw [List.map_cons,List.mapM_cons,first,rest]
      rfl
  rw [gather,build items ok,Option.map_some,requests,List.flatMap_def]

theorem recovered (m : Memory) (p : Nat) (items : List Item)
    (program : items.map task = DecodedRecipe.proof ++ DecodedRecipe.plans)
    (ok : ∀ q ∈ requests (base p) items, Initialized m q) :
    DecodedHeap.schedule m p = some (requests (base p) items) := by
  rw [DecodedHeap.schedule_eq,← program,gather_eq m p items ok]

end Fastpq.Security.HeapPlan
