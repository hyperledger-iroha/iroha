import Iroha.Core.Catalog

/-! Lift a helper over a table projection into a larger transaction, keeping the
ledger and authorization shared across the entire sequence of helper calls. -/
namespace Iroha.Isi.Registry.LifecycleProjection

structure Slice (outer inner : Type) where
  get : outer → inner
  set : outer → inner → outer
  readSet : ∀ s t, get (set s t) = t
  setRead : ∀ s, set s (get s) = s

def Slice.project (s : Slice σ τ) (w : World σ) : World τ := ⟨w.ledger,w.authz,s.get w.fam⟩
def Slice.inject (s : Slice σ τ) (base : σ) (w : World τ) : World σ := ⟨w.ledger,w.authz,s.set base w.fam⟩

def Slice.on (s : Slice σ τ) (base : σ) : Prog τ α → Prog σ α
  | .ret a => .ret a
  | .fail e => .fail e
  | .view k => .view (fun w => s.on base (k (s.project w)))
  | .setFam f k => .setFam (s.set base f) (s.on base k)
  | .setAuthz a k => .setAuthz a (s.on base k)
  | .ledger e k => .ledger e (s.on base k)

def Slice.lift (s : Slice σ τ) (p : Prog τ α) : Prog σ α := .view (fun w => s.on w.fam p)

theorem Slice.on_run (s : Slice σ τ) (base : σ) (p : Prog τ α) (w : World τ) :
    (s.on base p).run (s.inject base w) = (p.run w).map (fun (a,v) => (a,s.inject base v)) := by
  induction p generalizing w with
  | ret a => rfl
  | fail e => rfl
  | view k ih =>
    have hp : s.project (s.inject base w) = w := by simp [project,inject,s.readSet]
    simpa only [on,Prog.run,hp] using ih w w
  | setFam f k ih => exact ih {w with fam := f}
  | setAuthz a k ih => exact ih {w with authz := a}
  | ledger e k ih =>
    simp only [on,Prog.run,inject]
    cases h : e.apply w.ledger with
    | error x => rfl
    | ok l => exact ih {w with ledger := l}

theorem Slice.lift_ok (s : Slice σ τ) (p : Prog τ α) (w v : World σ) (a : α) :
    (s.lift p).run w = .ok (a,v) ↔
      ∃ u, p.run (s.project w) = .ok (a,u) ∧ v = s.inject w.fam u := by
  have h := s.on_run w.fam p (s.project w)
  have initial : s.inject w.fam (s.project w) = w := by simp [inject,project,s.setRead]
  change (s.on w.fam p).run w = _ ↔ _
  rw [initial] at h
  rw [h]
  cases hr : p.run (s.project w) with
  | error e => simp [Except.map]
  | ok r => rcases r with ⟨x,m⟩; simp [Except.map,eq_comm]; grind

theorem Slice.lift_within (s : Slice σ τ) (p : Prog τ α) (h : p.Within c) : (s.lift p).Within c := by
  intro w
  induction p with
  | ret | fail => trivial
  | view k ih => exact fun v => ih _ (h (s.project v))
  | setFam f k ih | setAuthz f k ih | ledger f k ih => exact ⟨h.1,ih h.2⟩

end Iroha.Isi.Registry.LifecycleProjection
