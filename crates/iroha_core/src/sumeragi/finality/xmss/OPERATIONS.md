# Taira XMSS validator enrollment

Build Kagami and the validator from the same reviewed tree with
`xmss-finality`. Run the following command **on the validator**, as the
seat's service UID, umask 077. Complete enrollment before the final
genesis signature. Keep standard output strictly public.

```text
kagami xmss enroll --issuer-dir <attempt>/xmss/taira-validator-N/xmss-issuer-v1 --validator-public-key ML_DSA_PUBLIC_KEY --tree-depth 27 --threads 4
```

The optional `--threads` accepts 1 to 64 workers per seat. The default of
one uses the serial generator. Increase this only when the host has spare
cores across all seats enrolling concurrently. Each worker builds disjoint
subtrees of the same key in memory. Only the enrolling process publishes the
completed key and cache. A failed attempt cannot be resumed.

Use an absolute attempt path and set `sumeragi.xmss_issuer_dir` to that
exact value. The default sibling of Kura is unsuitable for installer resets.
At depth 27, the last height is 67,108,864. Before exhaustion a separately
reviewed successor policy is required. Signatures stop when leaves run out.
Test depth 27 on the target Linux hosts before choosing the release lifetime.
The worker reconstructs upper levels from `public-cache.bin` against the
verified genesis root and refuses a missing or inconsistent cache.
The protected key seed never leaves the validator.

Use `kagami genesis sign --xmss-roster "$public_rows"` with the usual signing
arguments. Supply a compact JSON array of all four enrollment rows. Each
object contains only `validator` followed by `xmss_key_hex`. The signer orders
the credentials by native committee position, inserts `sumeragi_xmss_v1`
once, and verifies that mapping in the signed bytes before publication.
Select the NPoS threshold beacon and omit `sumeragi_pq_beacon`. Independently
compare every local key with signed genesis before starting the validators.

## State and rollback

* The configured `<attempt>/xmss/taira-validator-N/xmss-issuer-v1/` is private
  to one service UID, mode 0700. The files `issuer.lock`, `issuer.seed`,
  `issuer.norito`, `public-cache.bin` and any `retired` tombstone have mode 0600.
  Keep the state and its exclusive lock together across binary upgrades.
  Exclude the entire directory from Kura backups, image copies and rollback.
* Archive files below `storage/xmss-public-v1/` and signed shares below
  `storage/xmss-shares-v1/` are public data under private storage permissions.
  Preserve them for historical queries and restarting collectors. Never copy
  signing state into either directory. The HTTP service only reads proofs.
* Stop the service and fence the prior machine before any recovery. Any disk
  clone, possible rollback, missing signing record or lost reservation means
  the affected credential must stop signing. The launcher must propagate
  `--arm-storage-restored` to the daemon's Sumeragi storage-restored path.
  It permanently retires any issuer in that seat before native recovery.
  Do not remove a tombstone, recreate the directory or enroll a replacement
  under the original signed registration.
* Local locks and fsync protect against ordinary concurrent starts and
  interrupted writes. A whole-disk snapshot can roll back every local marker.
  Independent fencing and storage continuity outside the restored image are
  necessary. Without them a copied disk cannot safely resume issuance.
  Do not commission a seat until that boundary is enforced and tested.
