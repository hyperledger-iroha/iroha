using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;

namespace Hyperledger.Iroha.Address;

/// <summary>
/// The mandatory Rust owner of account public-key admission (<c>CurveId::admit_public_key</c>,
/// <c>specs/account_id_commitment.md</c> section 6.7). An account ID is parsed in managed code
/// (section 2.3); only a key an ID is built from is admitted here.
/// </summary>
internal static class AccountAddressNative
{
    private const string Library = "connect_norito_bridge";
    private const int AccountAddressErrorStatus = -200;
    private static readonly Lazy<bool> Available = new(DetectAvailability);
    internal static bool IsAvailable => Available.Value;
    private static bool Uses32BitUnsignedLong => OperatingSystem.IsWindows() || IntPtr.Size == 4;

    private static bool DetectAvailability()
    {
        IntPtr handle = IntPtr.Zero;
        try
        {
            return NativeLibrary.TryLoad(Library, typeof(AccountAddressNative).Assembly, null, out handle)
                && NativeLibrary.TryGetExport(handle, "connect_norito_bridge_abi_version", out _)
                && NativeLibrary.TryGetExport(handle, "connect_norito_account_public_key_admit_v1", out _)
                && NativeLibrary.TryGetExport(handle, "connect_norito_free", out _)
                && BridgeAbiVersion() == 34;
        }
        catch (Exception error) when (error is DllNotFoundException or EntryPointNotFoundException or BadImageFormatException)
        {
            return false;
        }
        finally { if (handle != IntPtr.Zero) NativeLibrary.Free(handle); }
    }

    /// <summary>
    /// Admits <paramref name="publicKey"/>, the algorithm's canonical key bytes, as a key of
    /// <paramref name="curve"/>: the curve is assigned and implemented and the bytes are a
    /// canonical key of its algorithm.
    /// </summary>
    /// <exception cref="AccountAddressException">The key is not admitted, or the bridge is unavailable.</exception>
    internal static void AdmitPublicKey(CurveId curve, ReadOnlySpan<byte> publicKey)
    {
        if (!IsAvailable) throw Unavailable();
        var key = publicKey.ToArray();
        IntPtr error = IntPtr.Zero;
        try
        {
            int status;
            ulong errorLength;
            // C unsigned long is 32 bits on Windows (including x64) and on
            // 32-bit Unix; it is 64 bits on 64-bit Darwin/Linux.
            if (Uses32BitUnsignedLong)
            {
                status = Admit32((byte)curve, key, checked((uint)key.Length), out error, out var e);
                errorLength = e;
            }
            else
            {
                status = Admit64((byte)curve, key, checked((ulong)key.Length), out error, out errorLength);
            }
            if (status == 0)
            {
                if (error != IntPtr.Zero || errorLength != 0) throw Unavailable();
                return;
            }
            if (status != AccountAddressErrorStatus
                || error == IntPtr.Zero || errorLength == 0 || errorLength > 65_536) throw Unavailable();
            using var decoded = JsonDocument.Parse(Copy(error, checked((int)errorLength)));
            var code = decoded.RootElement.GetProperty("code").GetString();
            var message = decoded.RootElement.GetProperty("message").GetString() ?? "Invalid account public key.";
            throw new AccountAddressException(MapCode(code), message);
        }
        catch (Exception failure) when (failure is DllNotFoundException or EntryPointNotFoundException
            or BadImageFormatException or JsonException or DecoderFallbackException or OverflowException
            or InvalidOperationException or KeyNotFoundException)
        {
            throw Unavailable(failure);
        }
        finally
        {
            if (error != IntPtr.Zero) Free(error);
        }
    }

    private static byte[] Copy(IntPtr pointer, int length)
    {
        var bytes = new byte[length]; Marshal.Copy(pointer, bytes, 0, length); return bytes;
    }

    private static AccountAddressException Unavailable(Exception? inner = null) => new(
        AccountAddressErrorCode.NativeBridgeUnavailable,
        "Account keys require the ABI-34 Rust key admission export of connect_norito_bridge.", inner);

    private static AccountAddressErrorCode MapCode(string? code) => code switch
    {
        "ERR_INVALID_PUBLIC_KEY" => AccountAddressErrorCode.InvalidPublicKey,
        "ERR_UNKNOWN_CURVE" => AccountAddressErrorCode.UnknownCurve,
        "ERR_UNSUPPORTED_ALGORITHM" => AccountAddressErrorCode.UnknownCurve,
        "ERR_UNSUPPORTED_IMPLEMENTATION" => AccountAddressErrorCode.UnknownCurve,
        "ERR_DECODE_RESOURCE_LIMIT" => AccountAddressErrorCode.DecodeResourceLimit,
        _ => throw Unavailable(),
    };

    [DllImport(Library, EntryPoint = "connect_norito_bridge_abi_version", CallingConvention = CallingConvention.Cdecl)]
    private static extern uint BridgeAbiVersion();
    [DllImport(Library, EntryPoint = "connect_norito_free", CallingConvention = CallingConvention.Cdecl)]
    private static extern void Free(IntPtr pointer);
    [DllImport(Library, EntryPoint = "connect_norito_account_public_key_admit_v1", CallingConvention = CallingConvention.Cdecl)]
    private static extern int Admit32(byte curveId, byte[] key, uint keyLength, out IntPtr error, out uint errorLength);
    [DllImport(Library, EntryPoint = "connect_norito_account_public_key_admit_v1", CallingConvention = CallingConvention.Cdecl)]
    private static extern int Admit64(byte curveId, byte[] key, ulong keyLength, out IntPtr error, out ulong errorLength);
}
