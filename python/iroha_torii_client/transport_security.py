"""The transport rule for credentials, shared by every Python Torii client.

A request that carries a token, a signature or raw key material goes out over ``https`` or
``wss`` only, as in the Kotlin, Swift and JavaScript SDKs. ``allow_local_http=True`` on a client
is the one exception. It admits plain ``http`` and ``ws`` to a local development node:
``localhost``, a loopback address or a private IPv4 address, recognized without DNS resolution.
"""

from __future__ import annotations

import ipaddress
from typing import Any, Iterable, Mapping, Optional
from urllib.parse import urlsplit

import requests

__all__ = [
    "headers_carry_credentials",
    "is_local_development_host",
    "require_allow_local_http",
    "require_credential_transport",
    "require_request_transport",
]

_CREDENTIAL_HEADERS = frozenset(
    {
        "authorization",
        "proxy-authorization",
        "cookie",
        "cookie2",
        "x-api-token",
        "x-api-key",
        "x-auth-token",
        "x-iroha-account",
        "x-iroha-signature",
        "x-iroha-timestamp-ms",
        "x-iroha-nonce",
        "x-iroha-public-key",
        "x-iroha-witness",
        "x-iroha-onboarding-token",
        "x-iroha-operator-session",
        "x-iroha-operator-token",
        "x-iroha-operator-public-key",
        "x-iroha-operator-timestamp-ms",
        "x-iroha-operator-nonce",
        "x-iroha-operator-signature",
    }
)
_KEY_MATERIAL_FIELDS = (
    b'"private_key"',
    b'"private_key_hex"',
    b'"private_key_bytes"',
    b'"private_key_multihash"',
    b'"privatekey"',
    b'"privatekeyhex"',
    b'"privatekeybytes"',
    b'"privatekeymultihash"',
    b'"seed_hex"',
    b'"seed_b64"',
    b'"seed_base64"',
    b'"key_seed_hex"',
    b'"key_seed_b64"',
)
_LOCAL_V4_NETWORKS = tuple(
    ipaddress.IPv4Network(block)
    for block in ("127.0.0.0/8", "10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16")
)
_LOOPBACK_V6 = ipaddress.IPv6Address("::1")


def require_allow_local_http(value: Any) -> bool:
    """Admit only an exact boolean, so that no other truthy value opens plain HTTP."""

    if type(value) is not bool:
        raise TypeError("allow_local_http must be a boolean")
    return value


def is_local_development_host(host: Optional[str]) -> bool:
    """Whether ``host`` is a localhost name, a loopback address or a private IPv4 address."""

    name = (host or "").lower()
    if name == "localhost" or name.endswith(".localhost"):
        return True
    try:
        address = ipaddress.ip_address(name)
    except ValueError:
        return False
    if isinstance(address, ipaddress.IPv4Address):
        return any(address in network for network in _LOCAL_V4_NETWORKS)
    return address == _LOOPBACK_V6


def headers_carry_credentials(names: Iterable[Any]) -> bool:
    """Whether one of the header names authenticates a caller."""

    return any(str(name).lower() in _CREDENTIAL_HEADERS for name in names)


def require_credential_transport(url: str, context: str, *, allow_local_http: bool) -> None:
    """Refuse to send credentials to ``url`` unless it is encrypted or an admitted local node."""

    parsed = urlsplit(url)
    if parsed.scheme in {"https", "wss"}:
        return
    if (
        allow_local_http
        and parsed.scheme in {"http", "ws"}
        # Requests ends the host at a backslash and urlsplit does not.
        and "\\" not in url
        and is_local_development_host(parsed.hostname)
    ):
        return
    raise ValueError(
        f"{context} refuses to send credentials over {parsed.scheme or 'an unknown scheme'}; "
        "use https, or allow_local_http=True for a development node on this machine or "
        "a private IPv4 address"
    )


def require_request_transport(
    url: str,
    context: str,
    *,
    session: Any,
    headers: Optional[Mapping[str, Any]],
    body: Optional[bytes],
    signed: bool,
    allow_local_http: bool,
) -> None:
    """Apply the credential rule to one HTTP request before it is signed or sent.

    ``signed`` marks a request whose authentication headers are added later. A user name or
    password in ``url`` counts because Requests turns it into an ``Authorization`` header.
    ``session`` counts because Requests adds its headers, its ``auth`` and a matching ``.netrc``
    entry. Its cookie jar does not: a node that sets a cookie on an anonymous read must not end
    the reads after it.
    """

    parsed = urlsplit(url)
    if parsed.scheme == "https":
        return
    if (
        signed
        or parsed.username
        or parsed.password
        or headers_carry_credentials(headers or ())
        or headers_carry_credentials(getattr(session, "headers", None) or ())
        or getattr(session, "auth", None) is not None
        or (
            getattr(session, "trust_env", False) and requests.utils.get_netrc_auth(url) is not None
        )
        or _carries_key_material(body)
    ):
        require_credential_transport(url, context, allow_local_http=allow_local_http)
        _refuse_remote_proxy(url, context, session=session, signed=signed)


def _refuse_remote_proxy(url: str, context: str, *, session: Any, signed: bool) -> None:
    """Keep a request to an admitted local node away from a proxy on another machine.

    Such a proxy would read the credentials. A signed request never uses the environment's proxies.
    """

    sources = [getattr(session, "proxies", None) or {}]
    if not signed and getattr(session, "trust_env", False):
        sources.append(requests.utils.get_environ_proxies(url))
    for proxies in sources:
        proxy = requests.utils.select_proxy(url, proxies)
        if not proxy:
            continue
        host = urlsplit(proxy if "://" in proxy else f"http://{proxy}").hostname
        if not is_local_development_host(host):
            raise ValueError(
                f"{context} refuses to send credentials over http through a proxy on another "
                "machine; use https, or exempt the local node from the proxy"
            )


def _carries_key_material(body: Optional[bytes]) -> bool:
    if not body:
        return False
    rendered = (body.encode("utf-8") if isinstance(body, str) else bytes(body)).lower()
    return any(field in rendered for field in _KEY_MATERIAL_FIELDS)
