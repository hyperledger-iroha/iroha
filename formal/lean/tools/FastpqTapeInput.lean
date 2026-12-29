import FastpqFundedAuthority

/-! Typed Rust fixture inputs shared by chronological and journal replay. -/
namespace Fastpq.Security.TapeInput
open FundedTape
open FundedKey (Port)

def bytes (n : Nat) (s : String) : Option (Vector UInt8 n) := do
  let b ← PaymentDigest.parse s.toList
  guard (b.length = n)
  return TransferWire.fixed n b

private def port (token account definition scope : String) : Option Port := do
  let i ← bytes 32 token
  let d ← bytes 16 definition
  if account = "-" then
    match scope with
    | "supply" => return .supply ⟨d,i⟩
    | "lifecycle" => return .lifecycle ⟨d,i⟩
    | _ => none
  else
    let a ← bytes 50 account
    if scope = "-" then return .balance i ⟨a,d,none⟩
    let n ← scope.toNat?
    guard (n < 2^64)
    return .balance i ⟨a,d,some n.toUInt64⟩

private def quantity (m s : String) : Option Quantity := do
  let n ← m.toNat?
  let k ← s.toNat?
  guard (n < 2^511)
  if h : k < 29 then return ⟨n,⟨k,h⟩⟩ else none

private def values (xs : List String) : Option Values := do
  let [m,s,a,b,c,d,f,g,h,j] := xs | none
  return ⟨← quantity m s,← quantity a b,← quantity c d,← quantity f g,← quantity h j⟩

private def read (line : String) : Option Effect := do
  let ord::op::auth::purpose::i::a::d::s::j::b::f::r::xs := line.splitOn "\t" | none
  let n ← ord.toNat?
  guard (n < 2^32)
  let x ← port i a d s
  let y ← port j b f r
  let k ← match op,x,y with
    | "transfer",.balance u l,.balance v z => do pure (Op.transfer u l v z (← values xs))
    | "mint",.balance u l,.supply _ => do pure (Op.mint u l (← values xs))
    | "burn",.balance u l,.supply _ => do pure (Op.burn u l (← values xs))
    | "retire",.supply asset,.lifecycle _ => do
      guard (xs = List.replicate 10 "-")
      pure (Op.retire asset)
    | _,_,_ => none
  guard (k.ports = (x,y))
  return ⟨n.toUInt32,← bytes 32 auth,← bytes 32 purpose,k⟩

def parse (lines : List String) : Option Tape := do
  let t ← lines.mapM read
  if t.all FundedBinding.valid then some t else none

theorem valid {lines t} (pass : parse lines = some t) :
    ∀ e ∈ t, FundedBinding.valid e = true := by
  obtain ⟨_,_,test⟩ := Option.bind_eq_some_iff.mp pass
  split at test
  · cases test
    exact List.all_eq_true.mp (by assumption)
  · contradiction

def load : IO Tape := do
  let some file ← IO.getEnv "FASTPQ_TAPE_INPUT" | throw (IO.userError "missing tape")
  let lines := (← IO.FS.readFile file).trimAscii.toString.splitOn "\n"
  let some t := parse lines | throw (IO.userError "invalid tape or source quantities")
  return t

def source (line : String) : Option (SourceAdmission.Source × SourceAdmission.Entry) := do
  let [network,height,entry,tag,lane,token,space] := line.splitOn "\t" | none
  let h ← height.toNat?
  let ds ← space.toNat?
  guard (h < 2^64 ∧ ds < 2^64)
  let k : SourceAdmission.Kind ← match tag with
    | "0" => some .executionCall
    | "1" => some .protocolPurpose
    | _ => none
  let r : SourceAdmission.Route ← if lane = "-" then do
      guard (token = "-")
      pure none
    else do
      let n ← lane.toNat?
      guard (n < 2^32)
      pure (some (n.toUInt32,← bytes 32 token))
  return (⟨← bytes 32 network,h.toUInt64⟩,⟨← bytes 32 entry,k,r,ds.toUInt64⟩)

def readContext : IO (SourceAdmission.Source × SourceAdmission.Entry) := do
  let some file ← IO.getEnv "FASTPQ_JOURNAL_CONTEXT" | throw (IO.userError "missing context")
  let some c := source (← IO.FS.readFile file).trimAscii.toString
    | throw (IO.userError "malformed context")
  return c

end Fastpq.Security.TapeInput
