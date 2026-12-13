"""``X-Iroha-Public-Key`` on canonical requests (``specs/account_id_commitment.md`` 6.3).

The vectors are those of Rust's ``canonical_request_public_key_header_value`` test and
the JavaScript, Swift and Kotlin SDK tests.
"""

from __future__ import annotations

import base64
import json
import sys
from pathlib import Path

import pytest
import requests
from client_test_support import canonical_hash

PACKAGE_ROOT = Path(__file__).resolve().parents[2]
if str(PACKAGE_ROOT) not in sys.path:
    sys.path.insert(0, str(PACKAGE_ROOT))

from iroha_torii_client import (  # noqa: E402
    CANONICAL_REQUEST_MAX_PUBLIC_KEY_BYTES_V1,
    ToriiCanonicalRequestAuth,
    ToriiClient,
    build_canonical_request_headers,
    canonical_network_request_signature_message,
    canonical_request_public_key_header_value,
)
from iroha_torii_client.canonical_request_v1 import (  # noqa: E402
    CANONICAL_REQUEST_MAX_PUBLIC_KEY_HEADER_CHARS_V1,
)
from iroha_torii_client.canonical_transport import (  # noqa: E402
    OPERATOR_FORBIDDEN_AUTH_HEADERS,
)
from iroha_torii_client.client import HEADER_PUBLIC_KEY  # noqa: E402
from iroha_torii_client.parliament_api import _AMBIENT_AUTH_HEADERS  # noqa: E402

NETWORK_ID = canonical_hash(0xA5)
ACCOUNT = "alice@universal"
# RFC 8032 section 7.1, TEST 1.
PUBLIC_KEY = bytes.fromhex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
PUBLIC_KEY_HEADER = "11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo="
SIGNED_HEADERS = ("X-Iroha-Account", "X-Iroha-Signature", "X-Iroha-Timestamp-Ms", "X-Iroha-Nonce")
FIXTURE = json.loads(
    (Path(__file__).resolve().parents[3] / "fixtures/account/id_commitment_vectors.json").read_text(
        encoding="utf-8"
    )
)


def _fixture_key(case_id: str) -> bytes:
    for vector in FIXTURE["positive"]:
        if vector["case_id"] == case_id:
            return bytes.fromhex(vector["controller"]["public_key_hex"])
    raise KeyError(case_id)


def test_header_value_is_strict_padded_base64_of_the_untagged_key() -> None:
    assert HEADER_PUBLIC_KEY == "X-Iroha-Public-Key"
    rust_key = bytes.fromhex("CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03")
    assert canonical_request_public_key_header_value(rust_key) == (
        "zn+kbJ3OfqSxJeLja9tj6jMHPnWQrJKBauHoYbcEiwM="
    )
    assert canonical_request_public_key_header_value(PUBLIC_KEY) == PUBLIC_KEY_HEADER
    # ML-DSA-65 keys (1,952 bytes) need 2,604 characters and ML-DSA-87 keys 3,456.
    for case_id, length in (("V3", 2_604), ("V4", 3_456)):
        key = _fixture_key(case_id)
        header = canonical_request_public_key_header_value(key)
        assert len(header) == length, case_id
        assert base64.b64decode(header, validate=True) == key, case_id


def test_header_value_is_bounded_at_8258_key_bytes() -> None:
    assert CANONICAL_REQUEST_MAX_PUBLIC_KEY_BYTES_V1 == 8_258
    assert CANONICAL_REQUEST_MAX_PUBLIC_KEY_HEADER_CHARS_V1 == 11_012
    longest = canonical_request_public_key_header_value(bytes([0xA7]) * 8_258)
    assert len(longest) == 11_012
    assert "\n" not in longest and "\r" not in longest
    for size in (0, 8_259):
        with pytest.raises(ValueError, match="1..8258 bytes"):
            canonical_request_public_key_header_value(bytes(size))
    for value in (PUBLIC_KEY_HEADER, None, 7, [1, 2]):
        with pytest.raises(TypeError, match="must be bytes"):
            canonical_request_public_key_header_value(value)


def test_auth_requires_a_defensively_copied_key() -> None:
    signer = lambda message: b"signature"  # noqa: E731
    # Series step 6: the key is required and keyword-only (spec section 6.7, item 6).
    with pytest.raises(TypeError, match="public_key"):
        ToriiCanonicalRequestAuth(NETWORK_ID, ACCOUNT, signer)  # type: ignore[call-arg]
    with pytest.raises(TypeError):
        ToriiCanonicalRequestAuth(NETWORK_ID, ACCOUNT, signer, None, None, PUBLIC_KEY)  # type: ignore[call-arg,misc]
    source = bytearray(PUBLIC_KEY)
    auth = ToriiCanonicalRequestAuth(NETWORK_ID, ACCOUNT, signer, public_key=source)
    source[0] ^= 0xFF
    assert type(auth.public_key) is bytes
    assert auth.public_key == PUBLIC_KEY
    viewed = ToriiCanonicalRequestAuth(NETWORK_ID, ACCOUNT, signer, public_key=memoryview(PUBLIC_KEY))
    assert viewed.public_key == PUBLIC_KEY
    for invalid, error in (
        (b"", ValueError),
        (bytes(8_259), ValueError),
        (PUBLIC_KEY_HEADER, TypeError),
        (None, TypeError),
    ):
        with pytest.raises(error, match="ToriiCanonicalRequestAuth.public_key"):
            ToriiCanonicalRequestAuth(NETWORK_ID, ACCOUNT, signer, public_key=invalid)


def test_headers_name_the_key_outside_the_signed_message() -> None:
    messages: list[bytes] = []

    def signer(message: bytes) -> bytes:
        messages.append(message)
        return b"signature"

    request = {
        "account_id": ACCOUNT,
        "signer": signer,
        "method": "POST",
        "path": "/v1/test?b=2&a=1",
        "body": b'{"x":1}',
        "network_id": NETWORK_ID,
        "timestamp_ms": 1_700_000_000_000,
        "nonce": "python-public-key-header",
    }
    with_key = build_canonical_request_headers(**request, public_key=bytearray(PUBLIC_KEY))
    other_key = build_canonical_request_headers(**request, public_key=bytes(32))
    assert tuple(with_key) == (*SIGNED_HEADERS, HEADER_PUBLIC_KEY)
    assert with_key[HEADER_PUBLIC_KEY] == PUBLIC_KEY_HEADER
    # The key does not enter the signed message.
    assert {name: with_key[name] for name in SIGNED_HEADERS} == {
        name: other_key[name] for name in SIGNED_HEADERS
    }
    assert len(messages) == 2 and messages[0] == messages[1]
    assert PUBLIC_KEY not in messages[0]
    assert PUBLIC_KEY_HEADER.encode("ascii") not in messages[0]
    # A missing or invalid key is refused before anything is signed.
    with pytest.raises(TypeError, match="public_key"):
        build_canonical_request_headers(**request)  # type: ignore[call-arg]
    for invalid, error in ((b"", ValueError), (None, TypeError)):
        with pytest.raises(error, match="public_key"):
            build_canonical_request_headers(**request, public_key=invalid)
    assert len(messages) == 2


class _PreparedRecordingSession(requests.Session):
    prepared: requests.PreparedRequest | None = None

    def send(self, request: requests.PreparedRequest, **_kwargs: object) -> requests.Response:
        self.prepared = request
        response = requests.Response()
        response.status_code = 200
        response.request = request
        response.url = request.url
        response._content = b"{}"
        return response


def _send_signed(public_key: bytes) -> tuple[requests.PreparedRequest, list[bytes]]:
    messages: list[bytes] = []
    auth = ToriiCanonicalRequestAuth(
        network_id=NETWORK_ID,
        account_id=ACCOUNT,
        signer=lambda message: messages.append(message) or b"signature",
        timestamp_ms=1,
        nonce="public-key-transport",
        public_key=public_key,
    )
    session = _PreparedRecordingSession()
    client = ToriiClient("https://node.test", session=session)
    headers = client._canonical_request_headers(
        "GET",
        "/v1/test",
        b"",
        canonical_auth=auth,
        headers=None,
        has_body=False,
    )
    client._request("GET", "/v1/test", headers=headers, allow_retry=False, allow_redirects=False)
    assert session.prepared is not None
    return session.prepared, messages


def test_canonical_transport_sends_the_key_from_the_auth_object() -> None:
    with_key, signed_with_key = _send_signed(PUBLIC_KEY)
    other_key, signed_other_key = _send_signed(bytes(32))
    assert with_key.headers[HEADER_PUBLIC_KEY] == PUBLIC_KEY_HEADER
    assert other_key.headers[HEADER_PUBLIC_KEY] == base64.b64encode(bytes(32)).decode("ascii")
    expected = canonical_network_request_signature_message(
        NETWORK_ID,
        "GET",
        with_key.path_url,
        b"",
        timestamp_ms=1,
        nonce="public-key-transport",
    )
    assert signed_with_key == signed_other_key == [expected]
    for name in SIGNED_HEADERS:
        assert with_key.headers[name] == other_key.headers[name]


def test_operator_and_parliament_requests_refuse_a_caller_supplied_key() -> None:
    for refused in (OPERATOR_FORBIDDEN_AUTH_HEADERS, _AMBIENT_AUTH_HEADERS):
        assert "x-iroha-account" in refused
        assert "x-iroha-public-key" in refused
