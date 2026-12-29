# IVM host Kotodama fixtures

These `.ko` programs exercise the Iroha core IVM host. They preserve the exact
bytes of the source strings formerly embedded in `smartcontracts/ivm/host.rs`.
Identical programs share a digest-qualified filename so repeated host tests
reference one canonical fixture instead of carrying duplicate inline source.
