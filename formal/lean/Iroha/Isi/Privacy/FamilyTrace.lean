import Iroha.Core.Catalog

/-! Composition for a finite family of actual handlers. A rule describes successes on the
shared ledger and authorization state under any lawful embedding of its local tables.
Choosing input arguments or an embedding is existential and never changes the handler. -/
namespace Iroha.Isi.Privacy.Family

structure Framed (w out : World Γ) : Prop where
  supply : out.ledger.supply = w.ledger.supply
  permissions : out.authz = w.authz

structure Rule (Γ : Type) where
  step : World Γ → World Γ → Prop
  frame : ∀ {w out}, step w out → Framed w out

def useHandler {σ : Type} {c : Effects} {p : Prog σ Unit} (bound : p.Within c)
    (hm : c.mints = false := by rfl) (hb : c.burns = false := by rfl)
    (hr : c.retires = false := by rfl) (ha : c.authz = false := by rfl) : Rule Γ where
  step w out := ∃ l : Lens Γ σ, (p.lift l).run w = .ok ((),out)
  frame := by
    rintro w out ⟨l,h⟩
    exact ⟨(bound.lift l).supply_eq hm hb hr h, (bound.lift l).authz_eq ha h⟩

def choose {α : Sort u} (f : α → Rule Γ) : Rule Γ where
  step w out := ∃ a, (f a).step w out
  frame := by rintro w out ⟨a,h⟩; exact (f a).frame h

/-- Bind each original handler input, including cryptographic parameters. -/
syntax "vary " "(" ident+ ")" " => " term : term
macro_rules
  | `(vary ($x:ident) => $t) => `(choose fun $x => $t)
  | `(vary ($x:ident $y:ident $xs:ident*) => $t) => `(choose fun $x => vary ($y $xs*) => $t)

abbrev Entry (Γ : Type) := (String × String) × Rule Γ

def Step (entries : List (Entry Γ)) (w out : World Γ) : Prop :=
  ∃ e ∈ entries, e.2.step w out

inductive Reachable (entries : List (Entry Γ)) (initial : World Γ) : World Γ → Prop
  | initial : Reachable entries initial initial
  | next : Reachable entries initial w → Step entries w out → Reachable entries initial out

theorem trace_frame (h : Reachable entries w out) : Framed w out := by
  induction h with
  | initial => exact ⟨rfl,rfl⟩
  | next _ step ih =>
    obtain ⟨e,_,hs⟩ := step
    have hf := e.2.frame hs
    exact ⟨hf.supply.trans ih.supply,hf.permissions.trans ih.permissions⟩

end Iroha.Isi.Privacy.Family
