# Public Taira adoption fixtures

The public endpoint `https://taira.sora.org/v1/bridge/finality/{height}`
served these decisions on 16 December 2026. The signed proposal and execution
fields are copied byte for byte, and the original BLS aggregate is framed in the
current certificate container. Height 1 has no aggregate and is unchanged.

Heights 1, 2 and 3 test continuity, exact original signed policy and
failure atomicity. Height 31 tests reconstruction of a lane expansion.
It cannot extend height 3. These samples carry no execution votes and
cannot authorize a Stock payment or a restored World snapshot.
