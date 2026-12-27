import Fastpq.Security.MirBlocks

/-! Kernel-checked normalization of the q77 register programs. Each site is
independent, including the two fallible calls at every FRI iteration. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::impl DecodedProof {
-- Rust: crates/norito/src/lib.rs::fn decode_canonical_with_limits<

namespace Fastpq.Security.MirTranslation
open Blocks

set_option maxRecDepth 8192
set_option maxHeartbeats 6000000

def reject := Tree.done (.lit false)
def accept := Tree.done (.lit true)
def result (s : Site) := Tree.done (.ask s 0)

abbrev Path := List (Site × Nat)
def tests : Path → Tree → Tree
  | [], t => t
  | (s,i)::ss, t => .test s i (tests ss t) reject
def passes (x : Inputs) (p : Path) := p.all fun a => x a.1 a.2

theorem tests_eval (x : Inputs) (p : Path) (t : Tree) :
    (tests p t).eval x = if passes x p then t.eval x else some false := by
  induction p with
  | nil => rfl
  | cons a p ih =>
    obtain ⟨s,i⟩ := a
    simp only [tests, Tree.eval,ih,passes,List.all_cons]
    exact (show ∀ a b : Bool, (if a then (if b then t.eval x else some false) else some false) =
      (if a && b then t.eval x else some false) from by intro a b; cases a <;> rfl) (x s i) (passes x p)

private theorem both (b c : Bool) :
    (if b then some c else some false) = some (b && c) := by cases b <;> rfl

def initial : Path :=
  [(.first,0),(.dummy,0),(.row,0),(.alpha,0),(.quotient,0),(.z,0),(.answers,0),(.lambda,0)]

def folds : Path := [(.root,1),(.beta,1),(.root,2),(.beta,2),(.root,3),(.beta,3),
  (.root,4),(.beta,4),(.root,5),(.beta,5),(.last,6),(.challenge,6)]

def finalChecks : Path :=
  [(.plans,6),(.geometry,6),(.ood,6),(.authenticate,6),(.chains,6)]

def transcript := initial ++ folds ++ [(.queries,6)]

/-- Both normal drops after matching the Queries variant lead to the
same continuation. The error arm always rejects. -/
theorem bound_tree :
    compile boundCode = tests initial (tests folds
      (.test .queries 6 (.test .queries 6 (tests finalChecks accept) (tests finalChecks accept))
        (.test .queries 6 reject reject))) := by rfl

theorem bound_return (x : Inputs) :
    start boundCode x = some (passes x transcript && passes x finalChecks) := by
  rw [execute,bound_tree,tests_eval,tests_eval]
  simp only [Tree.eval,tests_eval,transcript,passes,List.all_append,List.all_cons,List.all_nil,
    accept,reject,Bit.eval,ite_self,Bool.and_true,Bool.and_assoc]
  exact (show ∀ a b c d : Bool, (if a then (if b then (if c then
    (if d then some true else some false) else some false) else some false) else some false) =
    some (a && (b && (c && d))) from by
      intro a b c d
      cases a <;> cases b <;> cases c <;> cases d <;> rfl)
    (passes x initial) (passes x folds) (x .queries 6) (passes x finalChecks)

theorem decode_return (x : Inputs) :
    start decodeCode x = some (x .size 0 && x .canonical 0 && x .count 0 && x .shape 0) := by
  rw [execute, show compile decodeCode =
    tests [(.size,0),(.canonical,0),(.count,0),(.shape,0)] accept from rfl,tests_eval]
  simp only [passes,List.all_cons,List.all_nil,accept,Tree.eval,Bit.eval,both,Bool.and_true,Bool.and_assoc]

theorem wrappers (x : Inputs) :
    start frameCode x = some (x .enter 0) ∧
    start committedCode x = some (x .callbackBody 0) ∧
    start bodyCode x = some (x .policy 0 && x .decoder 0 && x .decoded 0) ∧
    start decodedCode x = some (x .binding 0 && x .bound 0) := by
  simp only [execute, show compile frameCode = result .enter from rfl,
    show compile committedCode = result .callbackBody from rfl,
    show compile bodyCode = tests [(.policy,0),(.decoder,0)] (result .decoded) from rfl,
    show compile decodedCode = tests [(.binding,0)] (result .bound) from rfl,tests_eval]
  simp only [result,passes,List.all_cons,List.all_nil,Tree.eval,Bit.eval,both,Bool.and_true]
  trivial

def failedDrop := Tree.test .payload 0 reject (.test .dropped 0 reject reject)
def failedScope := Tree.test .badCompression 0 (.test .badTag 0 failedDrop failedDrop)
  (.test .badEncoding 0 failedDrop failedDrop)

theorem scopes (x : Inputs) :
    start canonicalCode x = some (x .slot 0 && x .value 0) ∧
    start slotCode x = some (x .header 0 && x .outer 0) ∧
    start scopeCode x = some (x .inner 0) ∧
    start scopedCode x = some (x .payload 0 && x .populated 0 && x .reencode 0) ∧
    start fieldCode x = some (x .plain 0 && x .typed 0) ∧
    start reencodeCode x = some (x .finish 0) := by
  simp only [execute,
    show compile canonicalCode = tests [(.slot,0)] (result .value) from rfl,
    show compile slotCode = tests [(.header,0)] (result .outer) from rfl,
    show compile scopeCode = result .inner from rfl,
    show compile scopedCode = .test .payload 0
      (.test .populated 0 (result .reencode) failedDrop) failedScope from rfl,
    show compile fieldCode = tests [(.plain,0)] (result .typed) from rfl,
    show compile reencodeCode = result .finish from rfl,tests_eval]
  simp only [failedDrop,failedScope,reject,result,passes,List.all_cons,List.all_nil,Tree.eval,
    Bit.eval,ite_self,both,Bool.and_true,Bool.and_assoc]
  trivial

theorem framing (x : Inputs) :
    start headerCode x = some (x .read 0 && x .compression 0 && x .flags 0) ∧
    start payloadCode x = some (x .plain 0) ∧
    start plainCode x = some (x .compression 0 && x .schema 0 && x .archive 0) ∧
    start archiveCode x = some (x .verified 0 &&
      if x .standard 0 then x .archiveLimit 0 else x .explicitLimit 0) ∧
    start checksumCode x = some (x .slice 0 && x .length 0 && x .padding 0 && x .crc 0) := by
  simp only [execute,
    show compile headerCode = tests [(.read,0),(.compression,0),(.flags,0)] accept from rfl,
    show compile payloadCode = result .plain from rfl,
    show compile plainCode = tests [(.compression,0),(.schema,0)] (result .archive) from rfl,
    show compile archiveCode = tests [(.verified,0)] (.test .standard 0
      (tests [(.archiveLimit,0)] accept) (tests [(.explicitLimit,0)] accept)) from rfl,
    show compile checksumCode = tests [(.slice,0),(.length,0),(.padding,0),(.crc,0)] accept
      from rfl,tests_eval,Tree.eval]
  simp only [result,accept,passes,List.all_cons,List.all_nil,Tree.eval,Bit.eval,both,Bool.and_true,
    Bool.and_assoc]
  simp only [true_and,and_true]
  by_cases h : x .standard 0 = true <;> simp only [h,if_true,Bool.false_eq_true,if_false,both]

end Fastpq.Security.MirTranslation
