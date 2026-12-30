import Iroha.Isi.Privacy.X509Roots

/-! Registration, rotation and revocation preflights. The same code handles the three distinct
record types where their checks agree. Trust-anchor and certificate-policy revisions are inserted
under a fresh epoch key. A CRL replaces the single current row for its lineage. -/
namespace Iroha.Isi.Privacy.X509

abbrev Checks := List (Bool × Err)

def anchorLookup (c : Crypto) (s : State) (r : Record) (needActive : Bool) : Checks :=
  let anchor := latest s.rows .anchor r.anchorId 0
  [(r.anchorId != 0, .malformed), (indexValid c s.rows, .policy), (anchor.isSome, .notFound)] ++
    (if needActive then [(anchor.any (·.active), .policy), (anchor.any (currentRoot c s), .policy)] else [])

def policyLookup (c : Crypto) (s : State) (r : Record) : Checks :=
  let pol := latest s.rows .policy r.anchorId r.policyId
  [(r.anchorId != 0 && r.policyId != 0, .malformed), (indexValid c s.rows, .policy),
   (pol.isSome, .notFound), (pol.any (·.active), .policy)]

def authoritative (c : Crypto) (s : State) (r : Record) : Checks :=
  let anchor := latest s.rows .anchor r.anchorId 0
  let pol := latest s.rows .policy r.anchorId r.policyId
  let crl := latest s.rows .crl r.anchorId r.policyId
  [(indexValid c s.rows, .policy), (anchor.isSome, .notFound), (anchor.any (·.active), .policy),
   (pol.isSome, .notFound), (pol.any (·.active), .policy), (crl.isSome, .notFound),
   (crl.any (·.active), .policy), (r.anchorId != 0 && r.policyId != 0, .malformed),
   (anchor.any (currentRoot c s), .policy), ((s.heads r.anchorId).isSome, .notFound)]

def Key.valid (k : Key) : Bool :=
  k.anchorId != 0 && (k.kind == .anchor || k.policyId != 0) &&
    match k.kind with
    | .crl => k.epoch.isNone
    | _ => k.epoch.any (fun n => n != 0 && decide (n ≤ u64Max))

def registerChecks (c : Crypto) (s : State) (r : Record) : Checks :=
  let line := lineage s.rows r.kind r.anchorId r.policyId
  [(r.initial c, .malformed), (indexValid c s.rows, .policy),
   (decide (count s.rows r.kind < 4096), .policy)] ++
  (match r.content with
   | .anchor _ => [(decide (line.length ≤ 64), .policy), (line.isEmpty, .alreadyExists), (r.key.valid, .malformed)]
   | .policy _ => anchorLookup c s r true ++
        [(decide (line.length ≤ 64), .policy), (line.isEmpty, .alreadyExists), (r.key.valid, .malformed)]
   | .crl x => anchorLookup c s r true ++ policyLookup c s r ++
        [(x.fresh s.timestampMs, .policy), (r.key.valid, .malformed), (line.isEmpty, .alreadyExists)])

def reviseChecks (c : Crypto) (s : State) (r : Record) (op : Op) (d : Option Nat) : Checks :=
  let line := lineage s.rows r.kind r.anchorId r.policyId
  let cur := latest s.rows r.kind r.anchorId r.policyId
  let active := op == .rotate
  [(d.any (· != 0), .malformed)] ++
  (match r.content with
    | .crl _ => authoritative c s r
    | _ => [(indexValid c s.rows, .policy), (decide (count s.rows r.kind < 4096), .policy)] ++
        (if r.kind == .policy then anchorLookup c s r active else []) ++
        [(decide (line.length ≤ 64), .policy), (decide (line.length < 64), .policy),
         (r.anchorId != 0 && (r.kind == .anchor || r.policyId != 0), .malformed),
         (indexValid c s.rows, .policy), (cur.isSome, .notFound)]) ++
  [(cur.map (·.digest) == d, .policy), (cur.any (fun old => transition c old r active), .policy)] ++
  (match r.content with
   | .crl x => (if active then [(x.fresh s.timestampMs, .policy)] else []) ++ [(r.key.valid, .malformed)]
   | _ => (if op == Op.revoke then
             [(indexValid c s.rows, .policy), (noChildren s.rows r.kind r.anchorId r.policyId, .policy)]
           else []) ++
       [(r.key.valid, .malformed), (!s.rows.any (fun row => row.key == r.key), .alreadyExists)])

def checks (c : Crypto) (op : Op) (r : Record) (d : Option Nat) (w : World State) : Checks :=
  let s := w.fam
  let n := c.frame op r d
  [(n.isSome && decide (n.getD 0 ≤ u64Max), .malformed), (s.budget.admits (n.getD 0), .policy)] ++
  (if op == .register then registerChecks c s r else reviseChecks c s r op d) ++
  [(r.valid c && s.ctx.height != 0, .malformed)] ++
  (match r.content with
   | .anchor v => if op == Op.revoke then [] else appendChecks c s r v
   | _ => []) ++
  [(s.budget.admits (n.getD 0), .policy)]

def after (c : Crypto) (op : Op) (r : Record) (d : Option Nat) (w : World State) : State :=
  let s := w.fam
  let rooted := match r.content with
    | .anchor v => if op == Op.revoke then s else s.append c r v
    | _ => s
  let kept := if r.kind == .crl then s.rows.filter (fun v => v.key != r.key) else s.rows
  { rooted with rows := ⟨r.key, some r, s.ctx.height⟩ :: kept
                budget := s.budget.charge ((c.frame op r d).getD 0) }

def exec (op : Op) (c : Crypto) (a : AccountId) (r : Record) (d : Option Nat) : Prog State Unit :=
  governedWrite State.ctx a (checks c op r d) (after c op r d)

theorem ok_iff (op : Op) (c : Crypto) (a : AccountId) (r : Record) (d : Option Nat)
    (w w' : World State) :
    (exec op c a r d).run w = .ok ((), w') ↔ Governed State.ctx a w ∧
      (∀ g ∈ checks c op r d w, g.1 = true) ∧ w' = {w with fam := after c op r d w} :=
  governedWrite_ok ..

theorem within (op : Op) (c : Crypto) (a : AccountId) (r : Record) (d : Option Nat) :
    (exec op c a r d).Within Effects.tables := governedWrite_within _ _ _ _

theorem authority (h : (exec op c a r d).run w = .ok ((), w')) : Governed State.ctx a w :=
  ((ok_iff ..).1 h).1

/-- A later write preserves every previously published anchor or policy revision byte-for-byte,
including its original height. This also holds when replacing the current CRL. -/
theorem preserves_history (h : (exec op c a r d).run w = .ok ((), w'))
    (row : Cell) (hm : row ∈ w.fam.rows) (hk : row.key.kind ≠ .crl) : row ∈ w'.fam.rows := by
  obtain ⟨_, _, rfl⟩ := (ok_iff ..).1 h
  apply List.mem_cons_of_mem
  change row ∈ (if r.kind == .crl then w.fam.rows.filter (fun v => v.key != r.key) else w.fam.rows)
  split
  · rename_i hcrl
    have hne : row.key ≠ r.key := fun e => hk (by simpa [e, Record.key] using beq_iff_eq.mp hcrl)
    simp [hm, hne]
  · exact hm

inductive Reachable (c : Crypto) (start : World State) : World State → Prop
  | initial : Reachable c start start
  | next : Reachable c start w → (exec op c a r d).run w = .ok ((), w') → Reachable c start w'

theorem reachable_history (h : Reachable c start w) (row : Cell) (hm : row ∈ start.fam.rows)
    (hk : row.key.kind ≠ .crl) : row ∈ w.fam.rows := by
  induction h with
  | initial => exact hm
  | next _ hs ih => exact preserves_history hs row ih hk

theorem revision (h : (exec op c a r d).run w = .ok ((), w')) (hn : op ≠ .register) :
    ∃ old, latest w.fam.rows r.kind r.anchorId r.policyId = some old ∧
      d = some old.digest ∧ old.active = true ∧ r.epoch = old.epoch + 1 ∧
      r.previous = some old.digest ∧ r.active = (op == .rotate) := by
  let cur := latest w.fam.rows r.kind r.anchorId r.policyId
  have hg := ((ok_iff ..).1 h).2.1
  have included : ∀ g ∈ reviseChecks c w.fam r op d, g ∈ checks c op r d w := by
    intro g hg
    simp [checks, hn, hg]
  have takeGuard (b : Bool) (hg' : (b, Err.policy) ∈ reviseChecks c w.fam r op d) : b = true :=
    hg (b, .policy) (included _ hg')
  have ht := takeGuard (cur.any (fun old => transition c old r (op == .rotate)))
    (by simp [reviseChecks, cur])
  have hd := takeGuard (cur.map (·.digest) == d) (by simp [reviseChecks, cur])
  cases hc : cur with
  | none => simp [hc] at ht
  | some old =>
    simp only [hc, Option.any_some] at ht
    simp only [hc, Option.map_some, beq_iff_eq] at hd
    refine ⟨old, hc, hd.symm, ?_⟩
    simp only [transition, Bool.and_eq_true, beq_iff_eq] at ht
    grind only

/-- The history bound applies equally to rotation and revocation of active anchor/policy records. -/
theorem revocation_capacity (h : (exec .revoke c a r d).run w = .ok ((), w')) (hk : r.kind ≠ .crl) :
    count w.fam.rows r.kind < 4096 ∧ (lineage w.fam.rows r.kind r.anchorId r.policyId).length < 64 := by
  have hg := ((ok_iff ..).1 h).2.1
  have hl := hg (decide ((lineage w.fam.rows r.kind r.anchorId r.policyId).length < 64), .policy)
    (by cases hr : r.content <;> simp_all [checks, reviseChecks, Record.kind])
  have hc := hg (decide (count w.fam.rows r.kind < 4096), .policy)
    (by cases hr : r.content <;> simp_all [checks, reviseChecks, Record.kind])
  exact ⟨of_decide_eq_true hc, of_decide_eq_true hl⟩

end Iroha.Isi.Privacy.X509
