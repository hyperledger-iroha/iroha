namespace Hyperledger.Iroha.Address;

/// <summary>The class an account ID header names (<c>specs/account_id_commitment.md</c> section 2.2).</summary>
public enum AddressClass : byte
{
    SingleKey = 0,
    MultiSig = 1,
    Protocol = 2,
}
