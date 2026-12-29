import FastpqImportLink

/-! Relate the decoded lazy-bind records to writes in the same process
that executed the stubs. Each event denotes publication of one resolved
symbol. The host supplies lookup results. No ordering of completed
publications is required for distinct slots.
TODO: derive lookup results and synchronization from the host loader. -/
namespace Fastpq.Security.ImportResolve
open IteratorMapping (Process Completion)
open IteratorProcess (store CanStore)
open ImportLink (Mapped Slots Targets overlay branch zeroEntry copyEntry)
open ContextStubs (dataBase zeroPC copyPC)
open ScalarLink (Valid)
set_option maxRecDepth 16384
set_option maxHeartbeats 220000
noncomputable section

inductive Symbol where
  | zero | copy
  deriving DecidableEq

def pc : Symbol → Nat
  | .zero => zeroPC
  | .copy => copyPC

def offset : Symbol → Nat
  | .zero => 216
  | .copy => 576

def record : Symbol → List Nat
  | .zero => ContextStubs.zeroRecord
  | .copy => ContextStubs.copyRecord

def name : Symbol → String
  | .zero => "_bzero"
  | .copy => "_memcpy"

def helper : Symbol → Nat
  | .zero => zeroEntry
  | .copy => copyEntry

def target (slide : Nat) (t : Targets) : Symbol → Nat
  | .zero => ImportLink.zeroTarget slide t
  | .copy => ImportLink.copyTarget slide t

def update (t : Targets) (k : Symbol) (address : UInt64) : Targets :=
  match k with
  | .zero => {t with zero := some address}
  | .copy => {t with copy := some address}

theorem decoded (k : Symbol) :
    ContextStubs.decode (record k) = some (dataBase+offset k,(name k).toList.map Char.toNat) := by
  cases k
  · exact ContextStubs.bindings.1
  · exact ContextStubs.bindings.2

theorem patchable (rest : Completion) (m : Process) {slide : Nat}
    (v : Valid slide) (room : slide+dataBase+0x80000 ≤ 2^64) (t : Targets) (k : Symbol) :
    let a := slide+dataBase+offset k
    a%8 = 0 ∧ a+8 ≤ 2^64 ∧ CanStore (overlay rest m slide t) a := by
  have al := v.1
  refine ⟨?_,?_,?_⟩
  · cases k <;> simp only [dataBase,offset] <;> omega
  · cases k <;> simp only [offset] <;> omega
  intro i hi
  have atFile := ImportLink.placed rest m slide (i := offset k+i)
    (by cases k <;> simp only [offset] <;> omega)
  rw [← Nat.add_assoc] at atFile
  simp only [overlay,ImportLink.first,store,atFile]
  split <;> split <;> exact ⟨_,rfl,by change IteratorMapping.writable 3 = true; decide,
    by change IteratorMapping.readable 3 = true; decide⟩

/-- This is the successful DO_BIND update. A lookup error cannot
supply a patch. The record chooses both the symbol and its slot. -/
def publish (s : Process) (slide : Nat) (k : Symbol) (lookup : List Nat → Option UInt64) :
    Option Process := do
  let (slot,sym) ← ContextStubs.decode (record k)
  let addr ← lookup sym
  return store s (slide+slot) addr.toNat

private theorem overwrite (s : Process) (p u v : Nat) :
    store (store s p u) p v = store s p v := by
  funext i
  simp only [store]
  split
  · cases s i <;> rfl
  · rfl

private theorem commute (s : Process) (p q u v : Nat) (apart : p+8 ≤ q) :
    store (store s p u) q v = store (store s q v) p u := by
  funext i
  simp only [store]
  split <;> split <;> first | rfl | omega

theorem patched (rest : Completion) (m : Process) (slide : Nat) (t : Targets)
    (k : Symbol) (addr : UInt64) :
    store (overlay rest m slide t) (slide+dataBase+offset k) addr.toNat =
      overlay rest m slide (update t k addr) := by
  cases k
  · simp only [overlay,ImportLink.first,offset,update,ImportLink.copyTarget,ImportLink.zeroTarget,
      Option.map_some,Option.getD_some]
    rw [← commute _ (slide+dataBase+216) (slide+dataBase+576) _ _ (by omega),overwrite]
  · simp only [overlay,ImportLink.first,offset,update,ImportLink.copyTarget,ImportLink.zeroTarget,
      Option.map_some,Option.getD_some,overwrite]

theorem lookup_result (rest : Completion) (m : Process) (slide : Nat) (t : Targets)
    (k : Symbol) (lookup : List Nat → Option UInt64) :
    publish (overlay rest m slide t) slide k lookup =
      (lookup ((name k).toList.map Char.toNat)).map
        (fun addr => overlay rest m slide (update t k addr)) := by
  simp only [publish,decoded,bind,Option.bind_some]
  cases lookup ((name k).toList.map Char.toNat) <;>
    simp only [Option.bind_some,Option.bind_none,Option.map_some,Option.map_none,
      ← Nat.add_assoc,patched] <;> rfl

def Event := Symbol × UInt64

def applyEvent (slide : Nat) (s : Process) (e : Event) :=
  store s (slide+dataBase+offset e.1) e.2.toNat

def after (t : Targets) (es : List Event) :=
  es.foldl (fun q e => update q e.1 e.2) t

theorem trace (rest : Completion) (m : Process) (slide : Nat) (t : Targets) (es : List Event) :
    es.foldl (applyEvent slide) (overlay rest m slide t) = overlay rest m slide (after t es) := by
  induction es generalizing t with
  | nil => rfl
  | cons e es ih =>
    rw [List.foldl_cons,applyEvent,patched,ih]
    rfl

theorem dispatch {m : Process} {slide : Nat} {t : Targets} (h : Slots m slide t) (k : Symbol) :
    branch m (slide+pc k) = some (target slide t k) := by
  cases k
  · exact h.zero
  · exact h.copy

theorem repeated {m : Process} {slide : Nat} (rest : Completion) (h : Mapped m slide)
    (v : Valid slide) (room : slide+dataBase+0x80000 ≤ 2^64) (t : Targets) (es : List Event) :
    let s := es.foldl (applyEvent slide) (overlay rest m slide t)
    Slots s slide (after t es) ∧ ∀ k,
      branch s (slide+pc k) = some (target slide (after t es) k) ∧
      CanStore s (slide+dataBase+offset k) := by
  rw [trace]
  have ok := ImportLink.slots rest h v room (after t es)
  exact ⟨ok,fun k => ⟨dispatch ok k,(patchable rest m v room _ k).2.2⟩⟩

theorem first_use {m : Process} {slide : Nat} (rest : Completion) (h : Mapped m slide)
    (v : Valid slide) (room : slide+dataBase+0x80000 ≤ 2^64) (k : Symbol) (a : UInt64) :
    let s := overlay rest m slide ⟨none,none⟩
    let u := applyEvent slide s (k,a)
    branch s (slide+pc k) = some (slide+helper k) ∧
    branch u (slide+pc k) = some a.toNat ∧
    (∀ j, j ≠ k → branch u (slide+pc j) = branch s (slide+pc j)) ∧
    (∀ i, i < slide+dataBase+offset k ∨ slide+dataBase+offset k+8 ≤ i → u i = s i) := by
  have before := ImportLink.slots rest h v room ⟨none,none⟩
  have done := ImportLink.slots rest h v room (update ⟨none,none⟩ k a)
  refine ⟨?_,?_,?_,?_⟩
  · rw [dispatch before]
    cases k <;> rfl
  · change branch (store _ (slide+dataBase+offset k) a.toNat) _ = _
    rw [patched,dispatch done]
    cases k <;> rfl
  · intro j ne
    change branch (store _ (slide+dataBase+offset k) a.toNat) _ = _
    rw [patched,dispatch done,dispatch before]
    cases k <;> cases j <;> first | rfl | contradiction
  · intro i bound
    have out : ¬ (slide+dataBase+offset k ≤ i ∧ i < slide+dataBase+offset k+8) := by omega
    simp only [applyEvent,store,out,↓reduceIte]

structure Checked (m : Process) (slide : Nat) : Prop where
  writes : ∀ rest t k, let a := slide+dataBase+offset k
    a%8 = 0 ∧ a+8 ≤ 2^64 ∧ CanStore (overlay rest m slide t) a
  resolve : ∀ rest t k lookup, publish (overlay rest m slide t) slide k lookup =
    (lookup ((name k).toList.map Char.toNat)).map (fun addr => overlay rest m slide (update t k addr))
  fresh : ∀ rest k a,
    let s := overlay rest m slide ⟨none,none⟩
    let u := applyEvent slide s (k,a)
    branch s (slide+pc k) = some (slide+helper k) ∧
    branch u (slide+pc k) = some a.toNat ∧
    (∀ j, j ≠ k → branch u (slide+pc j) = branch s (slide+pc j)) ∧
    (∀ i, i < slide+dataBase+offset k ∨ slide+dataBase+offset k+8 ≤ i → u i = s i)
  later : ∀ rest t es, let s := es.foldl (applyEvent slide) (overlay rest m slide t)
    Slots s slide (after t es) ∧ ∀ k,
      branch s (slide+pc k) = some (target slide (after t es) k) ∧
      CanStore s (slide+dataBase+offset k)

theorem checked {m : Process} {slide : Nat} (h : Mapped m slide)
    (v : Valid slide) (room : slide+dataBase+0x80000 ≤ 2^64) : Checked m slide :=
  ⟨fun rest => patchable rest m v room,fun rest => lookup_result rest m slide,
    fun rest => first_use rest h v room,fun rest => repeated rest h v room⟩

end
end Fastpq.Security.ImportResolve
