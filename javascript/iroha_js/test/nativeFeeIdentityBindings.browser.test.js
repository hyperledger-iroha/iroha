import assert from 'node:assert/strict';
import test from 'node:test';
import {readFileSync} from 'node:fs';
import {createHash} from 'node:crypto';
import {browser} from './helpers/nativeAccountInspectionBrowserBundle.js';
const raw=readFileSync(new URL('./fixtures/native_asset_globals_capture_v1.json',import.meta.url));
assert.equal(createHash('sha256').update(raw).digest('hex'),'9f01cc91796e9d52fa7e195d4e16f006b375d340a9874522dfb9216c259b1207');
const native=JSON.parse(raw);
function fields(buffer){let offset=0;const out=[];while(offset<buffer.length){let length=0n,shift=0n,b;do{assert.ok(offset<buffer.length);b=buffer[offset++];length|=BigInt(b&127)<<shift;shift+=7n;assert.ok(shift<=70n);}while(b&128);const end=offset+Number(length);assert.ok(end<=buffer.length);out.push(buffer.subarray(offset,end));offset=end;}assert.equal(offset,buffer.length);return out;}
const box=fields(Buffer.from(native.vectors[0].instruction_frame_hex,'hex').subarray(40));
assert.equal(box[1].readBigUInt64LE(),BigInt(box[1].length-8));
const body=fields(box[1].subarray(8+40)),terms=fields(body[1]);assert.equal(terms.length,17);
const definition=fields(terms[7])[1],parts=fields(definition);assert.equal(parts.length,16);assert.ok(parts.every(part=>part.length===1));
const uuid=Buffer.from(parts.map(part=>part[0]));
const assetDefinition=native.terms.source_asset_id.split('#')[0];
const networkId=browser.NetworkId.parse(native.network_id),baseUrl='https://torii.example.test/proxy';
const fake=Object.freeze({accountId:'opaque',networkId:native.network_id,baseUrl});
const binding=programId=>({programId,networkId,baseUrl});

test('public asset-definition UUID equality matches exact extracted native Global asset field',()=>{
  assert.equal(browser.assertNativeAssetDefinitionUuidV1(assetDefinition,uuid),true);
});
test('asset-definition UUID rejects wrong value, wrong byte shape and nonexact literal',()=>{
  const changed=Buffer.from(uuid);changed[0]^=1;assert.throws(()=>browser.assertNativeAssetDefinitionUuidV1(assetDefinition,changed),/differs/);
  for(const bad of [new Uint8Array(),new Uint8Array(15),new Uint8Array(17),uuid.toString('hex'),{...uuid}])assert.throws(()=>browser.assertNativeAssetDefinitionUuidV1(assetDefinition,bad));
  for(const bad of [' '+assetDefinition,assetDefinition+' ',assetDefinition+'#alias',assetDefinition+':alias','a'.repeat(65)])assert.throws(()=>browser.assertNativeAssetDefinitionUuidV1(bad,uuid));
});
test('asset-definition UUID copies internal bytes without caller getters or iterators',()=>{
  let reads=0;const bytes=Uint8Array.from(uuid);for(const key of ['buffer','byteOffset','byteLength',Symbol.iterator])Object.defineProperty(bytes,key,{get(){reads++;throw new Error('getter');}});
  assert.equal(browser.assertNativeAssetDefinitionUuidV1(assetDefinition,bytes),true);assert.equal(reads,0);
});
for(const name of ['', 'name/child','name@x','name#x','name$x','name x','name\u0085x','name\u0000x','name\u061cx','name\u200ex','name\u200fx','name\u202ex','name\u2066x','name\u2069x','e\u0301','\ufeffname','name\ufeff','é'.repeat(128)])test(`sponsor literal refuses unsupported native name ${JSON.stringify(name.slice(0,25))}`,()=>{
  assert.throws(()=>browser.assertNativeFeeSponsorProgramArchiveV1(fake,binding('opaque/'+name),Uint8Array.of(1)));
});
test('sponsor binding refuses accessors and own extras without invoking them',()=>{
  let reads=0;const value=binding('opaque/name');Object.defineProperty(value,'programId',{get(){reads++;return 'opaque/name';}});
  assert.throws(()=>browser.assertNativeFeeSponsorProgramArchiveV1(fake,value,Uint8Array.of(1)),/accessor/);assert.equal(reads,0);
  assert.throws(()=>browser.assertNativeFeeSponsorProgramArchiveV1(fake,{...binding('opaque/name'),extra:true},Uint8Array.of(1)),/extra/);
});
test('sponsor archive bound is checked before reading or copying an oversized input',()=>{
  assert.throws(()=>browser.assertNativeFeeSponsorProgramArchiveV1(fake,binding('opaque/name'),new Uint8Array(8193)),/8192-byte/);
});
// Synthetic malformed bare fields below are rejection inputs only, not native
// program originals or a positive account/literal qualification.
function malformedProgram(nameBytes){assert.ok(nameBytes.length<125);return Buffer.from([1,0,nameBytes.length+1,nameBytes.length,...nameBytes]);}
test('sponsor name malformed UTF8 and BOM cannot alias a plain reviewed name',()=>{
  for(const bytes of [[0xc0,0xaf],[0xed,0xa0,0x80],[0xef,0xbb,0xbf,...Buffer.from('name')]])assert.throws(()=>browser.assertNativeFeeSponsorProgramArchiveV1(fake,binding('opaque/name'),malformedProgram(bytes)),/UTF-8|BOM/);
});
test('sponsor name exact equality and field extents precede genuine handle admission',()=>{
  assert.throws(()=>browser.assertNativeFeeSponsorProgramArchiveV1(fake,binding('opaque/name'),malformedProgram([...Buffer.from('other')])),/differs/);
  assert.throws(()=>browser.assertNativeFeeSponsorProgramArchiveV1(fake,binding('opaque/name'),malformedProgram([...Buffer.from('name')])),/exact account, network and Torii URL/);
  assert.throws(()=>browser.assertNativeFeeSponsorProgramArchiveV1(fake,binding('opaque/name'),Buffer.concat([malformedProgram([...Buffer.from('name')]),Buffer.of(0)])),/trailing/);
});
