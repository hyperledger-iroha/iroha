# SM2 verification ownership

Compact SM2 keys contain the exact UTF-8 distinguishing identifier and canonical
uncompressed SEC1 point. The SEC1 decoder checks that each coordinate is
in the base field and that the point satisfies the curve equation.
`verification::BorrowedKey` keeps the parsed point inline and borrows the
original envelope. Its fixed 65-byte suffix locates the validated identifier. It computes ZA
from the canonical coordinate bytes when verifying a signature. Operations
that only validate or store the compact key skip this hash. Compact verification,
including typed signatures and admission, never copies the identifier into an
owned verifying key or consults the generic decoded-key cache.

Explicit `Sm2PublicKey` values retain their owned identifier. Both representations
check that r and s are canonical nonzero scalars and that r+s is nonzero
modulo the group order before computing ZA. Both then hash ZA with the message,
compute the joint point multiplication, and compare r to the sum of the digest
and the resulting affine x coordinate modulo the group order.
Signing and public key/signature wire encodings are unchanged. OpenSSL selection
for SM3/SM4 does not change this SM2 relation.

For the exact identifier `1234567812345678`, the implementation shares the
unfinalized SM3 state after ENTL, the identifier and the four curve constants.
This 146-byte prefix contains two full SM3 blocks. Each calculation appends
the current key's coordinates to a local copy and finalizes its own ZA.
Other identifiers use their exact UTF-8 bytes. The prefix occupies one fixed
process-wide slot independent of the number of keys or identifiers.

The bounded parser reports fixed internal reasons. Public ParseError adapters
still allocate their original diagnostic String. Neither those errors nor an
explicit owned identifier are advertised as funded State-pool allocations.
Borrowed verification does not itself establish complete State-reader custody.

Required controls cover empty, Unicode and maximum-length identities; exact
canonical bytes; malformed-key diagnostic precedence; positive shared vectors;
unsupported alternate-curve rejection; nonzero scalars whose sum is zero; all
message/hash mutations; and zero-allocation cold/repeated ordinary, typed and
admission verification. Differential tests use the pinned native primitive only
as a test oracle; there is one production verification relation.

The combined verification point must be finite because the B6/B7 relation
uses its affine x coordinate. Iroha and the pinned `sm2` 0.14.0 verifier both
reject the identity before extracting x. The regression exercises the identity
through owned, borrowed, ordinary and admission verification.

The finite-point requirement follows from the affine-coordinate operation in
[the published SM2 algorithm, B6/B7](https://datatracker.ietf.org/doc/html/draft-shen-sm2-ecdsa-02#section-5.3.1).
The draft does not spell out a separate infinity check; this is the domain of
that operation. [OpenSSL 3.6 SM2 verification](https://github.com/openssl/openssl/blob/openssl-3.6.0/crypto/sm2/sm2_sign.c#L367)
rejects failed affine-coordinate extraction before comparing r. Pinned
primitive mutation-agreement tests cover their named inputs only and do not
make the dependency a correctness oracle for all inputs.
