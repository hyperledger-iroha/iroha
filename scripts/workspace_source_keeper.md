# Canonical source publication lifetime

`compute_workspace_source_manifest.retained_workspace_source(root, digest)`
retains the canonical census while a publishing parent invokes its native child.
The aggregate still belongs to the existing workspace source owner: this API
does not introduce a file containing that digest, a second census, or a claim
about Cargo's consumed dependencies and generated inputs.

The context captures every selected regular file, symlink and parent original.
Canonical hashing reads duplicate retained file descriptors and original link
targets. Source inputs require single links; Cargo's separately admitted
`RetainedBuildInput` hard-link policy does not apply to source. The caller checks
`owner.revalidate()` before invoking publication and after receiving its durable
seal acknowledgement, before accepting the manifest anchor. Context exit also
checks custody. A failed observation permanently refuses that keeper.

Native Windows requires local fixed NTFS and native Python. Full volume/file
identity, native metadata and owner/group/DACL bytes are retained. Regular-file
handles exclude writers and deletion. Permanent subtree and parent notifications
also refuse transient namespace/security changes, including a root-only ACL
change restored before the next check. An unrelated sibling mutation can
conservatively refuse the parent latch, so source needs a dedicated parent and
all generated output outside the watched tree. This code observes existing
security descriptors; canonical publication permissions remain owned by
`iroha_fs`.

Windows uses extended local paths for I/O and keeps the original checkout
paths as lookup keys. When the mutable manifest reader already knows the
member list, it passes that list as `prepare_directories`. The keeper opens
each directory from the root down before starting both watches. This lets
NTFS deliver pending last-write notifications from checkout. Capture and
revalidation use those same handles. Neither watch is reset. The release
publication context starts both watches before it asks Git for the census.

Only an actual supported symbolic-link reparse payload is decoded. Its target
uses CPython's `os.readlink` spelling. A materialized Git symlink remains a
regular file for physical custody. The native preflight requires the real
Swift output link. Junctions, unknown tags and unavailable WSL or remote
link payloads remain refused. The [Windows checks](../docs/validation/windows_native.md)
exercise real file and directory symlinks.

`pytests/scripts/workspace_source_keeper_test.py` uses unrelated temporary source
trees. It covers canonical aggregate equality, original-reader use, wrong
anchors, hard-link refusal, mutation/restore, original link targets, indirect
ancestry, native child writer exclusion and native root-security latching.
`release_entry_owner.prepare_sumeragi_programs` and the Linux observer
delivery code retain the workspace through this API. [WI11](../specs/windows_intel_completion_goals.md#wi11-release-prebuilt-native-host)
still requires the independently authenticated publisher and all four shipping
programs on the same source candidate.
