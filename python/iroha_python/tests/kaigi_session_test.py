"""Typed-call instructions and vouchers over the fixture that every SDK shares."""

from __future__ import annotations

import base64
import json
import pickle
from pathlib import Path
from typing import Any, Callable

import pytest

from iroha_python import (
    KAIGI_CLAIM_WINDOW_MAX_MS_V1,
    KAIGI_CLAIM_WINDOW_MIN_MS_V1,
    KaigiCallInstanceV1,
    KaigiCallViewV1,
    KaigiDepositV1,
    KaigiIdV1,
    KaigiMediaKeyIdV1,
    KaigiParticipationV1,
    KaigiProofErrorCodeV1,
    KaigiProofErrorV1,
    KaigiSessionCallsV1,
    KaigiTariffV1,
    KaigiUsageVoucherBodyV1,
    KaigiUsageVoucherV1,
    KaigiVoucherKeyV1,
    NetworkId,
)

_FIXTURE: dict[str, Any] = json.loads(
    (Path(__file__).parents[3] / "fixtures/kaigi/session_instructions_v1.json").read_text("utf-8")
)
_NETWORK = NetworkId.from_bytes(bytes.fromhex(_FIXTURE["network_id"]))
_CALL_ID = KaigiIdV1(_FIXTURE["domain_id"], _FIXTURE["call_name"])
_CALL = KaigiCallInstanceV1(_NETWORK, _CALL_ID, bytes.fromhex(_FIXTURE["instance"]))
_VOUCHER = base64.b64decode(_FIXTURE["voucher"])
_VOUCHER_PUBLIC_KEY = bytes.fromhex(_FIXTURE["voucher_public_key"])


def _tariff(price: str | None = None, window: int | None = None) -> KaigiTariffV1:
    return KaigiTariffV1(
        _FIXTURE["asset_definition_id"],
        _FIXTURE["price_per_minute"] if price is None else price,
        _FIXTURE["claim_window_ms"] if window is None else window,
    )


def _body() -> KaigiUsageVoucherBodyV1:
    return KaigiUsageVoucherBodyV1.for_call(
        _CALL,
        payer=_FIXTURE["payer_id"],
        serial=_FIXTURE["voucher_serial"],
        cumulative_ms=_FIXTURE["voucher_cumulative_ms"],
    )


def _voucher_key() -> KaigiVoucherKeyV1:
    return KaigiVoucherKeyV1(bytes.fromhex(_FIXTURE["voucher_seed"]))


def _assert_refused(code: int, action: Callable[[], object]) -> None:
    with pytest.raises(KaigiProofErrorV1) as refused:
        action()
    assert refused.value.code == code
    assert str(refused.value)


def test_builders_encode_the_fixture_instructions() -> None:
    with _voucher_key() as key:
        built = {
            "setMediaKey": KaigiSessionCallsV1.set_media_key(
                _CALL_ID, KaigiMediaKeyIdV1.of(_FIXTURE["media_public_key"])
            ),
            "withdrawMediaKey": KaigiSessionCallsV1.withdraw_media_key(_CALL_ID),
            "setTariff": KaigiSessionCallsV1.set_tariff(_CALL_ID, _tariff()),
            "fundUsage": KaigiSessionCallsV1.fund_usage(
                _CALL, _tariff(), key, _FIXTURE["deposit"]
            ),
            "topUpUsage": KaigiSessionCallsV1.top_up_usage(
                _CALL, _tariff(), key, _FIXTURE["top_up"]
            ),
            "claimUsage": KaigiSessionCallsV1.claim_usage(
                _CALL, KaigiUsageVoucherV1.from_frame(_VOUCHER), _VOUCHER_PUBLIC_KEY
            ),
            "refundUsage": KaigiSessionCallsV1.refund_usage(_CALL_ID, _FIXTURE["payer_id"]),
            "prune": KaigiSessionCallsV1.prune(_CALL_ID),
        }
    cases = _FIXTURE["instructions"]
    assert [case["name"] for case in cases] == list(built)
    for case in cases:
        instruction = built[case["name"]]
        assert instruction.wire_id == case["wire_id"]
        assert instruction.to_norito_bytes() == base64.b64decode(case["instruction"]), case["name"]
        # The native decoder reads every instruction back without a change.
        assert instruction.to_instruction().wire_id() == case["wire_id"]


def test_media_key_ids_come_from_the_complete_public_key() -> None:
    public_key = _FIXTURE["media_public_key"]
    media_key = KaigiMediaKeyIdV1.of(public_key)
    assert media_key.value.hex() == _FIXTURE["media_key_id"].lower()
    assert KaigiMediaKeyIdV1(media_key.value) == media_key
    for invalid in ("", "not a key", public_key.lower()):
        _assert_refused(
            KaigiProofErrorCodeV1.INVALID_INPUT,
            lambda invalid=invalid: KaigiMediaKeyIdV1.of(invalid),
        )
    with pytest.raises(ValueError, match="marker"):
        KaigiMediaKeyIdV1(bytes(32))


def test_vouchers_match_the_shared_digest_signature_and_frame() -> None:
    body = _body()
    assert body.frame == base64.b64decode(_FIXTURE["voucher_body"])
    assert body.signing_digest() == bytes.fromhex(_FIXTURE["voucher_digest"])
    with _voucher_key() as key:
        voucher = key.sign(body)
    assert voucher.body == body and hash(voucher.body) == hash(body)
    assert voucher.signature == bytes.fromhex(_FIXTURE["voucher_signature"])
    assert voucher.frame == _VOUCHER
    assert KaigiUsageVoucherV1.from_frame(_VOUCHER) == voucher
    voucher.verify(_VOUCHER_PUBLIC_KEY)


@pytest.mark.parametrize(
    "negative", _FIXTURE["voucher_negatives"], ids=lambda entry: entry["name"]
)
def test_every_fixture_voucher_negative_is_refused_with_its_code(negative: dict[str, Any]) -> None:
    frame = base64.b64decode(negative.get("voucher", _FIXTURE["voucher"]))
    key = bytes.fromhex(negative.get("voucher_key", _FIXTURE["voucher_public_key"]))
    _assert_refused(negative["code"], lambda: KaigiUsageVoucherV1.from_frame(frame).verify(key))


@pytest.mark.parametrize("negative", _FIXTURE["claim_negatives"], ids=lambda entry: entry["name"])
def test_genuine_vouchers_of_another_call_cannot_be_claimed(negative: dict[str, Any]) -> None:
    voucher = KaigiUsageVoucherV1.from_frame(base64.b64decode(negative["voucher"]))
    voucher.verify(_VOUCHER_PUBLIC_KEY)
    _assert_refused(
        negative["code"],
        lambda: KaigiSessionCallsV1.claim_usage(_CALL, voucher, _VOUCHER_PUBLIC_KEY),
    )


@pytest.mark.parametrize("size", [0, 39, 40, len(_VOUCHER) - 1, 1025])
def test_partial_and_oversized_vouchers_are_refused(size: int) -> None:
    frame = (_VOUCHER + bytes(1025))[:size]
    _assert_refused(
        KaigiProofErrorCodeV1.INVALID_STATEMENT, lambda: KaigiUsageVoucherV1.from_frame(frame)
    )


def test_claims_need_the_key_of_the_deposit() -> None:
    voucher = KaigiUsageVoucherV1.from_frame(_VOUCHER)
    with KaigiVoucherKeyV1.generate() as other:
        _assert_refused(
            KaigiProofErrorCodeV1.PROOF_REJECTED,
            lambda: KaigiSessionCallsV1.claim_usage(_CALL, voucher, other.public_key),
        )


def test_values_that_the_ledger_always_refuses_are_refused_locally() -> None:
    invalid = KaigiProofErrorCodeV1.INVALID_STATEMENT
    for window in _FIXTURE["refused_claim_windows_ms"]:
        _assert_refused(invalid, lambda window=window: _tariff(window=window))
    for price in _FIXTURE["refused_prices"]:
        _assert_refused(invalid, lambda price=price: _tariff(price=price))
    _tariff(window=KAIGI_CLAIM_WINDOW_MIN_MS_V1)
    _tariff(window=KAIGI_CLAIM_WINDOW_MAX_MS_V1)
    with _voucher_key() as key:
        for amount in _FIXTURE["refused_deposits"]:
            _assert_refused(
                invalid,
                lambda amount=amount: KaigiSessionCallsV1.fund_usage(
                    _CALL, _tariff(), key, amount
                ),
            )
        for amount in _FIXTURE["refused_top_ups"]:
            _assert_refused(
                invalid,
                lambda amount=amount: KaigiSessionCallsV1.top_up_usage(
                    _CALL, _tariff(), key, amount
                ),
            )
    _assert_refused(
        invalid,
        lambda: KaigiUsageVoucherBodyV1.for_call(
            _CALL, payer=_FIXTURE["payer_id"], serial=0, cumulative_ms=0
        ),
    )
    with pytest.raises(ValueError):
        _tariff(price="0.250")
    with pytest.raises(ValueError, match="marker"):
        KaigiCallInstanceV1(_NETWORK, _CALL_ID, bytes(32))


@pytest.mark.parametrize(
    ("price", "covered", "short"),
    [("0.25", "0.25", "0.249"), ("9.5", "10", "9.49"), ("3", "3.1", "2.9")],
)
def test_deposits_are_compared_with_the_price_as_decimals(
    price: str, covered: str, short: str
) -> None:
    tariff = _tariff(price=price)
    with _voucher_key() as key:
        KaigiSessionCallsV1.fund_usage(_CALL, tariff, key, covered)
        _assert_refused(
            KaigiProofErrorCodeV1.INVALID_STATEMENT,
            lambda: KaigiSessionCallsV1.fund_usage(_CALL, tariff, key, short),
        )


def test_voucher_keys_are_owned_redacted_and_cleared() -> None:
    with _voucher_key() as key:
        assert key.public_key == _VOUCHER_PUBLIC_KEY
        assert repr(key) == "KaigiVoucherKeyV1([REDACTED])"
        assert key.export_copy() == bytes.fromhex(_FIXTURE["voucher_seed"])
        with pytest.raises(TypeError):
            pickle.dumps(key)
        owned = key._borrow()
    assert owned == bytes(32)
    with pytest.raises(ValueError, match="voucher key is closed"):
        key.sign(_body())
    with KaigiVoucherKeyV1.generate() as first, KaigiVoucherKeyV1.generate() as second:
        assert first.public_key != second.public_key
    _assert_refused(KaigiProofErrorCodeV1.INVALID_INPUT, lambda: KaigiVoucherKeyV1(bytes(31)))


def _call_view(**changes: Any) -> KaigiCallViewV1:
    return KaigiCallViewV1._accept(_NETWORK, _CALL_ID, {**_FIXTURE["reads"]["call"], **changes})


def _participation(**changes: Any) -> KaigiParticipationV1:
    answer = {**_FIXTURE["reads"]["participation"], **changes}
    return KaigiParticipationV1._accept(_NETWORK, _CALL_ID, _FIXTURE["payer_id"], answer)


def test_torii_answers_carry_what_a_member_needs_to_pay() -> None:
    call = _call_view()
    assert (call.status, call.tariff, call.call_instance()) == ("active", _tariff(), _CALL)
    paying = _participation()
    assert paying.call_instance() == _CALL
    answered = _FIXTURE["reads"]["participation"]["deposit"]
    assert paying.deposit == KaigiDepositV1(
        serial=_FIXTURE["voucher_serial"],
        voucher_public_key=_VOUCHER_PUBLIC_KEY,
        funded=_FIXTURE["deposit"],
        paid=answered["paid"],
        claimed_ms=answered["claimed_ms"],
        metered_ms=0,
        present_since_ms=answered["present_since_ms"],
        departed_at_ms=None,
    )

    left = {**answered, "present_since_ms": None, "departed_at_ms": 1_700_000_002_000}
    departed = _participation(deposit=left).deposit
    assert departed is not None
    assert (departed.present_since_ms, departed.departed_at_ms) == (None, 1_700_000_002_000)


def test_a_call_without_an_instance_is_not_a_typed_call() -> None:
    call = dict(_FIXTURE["reads"]["call"])
    standing = dict(_FIXTURE["reads"]["participation"])
    del call["instance_hex"], call["tariff"], standing["instance_hex"], standing["deposit"]
    view = KaigiCallViewV1._accept(_NETWORK, _CALL_ID, call)
    member = KaigiParticipationV1._accept(_NETWORK, _CALL_ID, _FIXTURE["payer_id"], standing)
    assert view.tariff is None and member.deposit is None
    for answer in (view, member):
        with pytest.raises(KaigiProofErrorV1, match="^the call is not a typed call$") as refused:
            answer.call_instance()
        assert refused.value.code is KaigiProofErrorCodeV1.INVALID_STATEMENT


def test_every_altered_torii_answer_is_refused() -> None:
    negatives = _FIXTURE["reads"]["negatives"]
    assert len(negatives) == 20
    for negative in negatives:
        read = _call_view if negative["read"] == "call" else _participation
        _assert_refused(
            KaigiProofErrorCodeV1.INVALID_STATEMENT,
            lambda read=read, negative=negative: read(**{negative["field"]: negative["value"]}),
        )
