# CBSI mint clock fixture

`cbsi_mint_request.ko` is an exact byte copy of
`cbsi-cbdc-core/contracts/mint_request.ko` supplied on 2026-11-04. SHA-256:
`1d92cbb5290061d885ed16a1a94692f8b558534648109f032722334297d116e9`.
The test checks that digest before compiling. It keeps all source guards,
permissions, state fields, exact asset and aliases, exclusive expiry, and
creation/finalization emissions. No source rewriting is performed.

The tests compile and execute this artifact with the native compiler and IVM,
admitted local contract fixtures, canonical typed arguments, real host state
and mint effects, and transactional rollback. They exercise old/future logical
transaction clocks, the exclusive header deadline, missing context, duplicate
finalization, failed mint authority, complete event values and absence of
terminal emissions on failure. The surrounding fixture uses admitted caller
contracts to exercise native nested-call authority and inherited clocks.

This is local behavioral evidence. Its diagnostic events are not certified
transaction outputs and do not establish installed network settlement or
release qualification. Production header ownership is separately tested through
Core StateBlock/StateTransaction and signed Executor contract execution.
