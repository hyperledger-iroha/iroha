## Browser wallet pairing on Minamoto

The Iroha Connect browser widget registers an off-chain session, opens a WebSocket,
and inspects the account approved by the wallet. It deletes its session using a
management token. The browser and the native wallet must reach the same Torii
process for the lifetime of the session.

Use `minamoto-connect-http.conf` in the Nginx `http` context and
`minamoto-connect-server.conf` in the TLS virtual host for `minamoto.sora.org`.
Define the `minamoto_connect_torii` upstream with the deployment's existing
Connect-enabled Torii peer. Keep it pinned to one instance. The HTTP include
lists the exact website origins that may use these routes.

When integrating with an existing virtual host, merge any existing Connect or
account-inspection locations and place the new locations ahead of overlapping
regular expressions. Apply catch-all method restrictions in the fallback location
so the virtual host permits the pairing methods. Preserve the virtual host's
existing TLS, security headers and admission limits on the new locations.

Run `python3 scripts/tests/minamoto_connect_edge_test.py -v` with Nginx on the
path to exercise the includes against a local Torii stub. Validate the deployed
configuration with `nginx -t` before a graceful reload. From an allowed website,
verify session creation, wallet approval, account inspection and disconnect.
