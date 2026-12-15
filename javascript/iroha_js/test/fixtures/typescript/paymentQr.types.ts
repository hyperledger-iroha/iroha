import { decodePaymentQrV1, encodePaymentQrV1, type NetworkId, type PaymentQrRequestV1 } from "@iroha/iroha-js";

declare const networkId: NetworkId;
declare const accountId: string;
declare const assetDefinitionId: string;
const context = { networkId, chainDiscriminant: 369 };
const digits: string = encodePaymentQrV1({ accountId, fields: { assetDefinitionId, amount: "12.5" } }, context);
const request: PaymentQrRequestV1 = decodePaymentQrV1(digits, context);
encodePaymentQrV1(request, context);
encodePaymentQrV1({ accountId, fields: { description: "Coffee" } }, context);
// @ts-expect-error A requested amount needs an asset definition.
encodePaymentQrV1({ accountId, fields: { amount: "12.5" } }, context);
// @ts-expect-error Plain account sharing uses the complete I105 literal.
encodePaymentQrV1({ accountId, fields: {} }, context);
// @ts-expect-error The wallet must supply the network and discriminant.
decodePaymentQrV1(digits);
