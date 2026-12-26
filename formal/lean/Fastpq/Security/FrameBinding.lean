import Fastpq.Security.DeepWire
import Fastpq.Security.PayloadBytes

/-! Map the typed arguments of the compact framing owner to oracle addresses.
The comparison is before Norito serialization. A level and an index occupy
different 32-bit fields. The out-of-domain answer uses leaf tag 5 and no path.
A chain input retains every raw tape word in the response register's order. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn shape(self)
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn leaf_frame<
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn hash_parent(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn hash_ood(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn chain(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(
-- Rust: crates/fastpq_prover/src/backend/compact_sha3.rs::fn frame<
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_LENGTHS:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_ARITIES:

namespace Fastpq.Security.FrameBinding
open Oracle DeepWire DeepGeometry QueryPathsAlgebra DecoderRefinement VerifierSchedule
noncomputable section

abbrev Bytes := List UInt8

/-- The context label identifies the absorbed prefix. The remaining fields
are the arguments of Context::frame in declaration order. -/
structure Frame where
  context : Nat
  kind : Nat
  oracle : Nat
  round : Nat
  level : Nat
  index : Nat
  outputBytes : Nat
  fields : List Bytes

inductive Tree where
  | row | pair | fri (round : Fin 5) | terminal | ood

def stage : Fin 5 → Stage
  | 0 => s₀ | 1 => s₁ | 2 => s₂ | 3 => s₃ | 4 => s₄

-- Begin translated frame fields.
def domain : Tree → Nat × Nat
  | .row => (1,0)
  | .pair => (3,0)
  | .fri j => (4,j.val)
  | .terminal => (4,5)
  | .ood => (5,0)

def leaf (ctx : Nat) (t : Tree) (i : Nat) (payload : Bytes) : Frame :=
  ⟨ctx,1,(domain t).1,(domain t).2,0,i,32,[payload]⟩

def parent (ctx : Nat) (t : Tree) (l i : Nat) (a b : Bytes) : Frame :=
  ⟨ctx,2,(domain t).1,(domain t).2,l,i,32,[a,b]⟩

def chain (ctx r : Nat) (raw root : Bytes) : Frame :=
  ⟨ctx,3,0,r,0,0,32,[raw,root]⟩

def draw (ctx r : Nat) (prev : Bytes) : Frame :=
  ⟨ctx,4,0,r,0,0,extent r,[prev]⟩
-- End translated frame fields.

def pos (t : Tree) (l i : Nat) : Nat :=
  (domain t).1 + 256 * ((domain t).2 + 256 * (l + 2^32 * i))

def ordinal (s : Stage) : Fin 5 :=
  if s.width = 524288 then 0 else if s.width = 32768 then 1 else
    if s.width = 4096 then 2 else if s.width = 512 then 3 else 4

def labels : Labels :=
  ⟨pos .row,pos .pair,fun s => pos (.fri (ordinal s)),pos .terminal⟩

theorem positions :
    labels.row = pos .row ∧ labels.pair = pos .pair ∧ labels.last = pos .terminal ∧
    (keys labels).ood.pos = pos .ood 0 0 ∧
    ∀ j, labels.fri (stage j) = pos (.fri j) := by
  refine ⟨rfl,rfl,rfl,rfl,?_⟩
  have h : ∀ j, ordinal (stage j) = j := by decide
  intro j
  change pos (.fri (ordinal (stage j))) = _
  rw [h]

private theorem bounds (t : Tree) : (domain t).1 < 256 ∧ (domain t).2 < 256 := by
  cases t <;> simp [domain] <;> omega

private theorem distinct {t u : Tree} (h : domain t = domain u) : t = u := by
  cases t <;> cases u <;> simp [domain] at h ⊢ <;> omega

theorem position_eq {t u : Tree} {l k i j : Nat} (hl : l < 2^32) (hk : k < 2^32) :
    pos t l i = pos u k j ↔ t = u ∧ l = k ∧ i = j := by
  constructor
  · intro eq
    have a := bounds t
    have b := bounds u
    unfold pos at eq
    exact ⟨distinct (Prod.ext (by omega) (by omega)),by omega,by omega⟩
  · rintro ⟨rfl,rfl,rfl⟩
    rfl

def wordsIn : Tree → Nat
  | .row => 301
  | .pair => 12
  | .fri j => (stage j).arity * 4
  | .terminal => 512
  | .ood => 2416

/-- Every framed input retains the original byte slices. The widths alone
suffice for injectivity, even without the canonical field checks. -/
inductive Call where
  | leaf (ctx : Nat) (t : Tree) (i : Nat) (payload : Bytes)
      (size : payload.length = 8 * wordsIn t)
  | parent (ctx : Nat) (t : Tree) (l : Fin (2^32)) (i : Nat) (a b : Bytes)
      (left : a.length = 32) (right : b.length = 32)
  | chain (ctx r : Nat) (tape root : Bytes)
      (len : tape.length = extent r) (size : root.length = 32)
  | draw (ctx r : Nat) (prev : Bytes) (size : prev.length = 32)

def Call.frame : Call → Frame
  | .leaf c t i bs _ => FrameBinding.leaf c t i bs
  | .parent c t l i a b _ _ => FrameBinding.parent c t l i a b
  | .chain c r bs root _ _ => FrameBinding.chain c r bs root
  | .draw c r prev _ => FrameBinding.draw c r prev

def Call.address : Call → Address
  | .leaf c t i bs _ => .leaf c (pos t 0 i) (little bs)
  | .parent c t l i a b _ _ => .parent c (pos t l i) (little a) (little b)
  | .chain c r bs root _ _ => .chain c r (pack (roundWords r) (words bs)) (little root)
  | .draw c r prev _ => .draw c r (little prev)

private theorem restore {bs : Bytes} {n : Nat} (len : bs.length = 8*n) :
    writeLE (8*n) (little bs) = bs := by
  obtain ⟨tape,eq⟩ := from_bytes len
  have h := (label_decode tape).1
  rwa [label,eq] at h

theorem tape_bytes {r : Nat} {bs : Bytes} (len : bs.length = extent r) :
    materialize r (pack (roundWords r) (words bs)) = bs := by
  rw [extent_eq] at len
  obtain ⟨tape,eq⟩ := from_bytes len
  let a := Address.draw 0 r 0
  have h : words bs ∈ (alphabet.values a).map (raw a) := by
    rw [all_raw]
    exact tape
  obtain ⟨y,hy,ey⟩ := List.mem_map.mp h
  conv => lhs; unfold materialize; rw [← ey]
  change bytesOf (raw a (pack (width a) (raw a y))) = bs
  rw [inverse hy,ey,eq]

private def project (f : Frame) : Address :=
  let p := f.oracle + 256 * (f.round + 256 * (f.level + 2^32 * f.index))
  match f.kind, f.fields with
  | 1, [bs] => .leaf f.context p (little bs)
  | 2, [a,b] => .parent f.context p (little a) (little b)
  | 3, [bs,root] => .chain f.context f.round (pack (roundWords f.round) (words bs)) (little root)
  | _, _ => .draw f.context f.round (little (f.fields.headD []))

private theorem projected (x : Call) : project x.frame = x.address := by
  cases x <;> rfl

private theorem bytes_eq {xs ys : Bytes} {n : Nat} (a : xs.length = 8*n)
    (b : ys.length = 8*n) (h : little xs = little ys) : xs = ys :=
  (restore a).symm.trans ((congrArg (writeLE (8*n)) h).trans (restore b))

theorem address_injective {x y : Call} (eq : x.address = y.address) : x = y := by
  cases x <;> cases y <;> simp only [Call.address,Address.leaf.injEq,
    Address.parent.injEq,Address.chain.injEq,Address.draw.injEq] at eq <;> try contradiction
  · next _ _ _ _ ha _ _ _ _ hb =>
      obtain ⟨rfl,p,h⟩ := eq
      obtain ⟨rfl,_,rfl⟩ := (position_eq (by decide) (by decide)).mp p
      cases bytes_eq ha hb h
      rfl
  · next _ _ l _ _ _ ha hb _ _ k _ _ _ hc hd =>
      obtain ⟨rfl,p,a,b⟩ := eq
      obtain ⟨rfl,e,rfl⟩ := (position_eq l.isLt k.isLt).mp p
      cases Fin.ext e
      cases bytes_eq (n := 4) ha hc a
      cases bytes_eq (n := 4) hb hd b
      rfl
  · next _ r _ _ ha hb _ _ _ _ hc hd =>
      obtain ⟨rfl,rfl,a,b⟩ := eq
      cases (tape_bytes ha).symm.trans ((congrArg (materialize r) a).trans (tape_bytes hc))
      cases bytes_eq (n := 4) hb hd b
      rfl
  · next _ _ _ ha _ _ _ hb =>
      obtain ⟨rfl,rfl,h⟩ := eq
      cases bytes_eq (n := 4) ha hb h
      rfl

theorem frame_eq (x y : Call) : x.frame = y.frame ↔ x.address = y.address := by
  constructor
  · intro h
    rw [← projected,← projected y,h]
  · intro h
    rw [address_injective h]

end
end Fastpq.Security.FrameBinding
