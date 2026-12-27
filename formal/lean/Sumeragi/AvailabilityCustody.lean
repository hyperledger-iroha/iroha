import Sumeragi.AvailabilityLiveness
import Sumeragi.AvailabilityExample

/-! The original-author and storage issuance paths of §12.8. Pool and backing
identities are abstract tokens. An encoder returning rows means the original funded
codeword was admitted. Its byte packing and padding have an explicit interface.
Storage reads supply untrusted values and admitted original owners; the requested
source is supplied separately by the authenticated height schedule. -/

namespace Sumeragi.Availability.Custody

structure Backing (α : Type) where
  value : α
  owner : Nat
  pool : Nat

structure Artifact where
  header : Header
  frame : Backing Frame
  payload : Backing Bytes

/-- A successful compact encoding of the supplied bytes. On failure no codeword
exists. The API exposes the data packing, padding and row sizes of a successful
encode; equivalence of the native GF kernels to the canonical encoder is external. -/
structure Encoder where
  encode : Shape → Bytes → Option WordRows
  systematic : ∀ {g bs rows}, encode g bs = some rows → bs = (dataBytes g rows).take bs.length
  padding : ∀ {g bs rows}, encode g bs = some rows → ∀ b ∈ (dataBytes g rows).drop bs.length, b = 0
  lengths : ∀ {g bs rows}, encode g bs = some rows → ∀ s < g.stripes, ∀ i < g.width,
    (rows s i).length = g.rowLen s

/-- Complete signed manifest, both retained owners in the selected pool, and the
actual payload length/hash. Shares the original header, frame and body on success. -/
structure Checks (p : Primitives) (src : Source) (pool : Nat) (a : Artifact) (g : Shape) : Prop where
  verified : Verified p src a.frame.value a.header g
  framePool : a.frame.pool = pool
  bodyPool : a.payload.pool = pool
  lengthEq : a.payload.value.length = a.header.payloadLen
  hashEq : p.payloadHash a.payload.value = a.header.payloadHash

/-- Restore re-encodes the supplied complete payload and compares every row,
including parity, to its independently authenticated manifest. -/
noncomputable def restore (enc : Encoder) (p : Primitives) (src : Source) (pool : Nat)
    (stored : Artifact) (g : Shape) : Option Artifact := by
  classical
  exact match enc.encode g stored.payload.value with
  | none => none
  | some rows =>
    if Checks p src pool stored g ∧ ∀ s < g.stripes, ∀ i < g.width,
        RowMatches p stored.frame.value g s i (rows s i) then some stored else none

private theorem restored {enc p src pool stored g out}
    (ok : restore enc p src pool stored g = some out) :
    out = stored ∧ Checks p src pool out g ∧
    ∃ rows, enc.encode g out.payload.value = some rows ∧
      ∀ s < g.stripes, ∀ i < g.width, RowMatches p out.frame.value g s i (rows s i) := by
  classical
  unfold restore at ok
  split at ok
  · contradiction
  next rows encoded =>
    split at ok
    next pass => cases ok; exact ⟨rfl, pass.1, rows, encoded, pass.2⟩
    next => contradiction

/-- A bad source/table, wrong funding or payload digest, or one mismatching
regenerated row makes issuance impossible, even for a readable local file. -/
theorem rejectedStorage {enc p src pool stored g}
    (rejected : ¬ Checks p src pool stored g ∨
      ∀ rows, enc.encode g stored.payload.value = some rows →
        ∃ s < g.stripes, ∃ i < g.width, ¬ RowMatches p stored.frame.value g s i (rows s i)) :
    restore enc p src pool stored g = none := by
  cases attempt : restore enc p src pool stored g with
  | none => rfl
  | some out =>
    obtain ⟨rfl, checks, rows, encoded, allRows⟩ := restored attempt
    rcases rejected with bad | mismatch
    · exact False.elim (bad checks)
    · obtain ⟨s, hs, i, hi, wrong⟩ := mismatch rows encoded
      exact False.elim (wrong (allRows s hs i hi))

/-- Restoration moves the same original backing owners into the successful result. -/
theorem restoredOwners {enc p src pool stored g out}
    (ok : restore enc p src pool stored g = some out) : out = stored :=
  (restored ok).1

/-- Even when all signatures verify, one corrupt re-encoded parity or data row
prevents restoration of the stored payload. -/
theorem corruptStoredRow {enc p src pool stored g rows s i}
    (encoded : enc.encode g stored.payload.value = some rows)
    (stripe : s < g.stripes) (col : i < g.width)
    (bad : ¬ RowMatches p stored.frame.value g s i (rows s i)) :
    restore enc p src pool stored g = none := by
  apply rejectedStorage (Or.inr ?_)
  intro other same
  cases Option.some.inj (same.symm.trans encoded)
  exact ⟨s, stripe, i, col, bad⟩

/-- A completed signature is appended in source order. A refusal leaves the
previous prefix untouched. Position zero is the manifest; the rest are rows. -/
def signStep (total : Nat) (done : List Nat) (attempt : Option Nat) : List Nat :=
  match attempt with
  | none => done
  | some sig => if done.length < total then done ++ [sig] else done

theorem signaturesRetained (total : Nat) (prior : List Nat) (retry : List (Option Nat)) :
    prior <+: retry.foldl (signStep total) prior := by
  induction retry generalizing prior with
  | nil => simp
  | cons attempt rest ih =>
    apply List.IsPrefix.trans (l₂ := signStep total prior attempt) _ (ih _)
    cases attempt with
    | none => simp [signStep]
    | some sig =>
      by_cases room : prior.length < total <;> simp [signStep, room]

/-- Exact original header template and payload allocation retained across encoding,
signing and shared-frame allocation retries. -/
structure Request where
  template : Header
  payload : Backing Bytes
  signer : Nat

private def rowHashes (p : Primitives) (g : Shape) (rows : WordRows) : List Nat :=
  (List.range (g.stripes*g.width)).map fun index =>
    p.rowHash (rows (index/g.width) (index%g.width))

private theorem hashAt {p g rows s i} (hs : s < g.stripes) (hi : i < g.width) :
    (rowHashes p g rows)[s*g.width+i]? = some (p.rowHash (rows s i)) := by
  have endStripe := Nat.mul_le_mul_right g.width (show s+1 ≤ g.stripes by omega)
  rw [Nat.add_mul, Nat.one_mul] at endStripe
  have bound : s*g.width+i < g.stripes*g.width := by omega
  have div : (s*g.width+i)/g.width = s := by
    rw [Nat.mul_comm s g.width, Nat.mul_add_div (by omega), Nat.div_eq_of_lt hi, Nat.add_zero]
  have mod : (s*g.width+i)%g.width = i := by simp [Nat.add_mod, Nat.mod_eq_of_lt hi]
  simp [rowHashes, bound, div, mod]

/-- Table and header produced by the original job. The caller cannot substitute
signed table hashes or payload backing. -/
private def authoredArtifact (p : Primitives) (req : Request) (g : Shape) (rows : WordRows)
    (pool frameOwner : Nat) (sigs : List Nat) : Artifact :=
  let hashes := rowHashes p g rows
  let n := g.stripes*g.width
  let header := {req.template with availabilityDigest := p.contentHash hashes}
  let frame : Frame := ⟨n, (p.suite req.signer).frameLen n, hashes, sigs.headD 0, sigs.drop 1⟩
  ⟨header, ⟨frame, frameOwner, pool⟩, req.payload⟩

/-- Successful author polling. The only variable input during signing is an
attempt result for the next original signature. The independent source packages
the worker's epoch configuration and the finalized header hash. The template's
bounded skipped-leader list comes from Core's request_authoring topology lookup. -/
noncomputable def author (enc : Encoder) (p : Primitives) (src : Source) (pool : Nat)
    (req : Request) (g : Shape) (attempts : List (Option Nat)) (frameOwner : Nat) : Option Artifact := by
  classical
  exact match enc.encode g req.payload.value with
  | none => none
  | some rows =>
    let total := 1+g.stripes*g.width
    let sigs := attempts.foldl (signStep total) []
    let out := authoredArtifact p req g rows pool frameOwner sigs
    if sigs.length = total ∧ src.committee[req.template.proposer]? = some req.signer ∧
        Checks p src pool out g then some out else none

private theorem authored {enc p src pool req g attempts owner out}
    (ok : author enc p src pool req g attempts owner = some out) :
    Checks p src pool out g ∧ out.payload = req.payload ∧
    ∃ rows, enc.encode g out.payload.value = some rows ∧
      ∀ s < g.stripes, ∀ i < g.width, RowMatches p out.frame.value g s i (rows s i) := by
  classical
  unfold author at ok
  split at ok
  · contradiction
  next rows encoded =>
    dsimp only at ok
    split at ok
    next pass =>
      cases ok
      refine ⟨pass.2.2, rfl, rows, encoded, ?_⟩
      intro s hs i hi
      exact ⟨enc.lengths encoded s hs i hi, hashAt hs hi⟩
    next => contradiction

/-- Even after any refused or repeated signing attempts, the result shares the
original requested payload owner and bytes. -/
theorem authorRetainsRequest {enc p src pool req g attempts owner out}
    (ok : author enc p src pool req g attempts owner = some out) : out.payload = req.payload :=
  (authored ok).2.1

theorem incompleteSignatures {enc p src pool req g attempts owner}
    (pending : (attempts.foldl (signStep (1+g.stripes*g.width)) []).length ≠ 1+g.stripes*g.width) :
    author enc p src pool req g attempts owner = none := by
  classical
  unfold author
  split
  · rfl
  · dsimp only
    rw [if_neg (fun h => pending h.1)]

/-- Issuance alternatives at the immutable-body boundary. A receiver has a
threshold witness. Authoring and restoration instead process the whole original
payload and codeword. All three precede the external durability barrier. -/
inductive Issued (enc : Encoder) (p : Primitives) (src : Source) (f : Frame) (h : Header)
    (g : Shape) (body : Bytes) : Prop where
  | received {slots} : Delivered p src f h g slots body → Issued enc p src f h g body
  | localBuild {pool req attempts owner a} :
      author enc p src pool req g attempts owner = some a →
      a.frame.value = f → a.header = h → a.payload.value = body → Issued enc p src f h g body
  | storage {pool raw a} : restore enc p src pool raw g = some a →
      a.frame.value = f → a.header = h → a.payload.value = body → Issued enc p src f h g body

private theorem encodedOriginal {enc : Encoder} {p src pool a g rows} (checked : Checks p src pool a g)
    (encoded : enc.encode g a.payload.value = some rows)
    (table : ∀ s < g.stripes, ∀ i < g.width, RowMatches p a.frame.value g s i (rows s i)) :
    Progress.Original p a.frame.value a.header g rows a.payload.value := by
  exact ⟨table, checked.lengthEq ▸ enc.systematic encoded, checked.lengthEq ▸ enc.padding encoded,
    checked.lengthEq, checked.hashEq⟩

/-- A holder that successfully reopens retained custody has the original
encoder output, its authenticated frame and the bytes bound by the header. -/
theorem restoredEncoding {enc p src pool stored g out}
    (ok : restore enc p src pool stored g = some out) :
    Verified p src out.frame.value out.header g ∧
    ∃ rows, enc.encode g out.payload.value = some rows ∧
      Progress.Original p out.frame.value out.header g rows out.payload.value := by
  obtain ⟨_, checks, rows, encoded, table⟩ := restored ok
  exact ⟨checks.verified, rows, encoded, encodedOriginal checks encoded table⟩

/-- Every issuance path binds the same authority, actual bytes, padding and all
ordered signed row commitments. -/
theorem integrity {enc p src f h g body} (done : Issued enc p src f h g body) :
    Verified p src f h g ∧ ∃ rows, Progress.Original p f h g rows body := by
  cases done with
  | received d =>
    obtain ⟨rows, _, allRows, bytes, padding, len, digest⟩ := d.verified
    exact ⟨d.manifest, rows, ⟨fun s hs i hi => (allRows s hs i hi).1, bytes, padding, len, digest⟩⟩
  | localBuild ok hf hh hb =>
    obtain ⟨checks, _, rows, encoded, table⟩ := authored ok
    subst f h body
    exact ⟨checks.verified, rows, encodedOriginal checks encoded table⟩
  | storage ok hf hh hb =>
    obtain ⟨_, checks, rows, encoded, table⟩ := restored ok
    subst f h body
    exact ⟨checks.verified, rows, encodedOriginal checks encoded table⟩

/-- Agreement also applies when one or both observers use an authored or
restored original, even if neither receives any network row in that run. -/
theorem agreement {enc p sx fx hx gx a sy fy hy gy b}
    (left : Issued enc p sx fx hx gx a) (right : Issued enc p sy fy hy gy b)
    (same : sx.blockHash = sy.blockHash)
    (bindHeader : p.headerHash hx = p.headerHash hy → hx = hy)
    (bindPayload : p.payloadHash a = p.payloadHash b → a = b) : a = b := by
  obtain ⟨vx, _, originalX⟩ := integrity left
  obtain ⟨vy, _, originalY⟩ := integrity right
  have headerEq := bindHeader (vx.hashEq.trans (same.trans vy.hashEq.symm))
  exact bindPayload (originalX.hashEq.trans ((congrArg Header.payloadHash headerEq).trans originalY.hashEq.symm))

/-- For an original funded codeword that passes the manifest checks, a successful
restore completes even when this boot has received no rows over the network. -/
theorem restoreComplete {enc p src pool a g rows} (checks : Checks p src pool a g)
    (encoded : enc.encode g a.payload.value = some rows)
    (original : Progress.Original p a.frame.value a.header g rows a.payload.value) :
    restore enc p src pool a g = some a := by
  classical
  simp only [restore, encoded]
  exact if_pos ⟨checks, original.matchesRow⟩

namespace Example
open Sumeragi.AvailabilityExample

/-- One admitted concrete encoder case: a single GF symbol and one redundant
evaluation of the degree-zero polynomial, including its terminal zero byte. -/
private def encoder : Encoder where
  encode shape bytes := if shape = g ∧ bytes = body then some originalRows else none
  systematic := by
    intro shape bytes rows ok
    split at ok
    next pass => obtain ⟨rfl, rfl⟩ := pass; cases ok; rfl
    next => contradiction
  padding := by
    intro shape bytes rows ok
    split at ok
    next pass => obtain ⟨rfl, rfl⟩ := pass; cases ok; exact padding
    next => contradiction
  lengths := by
    intro shape bytes rows ok s hs i hi
    split at ok
    next pass => obtain ⟨rfl, rfl⟩ := pass; cases ok; exact (matchesRow s hs i hi).1
    next => contradiction

private def req : Request := ⟨header, ⟨body, 101, 7⟩, 17⟩

private def stored : Artifact := ⟨header, ⟨frame, 102, 7⟩, req.payload⟩

private theorem checks : Checks p src 7 stored g := ⟨verified, rfl, rfl, rfl, rfl⟩

/-- A concrete signed frame, two original allocation owners, and an original
payload survive a failed manifest-signing turn, a failed row-signing turn,
issuance and a subsequent independent local restoration. -/
theorem authoredAndRestored :
    author encoder p src 7 req g [none, some 23, none, some 24, some 25] 102 = some stored ∧
    restore encoder p src 7 stored g = some stored := by
  have code : encoder.encode g body = some originalRows := by simp [encoder]
  constructor
  · unfold author
    rw [show encoder.encode g req.payload.value = some originalRows from code]
    apply (if_pos ?_).trans (show some (authoredArtifact p req g originalRows 7 102 [23,24,25]) =
      some stored from rfl)
    exact ⟨rfl, rfl, checks⟩
  · exact restoreComplete checks code ⟨matchesRow, systematic, padding, rfl, rfl⟩

end Example

end Sumeragi.Availability.Custody
