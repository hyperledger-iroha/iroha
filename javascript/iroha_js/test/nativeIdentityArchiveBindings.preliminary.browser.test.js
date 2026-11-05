import assert from 'node:assert/strict';
import test from 'node:test';
import {browser} from './helpers/nativeAccountInspectionBrowserBundle.js';
const NETWORK=browser.NetworkId.fromBytes(new Uint8Array(32).fill(0xa5));
const BASE='https://torii.example.test/proxy';
const bytes=Uint8Array.of(1);
const fake=Object.freeze({accountId:'reviewed',networkId:NETWORK.toString(),baseUrl:BASE});
test('public browser exports equality-only account and asset assertion functions',()=>{
  assert.equal(typeof browser.assertNativeAccountIdentityArchiveV1,'function');assert.equal(typeof browser.assertNativeAssetIdentityArchiveV1,'function');
  assert.throws(()=>browser.assertNativeAccountIdentityArchiveV1(fake,{accountId:'reviewed',networkId:NETWORK,baseUrl:BASE},bytes),/exact account, network and Torii URL/);
});
test('public account binding refuses caller accessors without reads',()=>{
  let reads=0;const binding={accountId:'reviewed',networkId:NETWORK,baseUrl:BASE};Object.defineProperty(binding,'accountId',{get(){reads++;return 'reviewed';}});
  assert.throws(()=>browser.assertNativeAccountIdentityArchiveV1(fake,binding,bytes),/accessor/);assert.equal(reads,0);
});
test('public asset binding refuses caller accessors and own extras without reads',()=>{
  let reads=0;const binding={assetId:'definition#account',networkId:NETWORK,baseUrl:BASE};Object.defineProperty(binding,'assetId',{get(){reads++;return 'definition#account';}});
  assert.throws(()=>browser.assertNativeAssetIdentityArchiveV1(fake,binding,bytes),/accessor/);assert.equal(reads,0);
  assert.throws(()=>browser.assertNativeAssetIdentityArchiveV1(fake,{assetId:'definition#account',networkId:NETWORK,baseUrl:BASE,extra:true},bytes),/extra/);
});
for(const literal of [' definition#account','definition#account ','definition #account','definition#account\n','a'.repeat(4097)])test(`asset exact text rejects ${JSON.stringify(literal.slice(0,30))} before native decoding`,()=>{
  assert.throws(()=>browser.assertNativeAssetIdentityArchiveV1(fake,{assetId:literal,networkId:NETWORK,baseUrl:BASE},bytes),/exact bounded untrimmed text/);
});
for(const literal of ['definition','definition#','definition##dataspace:1','definition#account#global','definition#account#dataspace:+1','definition#account#dataspace:01','definition#account#dataspace:18446744073709551616','definition#account#dataspace:0#extra'])test(`asset envelope rejects ${literal} before native decoding`,()=>{
  assert.throws(()=>browser.assertNativeAssetIdentityArchiveV1(fake,{assetId:literal,networkId:NETWORK,baseUrl:BASE},bytes),/requires exact|decimal u64|exceeds u64/);
});
test('native asset byte bound and Uint8Array boundary precede decoding or maintained codec allocation',()=>{
  const binding={assetId:'definition#account',networkId:NETWORK,baseUrl:BASE};
  assert.throws(()=>browser.assertNativeAssetIdentityArchiveV1(fake,binding,new Uint8Array(8193)),/8192-byte/);
  assert.throws(()=>browser.assertNativeAssetIdentityArchiveV1(fake,binding,'caller-archive'),/Uint8Array/);
});
