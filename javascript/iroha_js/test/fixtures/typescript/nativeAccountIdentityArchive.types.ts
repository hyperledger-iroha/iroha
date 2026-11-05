import type {NativeAccountIdentity, NetworkId} from '../../../index.js';
import {inspectToriiAccountIdentityViaNativeTransport} from '../../../index.js';
declare const networkId:NetworkId;
declare const transport:(request:Readonly<{requestId:string;body:string}>)=>Promise<unknown>;
const inspected:Promise<NativeAccountIdentity>=inspectToriiAccountIdentityViaNativeTransport({networkId,baseUrl:'https://example.test',accountId:'reviewed'},transport);
// @ts-expect-error Public properties cannot construct the private opaque identity.
const fake:NativeAccountIdentity={accountId:'reviewed',networkId:'network',baseUrl:'https://example.test'};
declare const genuine:NativeAccountIdentity;
// @ts-expect-error Native archive bytes are not public handle fields.
const archive=genuine.accountArchive;
void [inspected,fake,archive];
import {assertNativeAccountIdentityArchiveV1,assertNativeAssetIdentityArchiveV1} from '../../../browser.js';
const sameAccount:true=assertNativeAccountIdentityArchiveV1(genuine,{accountId:'reviewed',networkId,baseUrl:'https://example.test'},new Uint8Array());
const sameAsset:true=assertNativeAssetIdentityArchiveV1(genuine,{assetId:'definition#reviewed',networkId,baseUrl:'https://example.test'},new Uint8Array());
// @ts-expect-error A structural handle cannot replace a genuine native identity.
assertNativeAccountIdentityArchiveV1({accountId:'reviewed',networkId:'network',baseUrl:'https://example.test'},{accountId:'reviewed',networkId,baseUrl:'https://example.test'},new Uint8Array());
// @ts-expect-error The archive argument is bytes, not a caller-provided projection.
assertNativeAssetIdentityArchiveV1(genuine,{assetId:'definition#reviewed',networkId,baseUrl:'https://example.test'},{accountArchive:'caller'});
void [sameAccount,sameAsset];
import {assertNativeFeeSponsorProgramArchiveV1,assertNativeAssetDefinitionUuidV1} from '../../../browser.js';
const sameProgram:true=assertNativeFeeSponsorProgramArchiveV1(genuine,{programId:'reviewed/name',networkId,baseUrl:'https://example.test'},new Uint8Array());
const sameDefinition:true=assertNativeAssetDefinitionUuidV1('definition',new Uint8Array(16));
// @ts-expect-error Sponsor account identity must be opaque and genuine.
assertNativeFeeSponsorProgramArchiveV1({accountId:'reviewed',networkId:'network',baseUrl:'https://example.test'},{programId:'reviewed/name',networkId,baseUrl:'https://example.test'},new Uint8Array());
// @ts-expect-error UUID field must be exact bytes, not caller text.
assertNativeAssetDefinitionUuidV1('definition','00000000000000000000000000000000');
void [sameProgram,sameDefinition];
