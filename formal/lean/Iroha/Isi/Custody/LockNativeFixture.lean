import Iroha.Isi.Asset.NumericApply

/-! A one-unit, unenrolled payment fixture with no fees or reserve obligations. The ordinary
transaction has an exclusively available occurrence slot. Only unused tables are inherited. -/
namespace Iroha.Isi.Custody.NumericFixture

def numeric (n : Asset.Numeric.State) (now : UInt64) (vpn : List (AssetDefId × AccountId)) :
    Asset.Numeric.State := Id.run do
  let quota : Asset.Transcript.Usage := ⟨2,2,2,100,100,100⟩
  let pool : Asset.Transcript.Pool := ⟨[⟨1,1,none,{},false⟩],quota,quota,quota,2⟩
  let transcript := {n.transcript with
    codec := ⟨fun _ => 2,fun _ _ => 3,fun _ => some 16,fun _ _ => some 16⟩
    call := some 1
    original := none
    lane := none
    fragments := 0
    committed := fun _ => []
    pending := []
    quota := {n.transcript.quota with failed := false, pools := fun _ => some pool}}
  return {n with
    uid := {n.uid with bindings := fun _ => .absent, policies := fun _ => .absent, enrollments := fun _ => .absent, escrows := []}
    routing := {selectorHash := fun _ => 0, deriveSpace := fun _ => none, canonicalName := some}
    issuerUsage := {n.issuerUsage with policy := fun _ => none}
    retail := {n.retail with nowMs := now, rows := fun _ => .absent}
    privacy := fun _ => ⟨.transparent,none⟩
    callHash := some 1
    transcript
    maintenance := {n.maintenance with
      controls := {n.maintenance.controls with raw := fun _ => .ok none}
      now := now.toNat
      wallets := fun _ => .ok none
      transcripts := []
      reserve := fun _ _ => .ok none}
    custody := {n.custody with
      bonds := fun _ => none
      games := fun _ => none
      vaults := fun _ => false
      amx := none
      vpn := vpn
      escrows := []
      sccpRoutes := []
      fxAccounts := .ok []
      soraReserve := .ok none
      kagemushaIndex := fun _ => .ok none
      stake := fun _ => none
      funding := .ok none
      challenges := []}}

def ledger : Ledger := ⟨fun _ => some ⟨none⟩,
  fun k => if k = (⟨⟨2⟩,⟨0⟩,.global⟩ : AssetKey) then some 1 else none,
  fun d => if d = ⟨0⟩ then 1 else 0,fun _ => true⟩

end Iroha.Isi.Custody.NumericFixture
