"""Tests for scripts/render_taira_edge_nginx_conf.py."""

from __future__ import annotations

import importlib.util
import re
import sys
from pathlib import Path


MODULE_PATH = Path(__file__).resolve().parents[1] / "render_taira_edge_nginx_conf.py"
SPEC = importlib.util.spec_from_file_location("render_taira_edge_nginx_conf", MODULE_PATH)
MODULE = importlib.util.module_from_spec(SPEC)
assert SPEC and SPEC.loader  # pragma: no cover
sys.modules[SPEC.name] = MODULE
SPEC.loader.exec_module(MODULE)
REPO_ROOT = MODULE_PATH.parents[1]
EXAMPLE_ROSTER_PATH = REPO_ROOT / "configs/soranexus/taira/validator_roster.example.toml"
CHECKED_IN_EXAMPLE_PATH = REPO_ROOT / "configs/soranexus/taira/taira-explorer.nginx.conf"
TAIRA_CONFIG_PATH = REPO_ROOT / "configs/soranexus/taira/config.toml"


def _location_block(server: str, marker: str) -> str:
    start = server.index(marker)
    rest = server[start:]
    next_location = rest.find("\n  location ", len(marker))
    if next_location == -1:
        return rest
    return rest[:next_location]


def _assert_torii_websockets(server: str, upstream: str, *, trusted_edge: bool = False) -> None:
    # All six WebSocket transports in iroha_torii_shared::route_catalog.
    paths = (
        "/v1/connect/ws",
        "/v1/events/ws",
        "/v1/blocks/stream",
        "/v1/sorafs/orderbook/events/ws",
        "/v1/sorafs/reputation/events/ws",
        "/v1/sorafs/reserve/events/ws",
    )
    assert server.count("proxy_set_header Upgrade $http_upgrade;") == len(paths)
    for path in paths:
        marker = f"  location = {path} {{"
        assert server.count(marker) == 1
        block = _location_block(server, marker)
        assert f"proxy_pass http://{upstream};" in block
        assert "proxy_http_version 1.1;" in block
        assert "proxy_set_header Upgrade $http_upgrade;" in block
        assert 'proxy_set_header Connection "upgrade";' in block
        assert "proxy_set_header Host $host;" in block
        source = "$http_x_forwarded_for" if trusted_edge else "$remote_addr"
        assert f"proxy_set_header X-Forwarded-For {source};" in block
        assert "proxy_pass_request_headers off;" not in block
        assert "rewrite " not in block and "proxy_next_upstream" not in block


def _write_roster(
    path: Path,
    *,
    torii_address: str = "0.0.0.0:18080",
    include_edge_upstreams: bool = True,
    include_soracloud_alias_route: bool = False,
    validator_count: int = 4,
) -> None:
    parts = [f'torii_address = "{torii_address}"', ""]
    if include_soracloud_alias_route:
        parts.extend(
            [
                "[[soracloud_alias_routes]]",
                'alias = "solswap-indexer.sora"',
                'edge_upstream = "127.0.0.1:8788"',
                "",
            ]
        )
    for index in range(1, validator_count + 1):
        parts.extend(
            [
                "[[validators]]",
                f'slug = "taira-validator-{index}"',
                f'public_key = "peer-{index}-public"',
                f'pop_hex = "peer-{index}-pop"',
                f'public_address = "taira-validator-{index}.sora.org:1337"',
                f'torii_public_address = "https://taira-validator-{index}.sora.org"',
            ]
        )
        if include_edge_upstreams:
            parts.append(f'edge_torii_upstream = "127.0.0.1:{18079 + index}"')
        parts.append("")
    path.write_text("\n".join(parts), encoding="utf-8")


def test_custom_web_roots_are_single_absolute_nginx_paths() -> None:
    import pytest

    validators = MODULE.load_edge_validators(EXAMPLE_ROSTER_PATH)
    rendered = MODULE.render_edge_nginx_conf(
        validators, explorer_root="/srv/taira/explorer", certbot_root="/srv/acme"
    )
    assert "root /srv/taira/explorer;" in rendered
    assert "root /srv/acme;" in rendered
    for field in ("explorer_root", "certbot_root"):
        for path in ("relative/path", "/srv/../tmp", "/srv/html; include /tmp/foo", "/srv//web"):
            with pytest.raises(ValueError, match="canonical absolute nginx path"):
                MODULE.render_edge_nginx_conf(validators, **{field: path})


def test_taira_mlkem_opt_in_keeps_other_routes_unchanged(tmp_path: Path) -> None:
    path = tmp_path / "validator_roster.toml"
    _write_roster(path)
    validators = MODULE.load_edge_validators(path)
    original = MODULE.render_edge_nginx_conf(validators)
    prefix = "/v1/connect/ml-kem-768/v1/"
    assert prefix not in original
    updated = MODULE.render_edge_nginx_conf(validators, taira_mlkem_loopback_port=18971)
    snippet = "\n".join(MODULE.render_taira_mlkem_locations(18971)) + "\n"
    assert updated.count(snippet) == 1
    assert updated.replace(snippet, "") == original
    assert updated.index("server_name taira.sora.org;") < updated.index(snippet)
    for path in (f"= {prefix}ws", f"^~ {prefix}"):
        route = _location_block(updated, f"  location {path} {{")
        assert "proxy_pass http://127.0.0.1:18971;" in route
        assert "proxy_next_upstream off;" in route
        assert "proxy_request_buffering off;" in route
        assert "access_log off;" in route
        assert "proxy_set_header X-Real-IP $remote_addr;" in route
        assert "proxy_set_header X-Real-IP $http_x_real_ip;" not in route
        assert ("proxy_set_header Upgrade $http_upgrade;" in route) == path.endswith("ws")


def test_taira_mlkem_refuses_untrusted_destinations(tmp_path: Path) -> None:
    path = tmp_path / "validator_roster.toml"
    _write_roster(path)
    validators = MODULE.load_edge_validators(path)
    for port in (0, 80, 443, 65536, 18080, 18083, True, "18085;"):
        try:
            MODULE.render_edge_nginx_conf(validators, taira_mlkem_loopback_port=port)
        except ValueError as error:
            assert "Taira ML-KEM" in str(error)
        else:
            raise AssertionError("expected rejection of conflicting or malformed port")
    try:
        MODULE.render_edge_nginx_conf(
            validators, public_host="other.example", taira_mlkem_loopback_port=18971,
        )
    except ValueError as error:
        assert "exact Taira public hostname" in str(error)
    else:
        raise AssertionError("expected rejection of non-Taira hostname")


def test_load_edge_validators_uses_explicit_edge_upstreams(tmp_path: Path) -> None:
    roster_path = tmp_path / "validator_roster.toml"
    _write_roster(roster_path)

    validators = MODULE.load_edge_validators(roster_path)

    assert [validator.upstream_address for validator in validators] == [
        "127.0.0.1:18080",
        "127.0.0.1:18081",
        "127.0.0.1:18082",
        "127.0.0.1:18083",
    ]
    assert validators[0].validator_host == "taira-validator-1.sora.org"


def test_load_edge_validators_rejects_missing_or_legacy_upstream_fields(
    tmp_path: Path,
) -> None:
    roster_path = tmp_path / "validator_roster.toml"
    _write_roster(roster_path, include_edge_upstreams=False)

    try:
        MODULE.load_edge_validators(roster_path)
    except ValueError as error:
        assert "missing canonical field" in str(error)
    else:  # pragma: no cover
        raise AssertionError("load_edge_validators accepted missing canonical upstreams")

    legacy = roster_path.read_text(encoding="utf-8").replace(
        'torii_public_address = "https://taira-validator-1.sora.org"',
        'torii_public_address = "https://taira-validator-1.sora.org"\n'
        'torii_address = "127.0.0.1:29080"',
        1,
    )
    roster_path.write_text(legacy, encoding="utf-8")
    try:
        MODULE.load_edge_validators(roster_path)
    except ValueError as error:
        assert "unknown first-release field" in str(error)
        assert "`torii_address`" in str(error)
    else:  # pragma: no cover
        raise AssertionError("load_edge_validators accepted legacy validator alias")


def test_roster_requires_exactly_four_validators_and_rejects_unknowns(
    tmp_path: Path,
) -> None:
    roster_path = tmp_path / "validator_roster.toml"
    for count in (3, 5):
        _write_roster(roster_path, validator_count=count)
        try:
            MODULE.load_edge_validators(roster_path)
        except ValueError as error:
            assert "exactly 4 validators" in str(error)
        else:  # pragma: no cover
            raise AssertionError(f"accepted a {count}-validator Taira edge roster")

    _write_roster(roster_path)
    roster_path.write_text(
        'legacy_edge_mode = true\n' + roster_path.read_text(encoding="utf-8"),
        encoding="utf-8",
    )
    try:
        MODULE.load_edge_validators(roster_path)
    except ValueError as error:
        assert "unknown first-release field" in str(error)
        assert "`legacy_edge_mode`" in str(error)
    else:  # pragma: no cover
        raise AssertionError("accepted an unknown top-level roster field")


def test_validator_values_require_exact_canonical_spelling(tmp_path: Path) -> None:
    roster_path = tmp_path / "validator_roster.toml"
    mutations = (
        (
            'slug = "taira-validator-1"',
            'slug = "Taira-Validator-1"',
            "lowercase kebab-case",
        ),
        (
            'slug = "taira-validator-1"',
            'slug = "taira_validator_1"',
            "lowercase kebab-case",
        ),
        (
            'slug = "taira-validator-1"',
            'slug = " taira-validator-1"',
            "surrounding whitespace",
        ),
        (
            'torii_public_address = "https://taira-validator-1.sora.org"',
            'torii_public_address = "HTTPS://taira-validator-1.sora.org"',
            "exact canonical spelling",
        ),
        (
            'torii_public_address = "https://taira-validator-1.sora.org"',
            'torii_public_address = "https://Taira-Validator-1.sora.org"',
            "exact canonical spelling",
        ),
        (
            'torii_public_address = "https://taira-validator-1.sora.org"',
            'torii_public_address = "https://taira-validator-1.sora.org."',
            "trailing dot",
        ),
        (
            'torii_public_address = "https://taira-validator-1.sora.org"',
            'torii_public_address = "https://taira-validator-1.sora.org/"',
            "must not contain credentials",
        ),
        (
            'torii_public_address = "https://taira-validator-1.sora.org"',
            'torii_public_address = "https://taira-validator-1.sora.org:443"',
            "exact canonical spelling",
        ),
        (
            'torii_public_address = "https://taira-validator-1.sora.org"',
            'torii_public_address = "http://taira-validator-1.sora.org"',
            "exact https:// DNS origin",
        ),
        (
            'edge_torii_upstream = "127.0.0.1:18080"',
            'edge_torii_upstream = "0.0.0.0:18080"',
            "wildcard address",
        ),
        (
            'edge_torii_upstream = "127.0.0.1:18080"',
            'edge_torii_upstream = "localhost:18080"',
            "localhost alias",
        ),
        (
            'edge_torii_upstream = "127.0.0.1:18080"',
            'edge_torii_upstream = "127.000.0.1:18080"',
            "IPv4 host must use exact canonical spelling",
        ),
        (
            'edge_torii_upstream = "127.0.0.1:18080"',
            'edge_torii_upstream = "127.0.0.1:018080"',
            "canonical decimal spelling",
        ),
        (
            'edge_torii_upstream = "127.0.0.1:18080"',
            'edge_torii_upstream = "127.0.0.1:65536"',
            "between 1 and 65535",
        ),
        (
            'edge_torii_upstream = "127.0.0.1:18080"',
            'edge_torii_upstream = "127.0.0.1:18080 "',
            "surrounding whitespace",
        ),
    )

    for old, new, expected in mutations:
        _write_roster(roster_path)
        roster_path.write_text(
            roster_path.read_text(encoding="utf-8").replace(old, new, 1),
            encoding="utf-8",
        )
        try:
            MODULE.load_edge_validators(roster_path)
        except ValueError as error:
            assert expected in str(error)
        else:  # pragma: no cover
            raise AssertionError(f"accepted non-canonical roster value {new!r}")


def test_render_edge_nginx_conf_includes_all_public_routes() -> None:
    validators = [
        MODULE.EdgeValidator(
            slug=f"taira-validator-{index}",
            upstream_name=f"taira_validator_{index}",
            validator_host=f"taira-validator-{index}.sora.org",
            upstream_address=f"127.0.0.1:{18079 + index}",
        )
        for index in range(1, 5)
    ]

    rendered = MODULE.render_edge_nginx_conf(validators)

    assert "server_name taira.sora.org taira-explorer.sora.org" in rendered
    assert "server_name *.sorafs.taira.sora.org;" in rendered
    assert "map $host $taira_mon_alias_host" in rendered
    assert "server_name mon.taira.sora.net;" in rendered
    assert "Taira Soracloud Mon gateway" in rendered
    assert "/soradns/" not in rendered
    assert "$soradns_" not in rendered
    assert "server_name *.mon.taira.sora.net ~^.+\\.mon\\.taira\\.sora\\.net$;" in rendered
    assert "proxy_set_header Host $taira_mon_alias_host;" in rendered
    assert "proxy_set_header X-Forwarded-Host $host;" in rendered
    assert "proxy_set_header Host taira-validator-1.sora.org;" not in rendered
    public_upstream = rendered.split(
        "upstream taira_public_edge_upstream {", 1
    )[1].split("}", 1)[0]
    assert "server 127.0.0.1:18080 max_fails=1 fail_timeout=5s;" in public_upstream
    assert "127.0.0.1:18081" not in public_upstream
    assert "127.0.0.1:18082" not in public_upstream
    assert "127.0.0.1:18083" not in public_upstream
    assert "proxy_pass http://taira_public_edge_upstream;" in rendered
    assert "proxy_pass http://taira_validator_1_upstream;" in rendered
    assert "location = /v1/connect/session" in rendered
    assert "location ^~ /v1/connect/session/" in rendered
    public_server = rendered.split("server_name taira.sora.org;", 1)[1].split(
        "server_name mon.taira.sora.net;", 1
    )[0]
    # Applies before every location, including the exact signed fee-quote POST.
    assert "proxy_request_buffering off;" in public_server.split("location ", 1)[0]
    assert "proxy_request_buffering on;" not in public_server
    explorer_server = rendered.split("server_name taira-explorer.sora.org;", 1)[1].split(
        "server_name taira-validator-1.sora.org;", 1
    )[0]
    for marker in (
        "location = /v1/connect/session",
        "location ^~ /v1/connect/session/",
        "location = /v1/connect/status",
        "location = /v1/connect/status/aggregate",
        "location = /v1/connect/ws",
        "location = /v1/mcp",
    ):
        block = _location_block(public_server, marker)
        assert "proxy_pass http://taira_validator_1_upstream;" in block
        assert "proxy_next_upstream" not in block
        assert marker not in explorer_server
    assert "root /var/www/taira-explorer;" in explorer_server
    assert "location / {" in explorer_server
    assert "try_files $uri $uri/ /index.html;" in explorer_server
    assert "proxy_pass" not in explorer_server
    assert [
        line.strip()
        for line in explorer_server.splitlines()
        if line.lstrip().startswith("include ")
    ] == ["include /etc/letsencrypt/options-ssl-nginx.conf;"]
    assert "client_max_body_size" not in explorer_server
    assert "location = /v1/mcp" in rendered
    assert "location ^~ /v1/app-api/" in rendered
    assert "client_max_body_size 1g;" in rendered


def test_native_websockets_follow_the_selected_public_peer_and_each_validator() -> None:
    validators = MODULE.load_edge_validators(EXAMPLE_ROSTER_PATH)
    rendered = MODULE.render_edge_nginx_conf(
        validators, public_upstream_validator="taira-validator-3",
    )
    servers = _server_blocks(rendered)
    for host, upstream in [
        ("taira.sora.org", "taira_validator_3_upstream"),
        *((peer.validator_host, peer.upstream_name + "_upstream") for peer in validators),
    ]:
        server, = [server for server in servers if f"server_name {host};" in server]
        _assert_torii_websockets(server, upstream)
    # No WebSocket upgrade on the static Explorer or any alias or CID host.
    assert rendered.count("proxy_set_header Upgrade $http_upgrade;") == 6 * 5


def test_public_torii_cors_matches_runtime_policy_and_browser_sdk_headers() -> None:
    cors = MODULE._load_toml(TAIRA_CONFIG_PATH)["torii"]["cors"]

    assert MODULE.PUBLIC_TORII_CORS_ORIGINS == cors["allowed_origins"]
    assert MODULE.PUBLIC_TORII_CORS_METHODS == ", ".join(cors["allowed_methods"])
    assert MODULE.PUBLIC_TORII_CORS_HEADERS == ", ".join(cors["allowed_headers"])
    assert MODULE.PUBLIC_TORII_CORS_EXPOSED_HEADERS == ", ".join(
        cors["exposed_headers"]
    )
    assert set(cors["allowed_origins"]) == {
        "http://127.0.0.1:3000",
        "http://localhost:3000",
        "https://taira-explorer.sora.org",
        "https://kensetsu.sora.org",
        "https://test.soraswap.org",
        "https://bafyr6id464364l6zlpr3ojljk3vn5ebka6ayvpsd65zqkhldort23wumtq.sorafs.taira.sora.org",
        "https://dweb.link",
        "https://ipfs.io",
        "https://cloudflare-ipfs.com",
        "https://w3s.link",
        "https://nftstorage.link",
        "https://bokolo.soramitsu.io",
        "https://cbsi-banking.soramitsu.io",
        "https://cbsi-core.soramitsu.io",
        "https://bokolo-pob.soramitsu.io",
        "https://bokolo-bred.soramitsu.io",
        "https://bokolo-anz.soramitsu.io",
        "https://bokolo-bsp.soramitsu.io",
        "https://bokolo-m-selen.soramitsu.io",
        "https://bokolo-ezipei.soramitsu.io",
        "https://bokolo-explorer.soramitsu.io",
        "https://bafyr6icusmk4k2dh3drw5rk33c5rzsr3v7rrzayynseefdilzhbithiw4u.sorafs.taira.sora.org",
    }
    assert len(cors["allowed_origins"]) == len(set(cors["allowed_origins"]))
    assert set(cors["allowed_methods"]) == {"GET", "POST", "DELETE", "OPTIONS"}
    assert not cors.get("allow_credentials", False)

    validators = [
        MODULE.EdgeValidator(
            slug=f"taira-validator-{index}",
            upstream_name=f"taira_validator_{index}",
            validator_host=f"taira-validator-{index}.sora.org",
            upstream_address=f"127.0.0.1:{18079 + index}",
        )
        for index in range(1, 5)
    ]
    rendered = MODULE.render_edge_nginx_conf(validators)
    public_server = rendered.split("server_name taira.sora.org;", 1)[1].split(
        "server_name mon.taira.sora.net;", 1
    )[0]

    origin_map = rendered.split(
        "map $http_origin $taira_public_torii_cors_origin {\n", 1
    )[1].split("\n}", 1)[0]
    # Check the whole map: only exact allowlisted origins may echo. Every other
    # origin must use the empty default, never a wildcard, regex, or default echo.
    assert origin_map.splitlines() == [
        '  default "";',
        *[f'  "{origin}" $http_origin;' for origin in cors["allowed_origins"]],
    ]
    for rejected_origin in (
        "https://not-allowed.example",
        "https://test.soraswap.org.attacker.example",
        "https://kensetsu.sora.org.attacker.example",
        "http://kensetsu.sora.org",
        "https://kensetsu.sora.org:8443",
        "https://taira-explorer.sora.org.attacker.example",
        "http://test.soraswap.org",
        "http://taira-explorer.sora.org",
        # A retained content route must not confer access to Torii.
        f"https://{TEST_SITE_CID}.sorafs.taira.sora.org",
        "https://*.sorafs.taira.sora.org",
        "https://bafyr6id464364l6zlpr3ojljk3vn5ebka6ayvpsd65zqkhldort23wumtq.sorafs.taira.sora.org.attacker.example",
        "https://bafyr6icusmk4k2dh3drw5rk33c5rzsr3v7rrzayynseefdilzhbithiw4u.sorafs.taira.sora.org.attacker.example",
        "null",
        "*",
    ):
        assert rejected_origin not in cors["allowed_origins"]
        assert f'  "{rejected_origin}" $http_origin;' not in origin_map
    assert (
        "add_header Access-Control-Allow-Origin $taira_public_torii_cors_origin always;"
        in public_server
    )
    assert "Access-Control-Allow-Credentials" not in public_server
    assert "if ($request_method = OPTIONS) {\n    return 204;\n  }" in public_server
    assert (
        f'add_header Access-Control-Allow-Headers "{MODULE.PUBLIC_TORII_CORS_HEADERS}" always;'
        in public_server
    )
    allowed_headers = {
        header.strip().lower() for header in MODULE.PUBLIC_TORII_CORS_HEADERS.split(",")
    }
    assert allowed_headers == set(cors["allowed_headers"])
    assert "*" not in allowed_headers
    assert (
        "idempotency-key" in allowed_headers
    ), "browser SoraFS gateway-compliance commands require Idempotency-Key"
    for header in (
        "accept",
        "content-type",
        "x-client-app",
        "x-request-id",
        "x-account-id",
        "x-correlation-id",
        "x-api-token",
        "mcp-method",
        "mcp-name",
        "mcp-protocol-version",
        "x-iroha-account",
        "x-iroha-signature",
        "x-iroha-timestamp-ms",
        "x-iroha-nonce",
        "x-iroha-witness",
        "x-iroha-public-key",
        "x-iroha-finality-challenge",
        "if-none-match",
        "range",
        "dag-scope",
        "x-sorafs-nonce",
        "x-sorafs-chunker",
        "x-sorafs-stream-token",
        "sora-req-blinded-cid",
        "sora-req-nonce",
        "sora-req-salt-epoch",
    ):
        assert header in allowed_headers
    assert (
        f'add_header Access-Control-Expose-Headers "{MODULE.PUBLIC_TORII_CORS_EXPOSED_HEADERS}" always;'
        in public_server
    )
    assert "location" in MODULE.PUBLIC_TORII_CORS_EXPOSED_HEADERS
    assert "retry-after" in MODULE.PUBLIC_TORII_CORS_EXPOSED_HEADERS
    # Browser clients must be able to verify submissions, batch receipts and ranges.
    exposed_headers = set(MODULE.PUBLIC_TORII_CORS_EXPOSED_HEADERS.split(", "))
    assert {
        "x-iroha-entrypoint-hash",
        "x-iroha-signed-transaction-hash",
        "x-iroha-transactions-accepted",
        "x-iroha-reject-code",
        "x-iroha-route-lane-id",
        "x-iroha-route-dataspace-id",
        "accept-ranges",
        "content-range",
        "x-sora-chunk-range",
        "x-sorafs-chunk-digest",
        "x-sorafs-nonce",
        "x-sorafs-chunker",
        "sora-content-cid",
    } <= exposed_headers
    assert exposed_headers.isdisjoint({"*", "x-sorafs-stream-token", "x-api-token", "authorization"})


def test_public_edge_is_the_only_trusted_torii_forwarding_hop() -> None:
    torii = MODULE._load_toml(TAIRA_CONFIG_PATH)["torii"]

    assert torii["transport"]["trusted_proxy_cidrs"] == ["127.0.0.1/32"]
    assert "127.0.0.1/32" in torii["preauth_allow_cidrs"]

    validators = [
        MODULE.EdgeValidator(
            slug=f"taira-validator-{index}",
            upstream_name=f"taira_validator_{index}",
            validator_host=f"taira-validator-{index}.sora.org",
            upstream_address=f"127.0.0.1:{18079 + index}",
        )
        for index in range(1, 5)
    ]
    rendered = MODULE.render_edge_nginx_conf(validators)
    assert "proxy_set_header X-Forwarded-For $remote_addr;" in rendered
    assert "$proxy_add_x_forwarded_for" not in rendered
    assert "proxy_set_header X-Real-IP $remote_addr;" in rendered


def test_render_edge_nginx_conf_uses_explicit_canonical_public_validator() -> None:
    validators = [
        MODULE.EdgeValidator(
            slug=f"taira-validator-{index}",
            upstream_name=f"taira_validator_{index}",
            validator_host=f"taira-validator-{index}.sora.org",
            upstream_address=f"127.0.0.1:{18079 + index}",
        )
        for index in range(1, 5)
    ]

    rendered = MODULE.render_edge_nginx_conf(
        validators,
        public_upstream_validator="taira-validator-3",
    )
    public_upstream = rendered.split(
        "upstream taira_public_edge_upstream {", 1
    )[1].split("}", 1)[0]

    assert "server 127.0.0.1:18082 max_fails=1 fail_timeout=5s;" in public_upstream
    assert "127.0.0.1:18080" not in public_upstream
    public_server = rendered.split("server_name taira.sora.org;", 1)[1].split(
        "server_name mon.taira.sora.net;", 1
    )[0]
    assert "proxy_set_header Host taira-validator-3.sora.org;" not in public_server
    assert "proxy_set_header Host $host;" in public_server
    host_lines = [line.strip() for line in public_server.splitlines() if "proxy_set_header Host " in line]
    assert host_lines and all(line == "proxy_set_header Host $host;" for line in host_lines)
    assert "proxy_pass http://taira_validator_3_upstream;" in public_server


def test_render_edge_nginx_conf_rejects_unknown_public_validator() -> None:
    validators = [
        MODULE.EdgeValidator(
            slug=f"taira-validator-{index}",
            upstream_name=f"taira_validator_{index}",
            validator_host=f"taira-validator-{index}.sora.org",
            upstream_address=f"127.0.0.1:{18079 + index}",
        )
        for index in range(1, 5)
    ]

    try:
        MODULE.render_edge_nginx_conf(
            validators,
            public_upstream_validator="not-a-validator",
        )
    except ValueError as error:
        assert "must match an exact validator slug" in str(error)
    else:  # pragma: no cover
        raise AssertionError("accepted an unknown canonical public validator")


def test_parse_soracloud_alias_routes_requires_canonical_values() -> None:
    routes = MODULE.parse_soracloud_alias_routes(
        ["solswap-indexer.sora=127.0.0.1:8788"]
    )

    assert routes == [
        MODULE.SoracloudAliasRoute(
            alias="solswap-indexer.sora",
            upstream_name="soracloud_solswap_indexer_sora_upstream",
            upstream_address="127.0.0.1:8788",
            pretty_host="solswap-indexer.sora.mon.taira.sora.net",
        )
    ]

    for value, expected in (
        ("solswap-indexer.sora", "ALIAS=HOST:PORT"),
        (
            "Solswap-Indexer.Sora=127.0.0.1:8788",
            "exact lowercase DNS spelling",
        ),
        ("solswap-indexer.sora.=127.0.0.1:8788", "trailing dot"),
        ("solswap/indexer.sora=127.0.0.1:8788", "canonical lowercase DNS labels"),
        ("solswap-.sora=127.0.0.1:8788", "canonical lowercase DNS labels"),
        ("solswap-indexer.sora=0.0.0.0:8788", "wildcard address"),
        ("solswap-indexer.sora=[::]:8788", "wildcard address"),
        ("solswap-indexer.sora=localhost:8788", "localhost alias"),
        (
            "solswap-indexer.sora=127.0.0.1:08788",
            "canonical decimal spelling",
        ),
        (
            "solswap-indexer.sora=127.0.0.1:not-a-port",
            "canonical decimal spelling",
        ),
        (" solswap-indexer.sora=127.0.0.1:8788", "canonical lowercase DNS labels"),
        ("solswap-indexer.sora=127.0.0.1:8788 ", "surrounding whitespace"),
    ):
        try:
            MODULE.parse_soracloud_alias_routes([value])
        except ValueError as error:
            assert expected in str(error)
        else:  # pragma: no cover
            raise AssertionError(f"accepted unsafe route {value!r}")

    try:
        MODULE.parse_soracloud_alias_routes(
            [
                "solswap-indexer.sora=127.0.0.1:8788",
                "solswap-indexer.sora=127.0.0.1:8789",
            ]
        )
    except ValueError as error:
        assert "duplicated" in str(error)
    else:  # pragma: no cover
        raise AssertionError("accepted duplicate Soracloud alias route")


def test_load_soracloud_alias_route_specs_from_roster(tmp_path: Path) -> None:
    roster_path = tmp_path / "validator_roster.toml"
    _write_roster(roster_path, include_soracloud_alias_route=True)

    assert MODULE.load_soracloud_alias_route_specs(roster_path) == [
        "solswap-indexer.sora=127.0.0.1:8788"
    ]
    routes = MODULE.parse_soracloud_alias_routes(
        MODULE.load_soracloud_alias_route_specs(roster_path)
    )
    assert routes[0].upstream_address == "127.0.0.1:8788"


def test_load_soracloud_alias_route_specs_rejects_bad_roster_entries(tmp_path: Path) -> None:
    roster_path = tmp_path / "validator_roster.toml"
    _write_roster(roster_path)
    roster_text = roster_path.read_text(encoding="utf-8")

    for extra, expected in (
        ('soracloud_alias_routes = "bad"\n', "array of tables"),
        (
            '[[soracloud_alias_routes]]\nedge_upstream = "127.0.0.1:8788"\n',
            "missing canonical field",
        ),
        (
            '[[soracloud_alias_routes]]\nalias = "solswap-indexer.sora"\n',
            "missing canonical field",
        ),
        (
            '[[soracloud_alias_routes]]\n'
            'alias = "solswap-indexer.sora"\n'
            'upstream_address = "127.0.0.1:8788"\n',
            "unknown first-release field",
        ),
        (
            '[[soracloud_alias_routes]]\n'
            'alias = "solswap-indexer.sora"\n'
            'upstream = "127.0.0.1:8788"\n',
            "unknown first-release field",
        ),
    ):
        prefix, marker, suffix = roster_text.partition("[[validators]]")
        roster_path.write_text(
            f"{prefix}{extra}\n{marker}{suffix}",
            encoding="utf-8",
        )
        try:
            MODULE.load_soracloud_alias_route_specs(roster_path)
        except ValueError as error:
            assert expected in str(error)
        else:  # pragma: no cover
            raise AssertionError(f"accepted bad route entry {extra!r}")


def test_render_requires_exactly_four_validators() -> None:
    validators = [
        MODULE.EdgeValidator(
            slug=f"taira-validator-{index}",
            upstream_name=f"taira_validator_{index}",
            validator_host=f"taira-validator-{index}.sora.org",
            upstream_address=f"127.0.0.1:{18079 + index}",
        )
        for index in range(1, 5)
    ]
    for drifted in (validators[:-1], validators + [validators[-1]]):
        try:
            MODULE.render_edge_nginx_conf(drifted)
        except ValueError as error:
            assert "exactly 4 edge validators" in str(error)
        else:  # pragma: no cover
            raise AssertionError("renderer accepted a non-four-validator cohort")


def test_render_rejects_noncanonical_preconstructed_values() -> None:
    validators = [
        MODULE.EdgeValidator(
            slug=f"taira-validator-{index}",
            upstream_name=f"taira_validator_{index}",
            validator_host=f"taira-validator-{index}.sora.org",
            upstream_address=f"127.0.0.1:{18079 + index}",
        )
        for index in range(1, 5)
    ]

    drifted_values = (
        (
            MODULE.EdgeValidator(
                slug="Taira-Validator-1",
                upstream_name="taira_validator_1",
                validator_host=validators[0].validator_host,
                upstream_address=validators[0].upstream_address,
            ),
            "lowercase kebab-case",
        ),
        (
            MODULE.EdgeValidator(
                slug=validators[0].slug,
                upstream_name="legacy_sanitized_name",
                validator_host=validators[0].validator_host,
                upstream_address=validators[0].upstream_address,
            ),
            "upstream name must be exactly",
        ),
        (
            MODULE.EdgeValidator(
                slug=validators[0].slug,
                upstream_name=validators[0].upstream_name,
                validator_host="Taira-Validator-1.sora.org",
                upstream_address=validators[0].upstream_address,
            ),
            "exact lowercase DNS spelling",
        ),
        (
            MODULE.EdgeValidator(
                slug=validators[0].slug,
                upstream_name=validators[0].upstream_name,
                validator_host=validators[0].validator_host,
                upstream_address="0.0.0.0:18080",
            ),
            "wildcard address",
        ),
    )
    for drifted, expected in drifted_values:
        cohort = [drifted, *validators[1:]]
        try:
            MODULE.render_edge_nginx_conf(cohort)
        except ValueError as error:
            assert expected in str(error)
        else:  # pragma: no cover
            raise AssertionError(f"renderer accepted non-canonical value {drifted!r}")

    route = MODULE.parse_soracloud_alias_routes(
        ["solswap-indexer.sora=127.0.0.1:8788"]
    )[0]
    drifted_route = MODULE.SoracloudAliasRoute(
        alias=route.alias,
        upstream_name="legacy_sanitized_name",
        upstream_address=route.upstream_address,
        pretty_host=route.pretty_host,
    )
    try:
        MODULE.render_edge_nginx_conf(
            validators,
            soracloud_alias_routes=[drifted_route],
        )
    except ValueError as error:
        assert "upstream name must be exactly" in str(error)
    else:  # pragma: no cover
        raise AssertionError("renderer accepted a normalized Soracloud route record")


def test_render_edge_nginx_conf_can_pin_soracloud_alias_route_to_service_upstream() -> None:
    validators = [
        MODULE.EdgeValidator(
            slug=f"taira-validator-{index}",
            upstream_name=f"taira_validator_{index}",
            validator_host=f"taira-validator-{index}.sora.org",
            upstream_address=f"127.0.0.1:{18079 + index}",
        )
        for index in range(1, 5)
    ]
    routes = MODULE.parse_soracloud_alias_routes(
        ["solswap-indexer.sora=127.0.0.1:8788"]
    )

    rendered = MODULE.render_edge_nginx_conf(
        validators,
        soracloud_alias_routes=routes,
    )

    assert "upstream soracloud_solswap_indexer_sora_upstream {" in rendered
    assert "  server 127.0.0.1:8788;" in rendered
    assert (
        "solswap-indexer.sora.mon.taira.sora.net ~^.+\\.mon\\.taira\\.sora\\.net$;"
    ) in rendered
    assert "server_name solswap-indexer.sora.mon.taira.sora.net;" in rendered
    exact_host_server = rendered.split(
        "server_name solswap-indexer.sora.mon.taira.sora.net;",
        1,
    )[1].split("server_name *.mon.taira.sora.net", 1)[0]
    assert (
        "ssl_certificate /etc/letsencrypt/live/"
        "solswap-indexer.sora.mon.taira.sora.net/fullchain.pem;"
    ) in exact_host_server
    assert (
        "proxy_pass http://soracloud_solswap_indexer_sora_upstream;"
    ) in exact_host_server
    assert "proxy_set_header Host solswap-indexer.sora;" in exact_host_server
    assert "proxy_set_header X-Forwarded-Host $host;" in exact_host_server

    assert "/soradns/" not in rendered
    assert "$soradns_" not in rendered

    wildcard_mon_server = rendered.split(
        "server_name *.mon.taira.sora.net ~^.+\\.mon\\.taira\\.sora\\.net$;",
        1,
    )[1]
    assert "proxy_set_header Host $taira_mon_alias_host;" in wildcard_mon_server


def test_main_writes_rendered_conf(tmp_path: Path) -> None:
    roster_path = tmp_path / "validator_roster.toml"
    output_path = tmp_path / "taira.sora.org.conf"
    _write_roster(roster_path)

    exit_code = MODULE.main(["--roster", str(roster_path), "--output", str(output_path)])

    assert exit_code == 0
    rendered = output_path.read_text(encoding="utf-8")
    assert "Generated by scripts/render_taira_edge_nginx_conf.py" in rendered
    assert "server 127.0.0.1:18080;" in rendered


def test_main_writes_soracloud_alias_route(tmp_path: Path) -> None:
    roster_path = tmp_path / "validator_roster.toml"
    output_path = tmp_path / "taira.sora.org.conf"
    _write_roster(roster_path)

    exit_code = MODULE.main(
        [
            "--roster",
            str(roster_path),
            "--output",
            str(output_path),
            "--soracloud-alias-route",
            "solswap-indexer.sora=127.0.0.1:8788",
        ]
    )

    assert exit_code == 0
    rendered = output_path.read_text(encoding="utf-8")
    assert "upstream soracloud_solswap_indexer_sora_upstream {" in rendered
    assert "server 127.0.0.1:8788;" in rendered
    assert "server_name solswap-indexer.sora.mon.taira.sora.net;" in rendered


def test_main_writes_soracloud_alias_route_from_roster(tmp_path: Path) -> None:
    roster_path = tmp_path / "validator_roster.toml"
    output_path = tmp_path / "taira.sora.org.conf"
    _write_roster(roster_path, include_soracloud_alias_route=True)

    exit_code = MODULE.main(["--roster", str(roster_path), "--output", str(output_path)])

    assert exit_code == 0
    rendered = output_path.read_text(encoding="utf-8")
    assert "upstream soracloud_solswap_indexer_sora_upstream {" in rendered
    assert "server 127.0.0.1:8788;" in rendered
    assert "server_name solswap-indexer.sora.mon.taira.sora.net;" in rendered


def test_checked_in_example_matches_rendered_example_roster() -> None:
    validators = MODULE.load_edge_validators(EXAMPLE_ROSTER_PATH)
    rendered = MODULE.render_edge_nginx_conf(validators)
    checked_in = CHECKED_IN_EXAMPLE_PATH.read_text(encoding="utf-8")

    assert validators[0].upstream_address == "127.0.0.1:29080"
    assert checked_in.rstrip("\n") == rendered.rstrip("\n")


def _shared_host_roster(path: Path) -> None:
    _write_roster(path)
    text = path.read_text(encoding="utf-8")
    for index in range(1, 5):
        text = text.replace(
            f'https://taira-validator-{index}.sora.org"',
            f'https://test.example.org:{8442 + index}"',
        )
    path.write_text(text, encoding="utf-8")


def test_shared_hostname_ports_bind_distinct_tls_listeners_and_exact_upstreams(tmp_path: Path) -> None:
    roster = tmp_path / "roster.toml"
    _shared_host_roster(roster)
    validators = MODULE.load_edge_validators(roster)
    assert [(row.validator_host, row.https_port) for row in validators] == [
        ("test.example.org", port) for port in range(8443, 8447)
    ]
    rendered = MODULE.render_edge_nginx_conf(
        validators, public_host="test.example.org", public_upstream_validator="taira-validator-3"
    )
    http = rendered.split("  listen 80;", 1)[1].split("\n}", 1)[0]
    names = next(line for line in http.splitlines() if "server_name" in line)
    assert names.split().count("test.example.org") == 1
    for index, port in enumerate(range(8443, 8447), start=1):
        server = rendered.split(f"  listen {port} ssl;", 1)[1].split("\n}", 1)[0]
        assert f"  listen [::]:{port} ssl;" in server
        assert "  server_name test.example.org;" in server
        assert f"proxy_pass http://taira_validator_{index}_upstream;" in server
        assert "ssl_certificate /etc/letsencrypt/live/" in server
        assert "proxy_set_header Host $host;" in server
        assert "rewrite " not in server
        assert "proxy_pass http://taira_validator_" in server
    public = rendered.split("upstream taira_public_edge_upstream {", 1)[1].split("}", 1)[0]
    assert "server 127.0.0.1:18082 max_fails=1 fail_timeout=5s;" in public


def test_validator_listener_rejects_duplicates_reserved_ports_and_edge_collisions(tmp_path: Path) -> None:
    from dataclasses import replace
    roster = tmp_path / "roster.toml"
    _shared_host_roster(roster)
    validators = MODULE.load_edge_validators(roster)
    invalid = [
        replace(validators[0], https_port=80),
        replace(validators[0], https_port=0),
        replace(validators[0], https_port=65536),
        replace(validators[0], https_port=True),
    ]
    for hostname in [
        "taira.sora.org", "taira-explorer.sora.org", "mon.taira.sora.net",
        "app.mon.taira.sora.net", "nested.app.mon.taira.sora.net",
        "site.sorafs.taira.sora.org",
    ]:
        invalid.append(replace(validators[0], validator_host=hostname, https_port=443))
    for first in invalid:
        try:
            MODULE.render_edge_nginx_conf([first, *validators[1:]])
        except ValueError:
            pass
        else:
            raise AssertionError(f"accepted colliding or invalid listener {first!r}")
    duplicate = replace(validators[1], https_port=validators[0].https_port)
    try:
        MODULE.render_edge_nginx_conf([validators[0], duplicate, *validators[2:]])
    except ValueError as error:
        assert "listener" in str(error) and "duplicated" in str(error)
    else:
        raise AssertionError("accepted the same hostname and effective port twice")
    text = roster.read_text(encoding="utf-8").replace(":8444", ":8443", 1)
    roster.write_text(text, encoding="utf-8")
    try:
        MODULE.load_edge_validators(roster)
    except ValueError as error:
        assert "listener" in str(error) and "duplicated" in str(error)
    else:
        raise AssertionError("accepted duplicate roster listeners")


def test_validator_listener_origins_reject_noncanonical_ports_and_signed_path_rewrites(tmp_path: Path) -> None:
    roster = tmp_path / "roster.toml"
    for origin in [
        "https://test.example.org:0", "https://test.example.org:80",
        "https://test.example.org:443", "https://test.example.org:08443",
        "https://test.example.org:65536", "https://test.example.org:8443/",
        "https://test.example.org:8443/validator-1", "https://user@test.example.org:8443",
        "https://test.example.org:8443?query=1", "https://test.example.org:8443#fragment",
        "https://127.0.0.1:8443", "https://0177.0.0.1:8443", "https://0x7f.0.0.1:8443",
        "https://localhost:8443", "https://test.local:8443",
    ]:
        _shared_host_roster(roster)
        roster.write_text(roster.read_text(encoding="utf-8").replace(
            "https://test.example.org:8443", origin, 1), encoding="utf-8")
        try:
            MODULE.load_edge_validators(roster)
        except ValueError:
            pass
        else:
            raise AssertionError(f"accepted noncanonical public listener origin {origin!r}")


def test_main_selects_same_host_upstream_by_exact_validator_slug(tmp_path: Path) -> None:
    roster = tmp_path / "roster.toml"
    output = tmp_path / "edge.conf"
    _shared_host_roster(roster)
    assert MODULE.main([
        "--roster", str(roster), "--output", str(output),
        "--public-upstream-validator", "taira-validator-3",
    ]) == 0
    rendered = output.read_text(encoding="utf-8")
    public = rendered.split("upstream taira_public_edge_upstream {", 1)[1].split("}", 1)[0]
    assert "server 127.0.0.1:18082 max_fails=1 fail_timeout=5s;" in public
    try:
        MODULE.main(["--roster", str(roster), "--output", str(output),
                     "--public-upstream-host", "test.example.org"])
    except SystemExit as error:
        assert error.code == 2
    else:
        raise AssertionError("accepted removed ambiguous hostname selector")


def test_scoped_validator_listeners_bind_explicit_interfaces_and_preserve_paths(tmp_path: Path) -> None:
    roster = tmp_path / "roster.toml"
    _shared_host_roster(roster)
    validators = MODULE.load_edge_validators(roster)
    rendered = MODULE.render_validator_listeners_conf(
        validators,
        listen_addresses=["203.0.113.10", "2001:db8::10"],
        tls_certificate="/opt/homebrew/var/letsencrypt/config/live/test.example.org/fullchain.pem",
        tls_certificate_key="/opt/homebrew/var/letsencrypt/config/live/test.example.org/privkey.pem",
    )
    assert rendered.count("server_name test.example.org;") == 4
    assert "listen 443" not in rendered and "listen 80" not in rendered
    assert "listen [::]:" not in rendered and "listen 8443" not in rendered
    assert "ssl_dhparam" not in rendered and "include " not in rendered
    assert "taira_public_edge" not in rendered and "explorer" not in rendered
    assert "rewrite " not in rendered
    assert "$proxy_add_x_forwarded_for" not in rendered
    for index, port in enumerate(range(8443, 8447), start=1):
        block = rendered.split(f"listen 203.0.113.10:{port} ssl;", 1)[1].split("\n}", 1)[0]
        assert f"listen [2001:db8::10]:{port} ssl;" in block
        assert f"server 127.0.0.1:{18079 + index};" in rendered
        assert f"proxy_pass http://taira_validator_{index}_upstream;" in block
        assert f"proxy_pass http://taira_validator_{index}_upstream/" not in block
        assert "proxy_set_header Host $host;" in block
        assert "proxy_set_header X-Forwarded-For $remote_addr;" in block
        assert "location = /v1/mcp {" in block
        _assert_torii_websockets(block, f"taira_validator_{index}_upstream")


def test_verification_request_allowlist_covers_native_reads_and_rejects_writes() -> None:
    patterns = [re.compile(line.strip().split(" ", 1)[0][1:])
                for line in MODULE._render_verification_request_map()
                if line.strip().startswith("~")]
    reads = [
        "GET:/health", "GET:/readyz", "GET:/livez",
        "GET:/status", "GET:/v1/node/capabilities",
        "GET:/v1/sumeragi/status", "GET:/v1/sumeragi/lanes",
        "GET:/v1/sumeragi/consensus-keys", "GET:/v1/parameters",
        "GET:/v1/nexus/lifecycle",
        "GET:/v1/pipeline/transactions/status?hash=abc&scope=local",
        "GET:/v1/pipeline/transactions/status?hash=abc&scope=global",
        "GET:/v1/bridge/finality/1",
        "GET:/v1/bridge/finality/attestation/31?challenge=abc&node_id=def",
        "GET:/v1/sns/names/dataspace/paynet",
        "GET:/v1/sns/names/account-alias/owner@paynet",
        "POST:/v1/pipeline/transactions/details",
        "POST:/v1/aliases/resolve", "POST:/v1/aliases/by-account",
    ]
    denied = [
        "POST:/transaction", "POST:/v1/pipeline/transactions",
        "POST:/v1/parameters", "POST:/v1/sumeragi/status",
        "DELETE:/v1/aliases/resolve", "GET:/v1/aliases/resolve",
        "GET:/v1/sumeragi/status/", "GET://v1/sumeragi/status",
        "GET:/v1/sumeragi/../parameters", "GET:/v1/%73umeragi/status",
        "GET:/native-peer-2/v1/sumeragi/status", "GET:/v1/mcp",
        "POST:/query", "GET:/v1/bridge/finality/0",
        "GET:/v1/bridge/finality/01", "GET:/v1/bridge/finality/1/extra",
        "GET:/v1/sns/names/dataspace/..",
        "GET:/v1/sns/names/domain/unsupported", "POST:/v1/sns/names/dataspace/paynet",
    ]
    for request in reads:
        assert sum(bool(pattern.fullmatch(request)) for pattern in patterns) == 1, request
    for request in denied:
        assert not any(pattern.fullmatch(request) for pattern in patterns), request


def test_verification_listeners_keep_each_signed_request_on_exact_peer(tmp_path: Path) -> None:
    roster = tmp_path / "roster.toml"
    output = tmp_path / "verification.conf"
    _shared_host_roster(roster)
    assert MODULE.main([
        "--roster", str(roster), "--output", str(output),
        "--validator-verification-listeners-only",
        "--validator-listen-address", "203.0.113.10",
        "--tls-certificate", "/tls/fullchain.pem",
        "--tls-certificate-key", "/tls/privkey.pem",
    ]) == 0
    rendered = output.read_text(encoding="utf-8")
    assert rendered.count('map "$request_method:$request_uri"') == 1
    assert "rewrite " not in rendered and "native-peer-" not in rendered
    assert "location = /v1/mcp" not in rendered and "location = /v1/connect/ws" not in rendered
    assert "proxy_set_header Upgrade" not in rendered
    for index, port in enumerate(range(8443, 8447), start=1):
        block = rendered.split(f"listen 203.0.113.10:{port} ssl;", 1)[1].split("\n}", 1)[0]
        assert "if ($taira_peer_verification_read = 0) { return 404; }" in block
        assert f"proxy_pass http://taira_validator_{index}_upstream;" in block
        assert f"proxy_pass http://taira_validator_{index}_upstream/" not in block
        assert "proxy_pass_request_headers on;" in block
        assert "proxy_request_buffering off;" in block
        assert "proxy_next_upstream off;" in block
        assert "proxy_cache off;" in block
        assert "proxy_intercept_errors off;" in block
        assert "proxy_set_body" not in block


def test_verification_scope_rejects_incomplete_or_combined_listener_inputs(tmp_path: Path) -> None:
    roster = tmp_path / "roster.toml"
    output = tmp_path / "verification.conf"
    _shared_host_roster(roster)
    base = ["--roster", str(roster), "--output", str(output),
            "--validator-verification-listeners-only"]
    for extra in ([], ["--validator-listeners-only"], ["--private-backend-listeners-only"],
                  ["--backend-listen-address", "192.168.1.2"]):
        try:
            MODULE.main(base + extra)
        except SystemExit as error:
            assert error.code == 2
        else:
            raise AssertionError("accepted incomplete or conflicting verification scope")
        assert not output.exists()


def test_scoped_listener_rejects_ambiguous_bindings_and_tls_directive_injection(tmp_path: Path) -> None:
    roster = tmp_path / "roster.toml"
    _shared_host_roster(roster)
    validators = MODULE.load_edge_validators(roster)
    canonical = dict(
        listen_addresses=["203.0.113.10"],
        tls_certificate="/var/tls/fullchain.pem",
        tls_certificate_key="/var/tls/privkey.pem",
    )
    for addresses in (
        [], ["0.0.0.0"], ["::"], ["224.0.0.1"], ["ff02::1"],
        ["203.000.113.10"], ["example.org"], ["203.0.113.10:8443"],
        ["fe80::1%en0"], ["2001:0db8::10"], ["::ffff:cb00:710a"],
        ["203.0.113.10", "203.0.113.10"],
    ):
        try:
            MODULE.render_validator_listeners_conf(validators, **{**canonical, "listen_addresses": addresses})
        except ValueError:
            pass
        else:
            raise AssertionError(f"accepted ambiguous listen bindings {addresses!r}")
    for field, value in (
        ("tls_certificate", "/var/tls/../fullchain.pem"),
        ("tls_certificate", "/var//tls/fullchain.pem"),
        ("tls_certificate", "/var/tls/fullchain.pem;include /tmp/bad"),
        ("tls_certificate_key", "/var/tls/key\nlisten 443 ssl;"),
        ("tls_certificate_key", "relative.key"),
        ("tls_certificate_key", "/var/tls/fullchain.pem"),
        ("client_max_body_size", "1g;include /tmp/bad"),
    ):
        try:
            MODULE.render_validator_listeners_conf(validators, **{**canonical, field: value})
        except ValueError:
            pass
        else:
            raise AssertionError(f"accepted unsafe scoped argument {field}={value!r}")


def test_main_scoped_listeners_require_complete_explicit_inputs_before_output(tmp_path: Path) -> None:
    roster = tmp_path / "roster.toml"
    output = tmp_path / "peers.conf"
    _shared_host_roster(roster)
    base = ["--roster", str(roster), "--output", str(output)]
    scoped = ["--validator-listeners-only", "--validator-listen-address", "203.0.113.10",
              "--tls-certificate", "/var/tls/fullchain.pem", "--tls-certificate-key", "/var/tls/privkey.pem"]
    for flags in (scoped[:-2], scoped[1:], scoped + ["--public-upstream-validator", "taira-validator-1"]):
        try:
            MODULE.main(base + flags)
        except SystemExit as error:
            assert error.code == 2
        else:
            raise AssertionError("accepted incomplete or mixed route scope")
        assert not output.exists()
    assert MODULE.main(base + scoped) == 0
    rendered = output.read_text(encoding="utf-8")
    assert "listen 203.0.113.10:8443 ssl;" in rendered
    assert "listen 443 ssl;" not in rendered


def test_private_backends_restrict_one_edge_and_preserve_sanitized_caller_headers(tmp_path: Path) -> None:
    roster = tmp_path / "roster.toml"
    _shared_host_roster(roster)
    validators = MODULE.load_edge_validators(roster)
    rendered = MODULE.render_private_backend_listeners_conf(
        validators, listen_address="192.168.64.3", port_base=18080,
        trusted_edge_address="192.168.64.1",
    )
    assert "ssl" not in rendered and "rewrite " not in rendered
    assert rendered.count("allow 192.168.64.1;") == 4
    assert rendered.count("deny all;") == 4
    for index in range(4):
        block = rendered.split(f"listen 192.168.64.3:{18080 + index};", 1)[1].split("\n}", 1)[0]
        assert f"proxy_pass http://taira_validator_{index + 1}_upstream;" in block
        assert f"proxy_pass http://taira_validator_{index + 1}_upstream/" not in block
        assert "proxy_set_header X-Real-IP $http_x_real_ip;" in block
        assert "proxy_set_header X-Forwarded-For $http_x_forwarded_for;" in block
        assert "proxy_set_header X-Forwarded-Proto $http_x_forwarded_proto;" in block
        assert 'if ($http_x_forwarded_for != $http_x_real_ip) { return 400; }' in block
        assert 'if ($http_x_forwarded_proto != "https") { return 400; }' in block
        assert 'if ($http_x_real_ip = "") { return 400; }' in block
        _assert_torii_websockets(block, f"taira_validator_{index + 1}_upstream", trusted_edge=True)


def test_private_backends_refuse_public_bindings_port_overflow_and_nonloopback_upstreams(tmp_path: Path) -> None:
    from dataclasses import replace
    roster = tmp_path / "roster.toml"
    _shared_host_roster(roster)
    validators = MODULE.load_edge_validators(roster)
    canonical = dict(listen_address="192.168.64.3", port_base=18080, trusted_edge_address="192.168.64.1")
    for field, value in (
        ("listen_address", "208.83.1.62"), ("listen_address", "127.0.0.1"),
        ("listen_address", "0.0.0.0"), ("listen_address", "192.168.064.3"),
        ("trusted_edge_address", "192.168.64.3"), ("trusted_edge_address", "localhost"),
        ("trusted_edge_address", "::1"), ("trusted_edge_address", "192.168.64.1;allow all"),
        ("port_base", 1023), ("port_base", 65533), ("port_base", True),
    ):
        try:
            MODULE.render_private_backend_listeners_conf(validators, **{**canonical, field: value})
        except ValueError:
            pass
        else:
            raise AssertionError(f"accepted unsafe backend argument {field}={value!r}")
    drifted = [replace(validators[0], upstream_address="192.168.64.3:10080"), *validators[1:]]
    try:
        MODULE.render_private_backend_listeners_conf(drifted, **canonical)
    except ValueError as error:
        assert "exact loopback" in str(error)
    else:
        raise AssertionError("accepted a nonloopback private Torii backend")


def test_main_private_backend_scope_is_complete_and_disjoint_before_output(tmp_path: Path) -> None:
    roster = tmp_path / "roster.toml"
    output = tmp_path / "private-backends.conf"
    _shared_host_roster(roster)
    base = ["--roster", str(roster), "--output", str(output)]
    scoped = ["--private-backend-listeners-only", "--backend-listen-address", "192.168.64.3",
              "--backend-port-base", "18080", "--backend-trusted-edge-address", "192.168.64.1"]
    for flags in (scoped[:-2], scoped[1:], scoped + ["--validator-listeners-only"],
                  scoped + ["--tls-certificate", "/var/tls/fullchain.pem"]):
        try:
            MODULE.main(base + flags)
        except SystemExit as error:
            assert error.code == 2
        else:
            raise AssertionError("accepted incomplete or mixed private backend scope")
        assert not output.exists()
    assert MODULE.main(base + scoped) == 0
    assert "listen 192.168.64.3:18083;" in output.read_text(encoding="utf-8")


def _server_blocks(rendered: str) -> list[str]:
    blocks: list[str] = []
    current: list[str] | None = None
    for line in rendered.splitlines():
        if line == "server {":
            current = [line]
        elif current is not None:
            current.append(line)
            if line == "}":
                blocks.append("\n".join(current))
                current = None
    return blocks


def test_every_torii_path_server_admits_the_torii_header_budget(tmp_path: Path) -> None:
    defaults = (REPO_ROOT / "crates/iroha_config/src/parameters/defaults.rs").read_text(
        encoding="utf-8"
    )
    assert "pub const MAX_HEADER_BYTES: Bytes = Bytes(64 * 1024);" in defaults
    assert MODULE.TORII_LARGE_CLIENT_HEADER_BUFFERS == "4 64k"
    directive = "  large_client_header_buffers 4 64k;"
    roster = tmp_path / "roster.toml"
    _shared_host_roster(roster)
    validators = MODULE.load_edge_validators(roster)
    tiers = {
        "edge": MODULE.render_edge_nginx_conf(
            MODULE.load_edge_validators(EXAMPLE_ROSTER_PATH)
        ),
        "validator listeners": MODULE.render_validator_listeners_conf(
            validators,
            listen_addresses=["203.0.113.10"],
            tls_certificate="/etc/letsencrypt/live/test.example.org/fullchain.pem",
            tls_certificate_key="/etc/letsencrypt/live/test.example.org/privkey.pem",
        ),
        "private backends": MODULE.render_private_backend_listeners_conf(
            validators, listen_address="192.168.64.3", port_base=18080,
            trusted_edge_address="192.168.64.1",
        ),
    }
    for tier, rendered in tiers.items():
        proxied = [block for block in _server_blocks(rendered) if "proxy_pass " in block]
        assert proxied, tier
        for block in proxied:
            assert block.count(directive) == 1, (tier, block.splitlines()[:5])


def test_native_bootstrap_uses_the_existing_public_torii_route() -> None:
    rendered = MODULE.render_edge_nginx_conf(MODULE.load_edge_validators(EXAMPLE_ROSTER_PATH))
    public_server = rendered.split("server_name taira.sora.org;", 1)[1].split("\n}\n", 1)[0]
    assert "/bootstrap" not in public_server
    assert "checkpoint.nrt" not in public_server
    assert "network-profiles.nrt" not in public_server
    fallback = _location_block(public_server, "location ^~ / {")
    assert "proxy_pass http://taira_public_edge_upstream;" in fallback
    assert "alias " not in fallback and "root " not in fallback


def test_main_refuses_retired_bootstrap_publication_option_without_replacing_output(tmp_path: Path) -> None:
    roster = tmp_path / "roster.toml"
    output = tmp_path / "edge.conf"
    _write_roster(roster)
    output.write_bytes(b"retained configuration")
    try:
        MODULE.main(["--roster", str(roster), "--output", str(output),
                     "--bootstrap-publication-dir", "/srv/public-bootstrap"])
    except SystemExit as error:
        assert error.code == 2
    else:
        raise AssertionError("accepted retired static bootstrap publication option")
    assert output.read_bytes() == b"retained configuration"


TEST_SITE_CID = "bafyr6ihjtvfsyx5nieck2hieoofa677c62drdrmhsoskvphpvpzstnjlf4"
TEST_SITE_BODY = b"<!doctype html><title>SoraFS</title>"
TEST_SITE_SHA = MODULE.hashlib.sha256(TEST_SITE_BODY).hexdigest()


def test_uranai_stages_exact_origins_and_single_send_before_publication(tmp_path, monkeypatch):
    roster = tmp_path / "roster.toml"
    _write_roster(roster)
    output = tmp_path / "edge.conf"
    args = ["--roster", str(roster), "--output", str(output)]
    monkeypatch.setattr(MODULE, "probe_sorafs_site", lambda *_a, **_k: sys.exit("unexpected probe"))
    assert MODULE.main(args) == 0
    default = output.read_text()
    other = TEST_SITE_CID[:-1] + "a"
    assert MODULE.main([*args, "--uranai-site-cid", TEST_SITE_CID, "--uranai-site-cid", other]) == 0
    rendered = output.read_text()
    for cid in (TEST_SITE_CID, other):
        row = f'  "https://{cid}.sorafs.taira.sora.org" $http_origin;'
        assert rendered.count(row) == 1 and cid not in default
    marker = "location = /v1/gov/anonymous-ballots/polls {"
    assert rendered.count(marker) == 1 and marker not in default
    block = _location_block(rendered, marker)
    assert "proxy_pass http://taira_public_edge_upstream;" in block
    assert "proxy_next_upstream off;" in block
    assert "access_log off;" in block
    assert "proxy_pass_request_headers off;" in block
    assert re.findall(r"proxy_set_header (.*);", block) == ["Host $host", "Content-Type $content_type"]
    assert "$remote_addr" not in block and "non_idempotent" not in block
    assert MODULE.main(args) == 0
    assert output.read_text() == default


def test_uranai_rejects_wrong_origins_and_scopes_before_output(tmp_path):
    import pytest

    output = tmp_path / "edge.conf"
    output.write_text("unchanged")
    args = ["--roster", str(EXAMPLE_ROSTER_PATH), "--output", str(output), "--uranai-site-cid"]
    for cid in ("", "*", TEST_SITE_CID.upper(), "https://" + TEST_SITE_CID, TEST_SITE_CID + ".evil",
                TEST_SITE_CID + "/", TEST_SITE_CID[:-1] + "5", "ba" + "a" * 57):
        with pytest.raises(SystemExit):
            MODULE.main([*args, cid])
    for flags in (["--public-host", "other.example"], ["--cid-host-suffix", "other.example"],
                  ["--validator-listeners-only"], ["--validator-verification-listeners-only"],
                  ["--private-backend-listeners-only"], ["--uranai-site-cid", TEST_SITE_CID]):
        with pytest.raises(SystemExit):
            MODULE.main([*args, TEST_SITE_CID, *flags])
    with pytest.raises(SystemExit):
        MODULE.main(["--verify-sorafs-site", f"{TEST_SITE_CID}:{TEST_SITE_SHA}",
                     "--uranai-site-cid", TEST_SITE_CID])
    assert output.read_text() == "unchanged"


def test_cid_routes_select_only_serving_approved_replicas(tmp_path, monkeypatch):
    roster = tmp_path / "roster.toml"
    _write_roster(roster)
    probes = []

    def probe(cid, sha256, suffix, *, validator):
        probes.append(validator.slug)
        assert (cid, sha256, suffix) == (TEST_SITE_CID, TEST_SITE_SHA, MODULE.DEFAULT_CID_HOST_SUFFIX)
        return validator.slug != "taira-validator-1"

    monkeypatch.setattr(MODULE, "probe_sorafs_site", probe)
    output = tmp_path / "edge.conf"
    site = f"{TEST_SITE_CID}:{TEST_SITE_SHA}=taira-validator-1,taira-validator-2,taira-validator-3"
    assert MODULE.main(["--roster", str(roster), "--output", str(output), "--sorafs-site", site]) == 0
    assert probes == ["taira-validator-1", "taira-validator-2", "taira-validator-3"]
    rendered = output.read_text()
    selected = rendered.split("upstream taira_cid_read_0 {")[1].split("}")[0]
    assert ":18081 " in selected and ":18082 " in selected
    assert ":18080 " not in selected and ":18083 " not in selected
    assert f"~^/(?:v1/)?sorafs/cid/{TEST_SITE_CID}(?:/|$) taira_cid_read_0;" in rendered
    assert f'"https://{TEST_SITE_CID}.sorafs.taira.sora.org" $http_origin;' not in rendered
    assert f"~^{TEST_SITE_CID}\\.sorafs\\.taira\\.sora\\.org$ taira_cid_read_0;" in rendered
    pinned = _location_block(rendered, "location ^~ /v1/sorafs/storage/")
    assert "proxy_pass http://taira_public_edge_upstream;" in pinned
    assert "proxy_set_header Accept-Encoding identity;" in pinned
    assert "gzip off;" in pinned
    assert rendered.count("proxy_set_header Accept-Encoding identity;") == 1
    block = _location_block(rendered, "location ^~ /sorafs/cid/")
    assert "proxy_pass http://$taira_cid_path_origin;" in block
    assert "proxy_pass_request_headers off;" in block
    assert "proxy_pass_request_body off;" in block
    assert "proxy_ignore_headers X-Accel-Redirect;" in block
    assert "proxy_next_upstream error timeout;" in block
    assert "http_503" not in block and "non_idempotent" not in block
    assert "proxy_pass http://$taira_cid_host_origin;" in rendered


def test_cid_renderer_rejects_invalid_or_unavailable_routes_before_publication(tmp_path, monkeypatch):
    import pytest
    roster = tmp_path / "roster.toml"
    _write_roster(roster)
    validators = MODULE.load_edge_validators(roster)
    calls = []

    def unavailable(*args, **kwargs):
        calls.append(kwargs["validator"].slug)
        return False

    monkeypatch.setattr(MODULE, "probe_sorafs_site", unavailable)
    spec = f"{TEST_SITE_CID}:{TEST_SITE_SHA}=taira-validator-1"
    for invalid in [
        [spec, spec], [spec.upper()], [spec + ",taira-validator-1"],
        [spec + ",unknown"], [spec + ",https://example.org"],
        [spec.replace(TEST_SITE_CID, TEST_SITE_CID[:-1] + "7")],
        [spec.replace(TEST_SITE_SHA, TEST_SITE_SHA[:-1])],
    ]:
        with pytest.raises(ValueError):
            MODULE.render_edge_nginx_conf(validators, sorafs_sites=invalid)
    assert not calls
    with pytest.raises(ValueError, match="no verified"):
        MODULE.render_edge_nginx_conf(validators, sorafs_sites=[spec])
    assert calls == ["taira-validator-1"]


def test_probes_verify_actual_body_and_treat_policy_denials_as_terminal(monkeypatch, capsys):
    from email.message import Message
    import io
    import pytest

    class ProbeResponse(io.BytesIO):
        status = 200
        headers = Message()

        def getheader(self, name, default=None):
            return self.headers.get(name, default)

    requested = []
    response = None

    class Connection:
        def __init__(self, host, *, timeout):
            assert timeout in (3, 5)
            self.host = host

        def request(self, method, path, *, headers):
            assert headers == {"Host": f"{TEST_SITE_CID}.{MODULE.DEFAULT_CID_HOST_SUFFIX}", "Accept": "text/html"}
            requested.append((self.host, method, path))

        def getresponse(self):
            return response

        def close(self):
            pass

    monkeypatch.setattr(MODULE.http.client, "HTTPConnection", Connection)
    monkeypatch.setattr(MODULE.http.client, "HTTPSConnection", Connection)
    validator = MODULE.load_edge_validators(EXAMPLE_ROSTER_PATH)[0]
    args = TEST_SITE_CID, TEST_SITE_SHA, MODULE.DEFAULT_CID_HOST_SUFFIX
    for status in (302, 401, 403, 404, 429, 451, 503):
        response = ProbeResponse()
        response.status = status
        with pytest.raises(ValueError, match=f"HTTP {status}"):
            MODULE.probe_sorafs_site(*args, validator=validator)
    response = ProbeResponse()
    response.status = 503
    response.headers = Message()
    response.headers["X-SoraFS-Origin-Availability"] = "missing"
    assert not MODULE.probe_sorafs_site(*args, validator=validator)
    assert len(requested) == 8
    response = ProbeResponse(b"wrong")
    response.headers = Message()
    response.headers["Sora-Content-Cid"] = TEST_SITE_CID
    response.headers["Content-Length"] = "5"
    with pytest.raises(ValueError, match="document verification"):
        MODULE.probe_sorafs_site(*args, validator=validator)
    response = ProbeResponse(TEST_SITE_BODY)
    response.headers = Message()
    response.headers["Sora-Content-Cid"] = TEST_SITE_CID
    response.headers["Content-Length"] = str(len(TEST_SITE_BODY))
    assert MODULE.main(["--verify-sorafs-site", f"{TEST_SITE_CID}:{TEST_SITE_SHA}"]) == 0
    assert requested[-1] == (f"{TEST_SITE_CID}.{MODULE.DEFAULT_CID_HOST_SUFFIX}", "GET", "/")
    assert "GET / in " in capsys.readouterr().out


def test_origin_probe_over_loopback_reads_cid_host_without_forwarding_credentials():
    from dataclasses import replace
    from http.server import BaseHTTPRequestHandler, HTTPServer
    from threading import Thread

    requests = []

    class Origin(BaseHTTPRequestHandler):
        def do_GET(self):
            requests.append((self.path, self.headers))
            self.send_response(200)
            self.send_header("Sora-Content-Cid", TEST_SITE_CID)
            self.send_header("Content-Length", str(len(TEST_SITE_BODY)))
            self.end_headers()
            self.wfile.write(TEST_SITE_BODY)

        def log_message(self, *_):
            pass

    with HTTPServer(("127.0.0.1", 0), Origin) as server:
        validator = replace(
            MODULE.load_edge_validators(EXAMPLE_ROSTER_PATH)[0],
            upstream_address=f"127.0.0.1:{server.server_port}",
        )
        server.timeout = 5
        thread = Thread(target=server.handle_request, daemon=True)
        thread.start()
        try:
            assert MODULE.probe_sorafs_site(
                TEST_SITE_CID, TEST_SITE_SHA, MODULE.DEFAULT_CID_HOST_SUFFIX, validator=validator
            )
        finally:
            thread.join(timeout=6)
    assert len(requests) == 1
    path, headers = requests[0]
    assert path == "/"
    assert headers["Host"] == f"{TEST_SITE_CID}.{MODULE.DEFAULT_CID_HOST_SUFFIX}"
    assert not {"authorization", "cookie", "x-sorafs-stream-token", "x-sorafs-token-id"} & {
        key.lower() for key in headers
    }
