/-! Millisecond clock of the signed-genesis conformance fixtures. -/
namespace Iroha.Conformance

/-- The tagged fixture genesis has four timestamped transaction batches starting at zero.
Its header follows the last transaction by one millisecond. -/
def populatedGenesisTimeMs : Nat := 4

/-- Every ordinary replay block follows both the populated and the shorter default genesis. -/
def ordinaryTimeMs : UInt64 := 10

end Iroha.Conformance
