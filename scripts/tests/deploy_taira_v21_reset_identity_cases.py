def test_cli_defaults_match_the_audited_operator_contract() -> None:
    argv = [
            "--bundle",
            "/bundle",
            "--binary",
            "/binary",
            "--supervisor",
            "/supervisor",
            "--admission-archive",
            "/candidate.tar.gz",
            "--admission-authority-dir",
            "/authority",
            "--boi-qualified-handoff-root",
            "/qualified-boi",
            "--expected-source-commit",
            "c" * 40,
            "--expected-dpn-validator-release-commit",
            DPN_VALIDATOR_RELEASE_COMMIT,
            "--expected-cargo-lock-sha256",
            "d" * 64,
            "--expected-workspace-source-manifest-sha256",
            "e" * 64,
                "--expected-receipt-id",
                "f" * 64,
                "--expected-artifact-handoff-sha256",
                "9" * 64,
                "--expected-production-reset-manifest-sha256",
                "a" * 64,
            "--trusted-signing-fingerprint",
            "1" * 64,
            "--trusted-boi-qualification-public-key",
            "/qualification.pub",
            "--trusted-boi-qualification-signing-fingerprint",
            "3" * 64,
            "--expected-boi-qualification-host-id",
            "boi-host-v1",
            "--expected-boi-qualification-installation-id",
            "boi-installation-v1",
            "--expected-boi-qualification-controller-digest",
            "4" * 64,
            "--expected-workflow-run-id",
            "101",
            "--expected-workflow-run-attempt",
            "2",
            "--release-manifest-verifier",
            "/sorafs-validate",
            "--trusted-release-manifest-verifier-sha256",
            "2" * 64,
        ]
    args = MODULE.build_parser().parse_args(argv)
    assert args.health_timeout_seconds == 240
    assert args.minimum_free_bytes == 17_179_869_184
    assert args.maximum_fsync_latency_ms == 250
    assert args.supervisor_python == MODULE.DEFAULT_SUPERVISOR_PYTHON
    assert args.boi_qualified_handoff_root == Path("/qualified-boi")
    assert not hasattr(args, "restart_generation")
    assert not hasattr(args, "expected_binary_sha256")
    assert not hasattr(args, "expected_supervisor_sha256")
    assert args.allow_absent_old_child is False
    assert args.allow_framework_python_argv0_rewrite is False
    assert args.apply is False
    missing_boi = list(argv)
    index = missing_boi.index("--boi-qualified-handoff-root")
    del missing_boi[index : index + 2]
    with pytest.raises(SystemExit):
        MODULE.build_parser().parse_args(missing_boi)


def test_release_and_boi_qualification_signers_must_be_distinct() -> None:
    assert MODULE.require_distinct_signing_fingerprints("1" * 64, "2" * 64) == (
        "1" * 64,
        "2" * 64,
    )
    with pytest.raises(MODULE.DeploymentError, match="must be distinct"):
        MODULE.require_distinct_signing_fingerprints("1" * 64, "1" * 64)


@pytest.mark.parametrize("apply", [False, True], ids=("dry-run", "apply"))
def test_deploy_issuance_barrier_precedes_identity_paths_admission_and_state(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    apply: bool,
) -> None:
    calls: list[str] = []

    def forbidden(name: str):
        def call(*_args, **_kwargs):
            calls.append(name)
            raise AssertionError(f"deploy barrier reached forbidden operation: {name}")

        return call

    for name in (
        "require_sealed_external_tool_identity",
        "validate_arguments",
        "verify_deployment_admission",
        "validate_bundle",
        "validate_sources",
        "exclusive_deployment_lock",
        "consume_admission_receipt",
        "apply_reset",
    ):
        monkeypatch.setattr(MODULE, name, forbidden(name))
    monkeypatch.setattr(MODULE.os, "geteuid", forbidden("geteuid"))
    monkeypatch.setenv(MODULE.EXTERNAL_TOOL_UID_ENV, "41")
    monkeypatch.setenv(MODULE.EXTERNAL_TOOL_GID_ENV, "42")
    state = tmp_path / "deployment-state"
    state.write_bytes(b"unchanged\n")

    with pytest.raises(MODULE.DeploymentError) as error:
        MODULE.execute(argparse.Namespace(apply=apply), ops=object())

    assert MODULE.DEPLOY_AUTHENTICATED_RUN_NONCE_CONTRACT in str(error.value)
    assert MODULE.COMPLETE_SOURCE_IDENTITY_ATTESTATION_CONTRACT in str(error.value)
    assert calls == []
    assert state.read_bytes() == b"unchanged\n"


@pytest.mark.parametrize(
    ("raw_uid", "raw_gid", "message"),
    [
        (None, "41", "incomplete"),
        ("41", None, "incomplete"),
        ("0", "41", "positive canonical"),
        ("41", "0", "positive canonical"),
        ("041", "42", "positive canonical"),
        ("+41", "42", "noncanonical"),
        ("41 ", "42", "noncanonical"),
        ("４１", "42", "noncanonical"),
    ],
)
def test_sealed_external_tool_identity_rejects_malformed_ids(
    monkeypatch: pytest.MonkeyPatch,
    raw_uid: str | None,
    raw_gid: str | None,
    message: str,
) -> None:
    monkeypatch.setattr(MODULE.os, "geteuid", lambda: 0)
    monkeypatch.setattr(MODULE.os, "getegid", lambda: 0)
    for name, value in (
        (MODULE.EXTERNAL_TOOL_UID_ENV, raw_uid),
        (MODULE.EXTERNAL_TOOL_GID_ENV, raw_gid),
    ):
        if value is None:
            monkeypatch.delenv(name, raising=False)
        else:
            monkeypatch.setenv(name, value)

    with pytest.raises(MODULE.DeploymentError, match=message):
        MODULE.require_sealed_external_tool_identity()


def test_sealed_external_tool_identity_is_exact_for_root_and_non_root(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv(MODULE.EXTERNAL_TOOL_UID_ENV, "41")
    monkeypatch.setenv(MODULE.EXTERNAL_TOOL_GID_ENV, "42")
    monkeypatch.setattr(MODULE.os, "geteuid", lambda: 0)
    monkeypatch.setattr(MODULE.os, "getegid", lambda: 0)
    assert MODULE.require_sealed_external_tool_identity() == (41, 42)

    monkeypatch.setattr(MODULE.os, "geteuid", lambda: 41)
    monkeypatch.setattr(MODULE.os, "getegid", lambda: 42)
    assert MODULE.require_sealed_external_tool_identity() is None

    monkeypatch.setenv(MODULE.EXTERNAL_TOOL_UID_ENV, "43")
    with pytest.raises(MODULE.DeploymentError, match="differs from the current identity"):
        MODULE.require_sealed_external_tool_identity()
