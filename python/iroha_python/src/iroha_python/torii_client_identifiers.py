"""Public policy summaries and authenticated owner requests for native identifiers."""

from __future__ import annotations

import json
import re
from typing import Any, Callable, Mapping
from urllib.parse import quote

from iroha_torii_client._public_key_multihash import decode_canonical_public_key_multihash

_HKDF = "hkdf-sha3-512-prf-v1"
_PROGRAM_PATH = "/v1/ram-lfe/program-policies"
_POLICY_PATH = "/v1/identifier-policies"
_HASH_FIELDS = {
    "input_ciphertext_hash",
    "output_ciphertext_hash",
    "parameter_digest",
    "evaluation_key_digest",
    "opened_output_hash",
}


def _fields(value: Any, required: set[str], optional: set[str] | None = None) -> Mapping[str, Any]:
    if (
        not isinstance(value, Mapping)
        or required - value.keys()
        or value.keys() - required - (optional or set())
    ):
        raise ValueError("unexpected identifier response fields")
    return value


def _text(value: Any, label: str) -> str:
    if not isinstance(value, str) or not value or value != value.strip():
        raise ValueError(f"{label} must be a nonempty unpadded string")
    return value


def _policy_id(value: Any) -> str:
    policy = _text(value, "policy_id")
    if not re.fullmatch(r"[^#\s]+#[^#\s]+", policy):
        raise ValueError("policy_id must be an exact kind#business_rule")
    if policy.startswith("phone#") and policy != "phone#retail":
        raise ValueError("the phone namespace requires phone#retail")
    return policy


def _hash(value: Any, label: str, prefix: str = "") -> str:
    if not isinstance(value, str) or not re.fullmatch(prefix + r"[0-9a-f]{63}[13579bdf]", value):
        raise ValueError(f"{label} must contain a canonical marked hash")
    return value


def _uint(value: Any, label: str) -> int:
    if type(value) is not int or not 0 <= value < 2**64:
        raise ValueError(f"{label} must be an unsigned 64-bit integer")
    return value


def _uaid_literal(value: Any) -> str:
    """Convert a public UAID to its checksummed native hash for phone statements."""

    from .client import _crc16_ccitt_false

    body = "hash:" + _hash(value, "uaid", "uaid:")[5:].upper()
    return f"{body}#{_crc16_ccitt_false(body.encode('ascii')):04X}"


def _public_opening(opening: Mapping[str, Any]) -> dict[str, Any]:
    """Project a prepared model opening into the exact public response grammar."""

    from .client import _strict_hash_literal

    _fields(opening, {"payload", "signature"})
    payload = _fields(
        opening["payload"], _HASH_FIELDS | {"program_id", "opened_at_ms", "expires_at_ms"}
    )
    program = _fields(payload["program_id"], {"name"})
    signature = _text(opening["signature"], "opening.signature")
    if not re.fullmatch(r"(?:[A-F0-9]{2})+", signature) or not signature.strip("0"):
        raise ValueError("opening signature must contain uppercase hexadecimal bytes")
    opened = _uint(payload["opened_at_ms"], "opened_at_ms")
    expires = _uint(payload["expires_at_ms"], "expires_at_ms")
    if not opened or not 0 < expires - opened <= 120_000:
        raise ValueError("invalid identifier opening lease")
    return {
        "signature": signature.lower(),
        "payload": {
            "program_id": _text(program["name"], "program_id"),
            "opened_at_ms": opened,
            "expires_at_ms": expires,
            **{
                field: _strict_hash_literal(payload, field, "opening")[5:69].lower()
                for field in _HASH_FIELDS
            },
        },
    }


class ToriiClientIdentifiersMixin:
    """Use the selected account presentation and owner-signed Torii transport."""

    _request: Callable[..., Any]
    _expect_status: Callable[..., Any]
    _bounded_strict_json_object_response: Callable[..., Any]
    _native_transaction_account_id: Callable[..., str]
    _require_local_signing_context: Callable[..., Any]
    _require_authenticated_draft_context: Callable[..., Any]
    _require_canonical_auth: Callable[..., Any]
    _require_chain_discriminant: Callable[..., int]
    _canonical_request_auth: Any
    _account_json_request: Callable[..., Any]

    def _identifier_get(self, path: str) -> Mapping[str, Any]:
        self._require_chain_discriminant("identifier read")
        response = self._request("GET", path, stream=True, allow_redirects=False)
        try:
            self._expect_status(response, {200})
            result = self._bounded_strict_json_object_response(response, 8 * 1024 * 1024, path)
        finally:
            response.close()
        if result is None:
            raise ValueError("empty identifier response")
        return result

    def _identifier_policies(self, path: str) -> Mapping[str, Any]:
        page = _fields(self._identifier_get(path), {"total", "items"})
        items = page["items"]
        if type(items) is not list or _uint(page["total"], "total") != len(items):
            raise ValueError("identifier policy count does not match items")
        program = path == _PROGRAM_PATH
        required = {
            "program_id",
            "owner",
            "active",
            "resolver_public_key",
            "output_opening_public_key",
            "backend",
        } | ({"verification_mode"} if program else {"policy_id", "normalization"})
        seen: set[str] = set()
        for item in items:
            row = _fields(
                item,
                required,
                {"note"} if program else {"note", "phone_retail_attestor_public_key"},
            )
            program_id = _text(row["program_id"], "program_id")
            key = program_id if program else _policy_id(row["policy_id"])
            if key in seen:
                raise ValueError("duplicate policy identifier")
            seen.add(key)
            self._native_transaction_account_id(row["owner"], "policy.owner")
            if type(row["active"]) is not bool:
                raise ValueError("active must be a boolean")
            if "note" in row and not isinstance(row["note"], str):
                raise ValueError("note must be a string")
            if program:
                if row["verification_mode"] != "signed":
                    raise ValueError("expected a signed RAM-LFE program")
            else:
                normal = row["normalization"]
                if normal not in (
                    "exact",
                    "lowercase_trimmed",
                    "phone_e164",
                    "email_address",
                    "account_number",
                ):
                    raise ValueError("unknown identifier normalization")
                phone = key == "phone#retail"
                if (
                    (normal == "phone_e164") != phone
                    or (program_id == "phone_retail") != phone
                    or ("phone_retail_attestor_public_key" in row) != phone
                ):
                    raise ValueError("inconsistent phone#retail policy")
                if phone:
                    decode_canonical_public_key_multihash(
                        row["phone_retail_attestor_public_key"], "phone attestor"
                    )
                    if row["phone_retail_attestor_public_key"] in (
                        row["resolver_public_key"],
                        row["output_opening_public_key"],
                    ):
                        raise ValueError(
                            "the phone attestor must be independent of the resolver and opener"
                        )
                # A policy may precede its program. Torii emits three empty fields together.
                if (
                    not row["active"]
                    and row["backend"]
                    == row["resolver_public_key"]
                    == row["output_opening_public_key"]
                    == ""
                ):
                    continue
            if row["backend"] != _HKDF:
                raise ValueError("unsupported RAM-LFE backend")
            for field in ("resolver_public_key", "output_opening_public_key"):
                decode_canonical_public_key_multihash(row[field], field)
        return page

    def list_ram_lfe_program_policies(self) -> Mapping[str, Any]:
        """Return the current public program summaries, without private policy material."""
        return self._identifier_policies(_PROGRAM_PATH)

    def get_ram_lfe_program_policy(self, program_id: str) -> Mapping[str, Any]:
        """Select one exact program from the public program collection."""
        program = _text(program_id, "program_id")
        for item in self.list_ram_lfe_program_policies()["items"]:
            if item["program_id"] == program:
                return item
        raise LookupError("RAM-LFE program policy was not found")

    def list_identifier_policies(self) -> Mapping[str, Any]:
        """Return the current public identifier namespaces and pinned keys."""
        return self._identifier_policies(_POLICY_PATH)

    def get_identifier_policy(self, policy_id: str) -> Mapping[str, Any]:
        """Select one exact identifier namespace from the public collection."""
        policy = _policy_id(policy_id)
        for item in self.list_identifier_policies()["items"]:
            if item["policy_id"] == policy:
                return item
        raise LookupError("identifier policy was not found")

    def get_identifier_claim_by_receipt(self, receipt_hash: str) -> Mapping[str, Any]:
        """Read the persisted claim for an exact receipt hash."""
        receipt = _hash(receipt_hash, "receipt_hash")
        claim = _fields(
            self._identifier_get(f"/v1/identifiers/receipts/{receipt}"),
            {"policy_id", "opaque_id", "receipt_hash", "uaid", "account_id", "verified_at_ms"},
            {"phone_retail_nullifier", "expires_at_ms"},
        )
        if claim["receipt_hash"] != receipt:
            raise ValueError("identifier claim receipt hash mismatch")
        self._native_transaction_account_id(claim["account_id"], "claim.account_id")
        _hash(claim["uaid"], "uaid", "uaid:")
        _hash(claim["opaque_id"], "opaque_id", "opaque:")
        verified = _uint(claim["verified_at_ms"], "verified_at_ms")
        if "expires_at_ms" in claim and _uint(claim["expires_at_ms"], "expires_at_ms") <= verified:
            raise ValueError("identifier claim expires before verification")
        if (_policy_id(claim["policy_id"]) == "phone#retail") != (
            "phone_retail_nullifier" in claim
        ):
            raise ValueError("inconsistent phone nullifier")
        if "phone_retail_nullifier" in claim:
            _hash(claim["phone_retail_nullifier"], "phone_retail_nullifier")
        return claim

    def prepare_identifier_claim(
        self, account_id: str, policy_id: str, normalized_input: str, input_nonce: str
    ) -> Mapping[str, Any]:
        """Prepare the original signed opening for the chosen beneficiary."""
        return self._identifier_owner_request(
            account_id,
            policy_id,
            normalized_input,
            input_nonce,
            prepare=True,
        )

    def issue_identifier_claim_receipt(
        self,
        account_id: str,
        policy_id: str,
        normalized_input: str,
        input_nonce: str,
        output_opening: Mapping[str, Any],
        *,
        phone_retail_canonicality: Mapping[str, Any] | None = None,
    ) -> Mapping[str, Any]:
        """Request a claim receipt for the selected account and original opening."""
        return self._identifier_owner_request(
            account_id,
            policy_id,
            normalized_input,
            input_nonce,
            prepare=False,
            opening=output_opening,
            proof=phone_retail_canonicality,
        )

    def resolve_identifier(
        self,
        policy_id: str,
        normalized_input: str,
        input_nonce: str,
        output_opening: Mapping[str, Any],
        *,
        phone_retail_canonicality: Mapping[str, Any] | None = None,
    ) -> Mapping[str, Any]:
        """Resolve a live claim as the authenticated program and policy owner."""
        return self._identifier_owner_request(
            None,
            policy_id,
            normalized_input,
            input_nonce,
            prepare=False,
            opening=output_opening,
            proof=phone_retail_canonicality,
        )

    def _identifier_owner_request(
        self,
        account: str | None,
        policy: str,
        normalized_input: str,
        nonce: str,
        *,
        prepare: bool,
        opening: Mapping[str, Any] | None = None,
        proof: Mapping[str, Any] | None = None,
    ) -> Mapping[str, Any]:
        context = "identifier owner request"
        policy = _policy_id(policy)
        if (
            not isinstance(nonce, str)
            or not re.fullmatch(r"[0-9a-f]{64}", nonce)
            or not nonce.strip("0")
        ):
            raise ValueError("input_nonce must be a nonzero 32-byte value in lowercase hex")
        auth = self._require_canonical_auth(self._canonical_request_auth, context)
        owner = self._native_transaction_account_id(auth.account_id, "owner")
        auth = self._require_authenticated_draft_context(owner, context)
        network = self._require_local_signing_context(context).network_id
        path = "/v1/identifiers/resolve"
        if account is not None:
            account = self._native_transaction_account_id(account, "beneficiary")
            path = f"/v1/accounts/{quote(account, safe='')}/identifiers/claim-receipt"
        payload: dict[str, Any] = {
            "phase": "prepare" if prepare else "claim",
            "policy_id": policy,
            "normalized_input": _text(normalized_input, "normalized_input"),
            "input_nonce": nonce,
        }
        phone = policy == "phone#retail"
        expected_opening = None
        if not prepare:
            if opening is None or phone != (proof is not None):
                raise ValueError(
                    "claim requires the original opening and applicable phone attestation"
                )
            expected_opening = _public_opening(opening)
            if (expected_opening["payload"]["program_id"] == "phone_retail") != phone:
                raise ValueError("opening does not match the phone policy")
            payload["output_opening"] = opening
            if proof is not None:
                payload["phone_retail_canonicality"] = _fields(proof, {"payload", "signature"})
        result = self._account_json_request(
            "POST",
            path,
            canonical_auth=auth,
            body_payload=payload,
            context=context,
        )
        if prepare:
            required = {"network_id", "policy_id", "account_id", "uaid", "output_opening"}
            if phone:
                required.add("phone_retail_canonicality_payload")
            _fields(result, required)
            projected = _public_opening(result["output_opening"])["payload"]
            if (projected["program_id"] == "phone_retail") != phone:
                raise ValueError("prepared opening does not match the phone policy")
            if phone:
                original = result["output_opening"]["payload"]
                if result["phone_retail_canonicality_payload"] != {
                    "network_id": network.literal,
                    "policy_id": {"kind": "phone", "business_rule": "retail"},
                    "program_id": original["program_id"],
                    "input_ciphertext_hash": original["input_ciphertext_hash"],
                    "output_ciphertext_hash": original["output_ciphertext_hash"],
                    "opened_output_hash": original["opened_output_hash"],
                    "canonical_phone_nullifier": original["opened_output_hash"],
                    "uaid": [_uaid_literal(result["uaid"])],
                    "account_id": account,
                    "issued_at_ms": original["opened_at_ms"],
                    "expires_at_ms": original["expires_at_ms"],
                }:
                    raise ValueError(
                        "prepared phone statement differs from its opening or beneficiary"
                    )
            identity = result
        else:
            _fields(
                result,
                {"payload", "attestation"} | ({"phone_retail_canonicality"} if phone else set()),
            )
            identity = _fields(
                result["payload"],
                {
                    "network_id",
                    "policy_id",
                    "account_id",
                    "uaid",
                    "opaque_id",
                    "receipt_hash",
                    "execution",
                    "opening",
                },
            )
            if (
                identity["opening"] != expected_opening
                or result.get("phone_retail_canonicality") != proof
            ):
                raise ValueError("identifier response substituted the opening or attestation")
        if identity["network_id"] != network.to_bytes().hex() or identity["policy_id"] != policy:
            raise ValueError("identifier response substituted the network or policy")
        _hash(identity["uaid"], "uaid", "uaid:")
        beneficiary = self._native_transaction_account_id(
            identity["account_id"], "receipt.account_id"
        )
        if account is not None and account != beneficiary:
            raise ValueError("identifier response substituted the beneficiary")
        if not prepare:
            from .crypto import Instruction

            # Apply the same native receipt parser used when constructing a transaction.
            Instruction.claim_identifier(
                beneficiary,
                json.dumps(result, ensure_ascii=False, allow_nan=False),
                network_id=network,
                chain_discriminant=self._require_chain_discriminant(context),
            )
        return result
