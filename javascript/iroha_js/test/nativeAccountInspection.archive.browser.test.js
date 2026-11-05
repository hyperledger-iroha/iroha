// Source-only browser bundle: no native build, account encoder or signing.
import assert from 'node:assert/strict';
import test from 'node:test';
import { browser, bundle } from './helpers/nativeAccountInspectionBrowserBundle.js';

const BASE='https://torii.example.test/proxy';
const NETWORK=browser.NetworkId.fromBytes(new Uint8Array(32).fill(0xa5));
const INPUT={baseUrl:BASE,networkId:NETWORK,accountId:'test-only-refusal-input'};
const client = fetchImpl => new browser.ToriiBrowserClient(BASE,{networkId:NETWORK,fetchImpl});

test('source browser bundle exposes only official unavailable-native stub',()=>{
  const inputs=Object.keys(bundle.metafile.inputs);
  assert.ok(inputs.some(path=>path.endsWith('/native.browser.js')));
  assert.ok(!inputs.some(path=>path.endsWith('/native.js')||/node:(?:fs|crypto)/u.test(path)));
  assert.throws(()=>browser.getNativeBinding(),error=>error.code==='ERR_IROHA_NATIVE_BINDING'&&error.nativeStatus==='browser_unavailable');
});
test('serialized inspection request keeps the exact 4096-byte cap before transport',async()=>{
  await assert.rejects(browser.inspectToriiAccountIdentityViaNativeTransport({...INPUT,accountId:'"'.repeat(2048)},()=>assert.fail('transport called')),/4096-byte/);
});
test('inspection input accessors and unknown own fields fail without invocation',async()=>{
  let reads=0;const input={...INPUT};Object.defineProperty(input,'accountId',{enumerable:true,get(){reads++;return INPUT.accountId;}});
  await assert.rejects(browser.inspectToriiAccountIdentityViaNativeTransport(input,()=>assert.fail('transport called')));
  await assert.rejects(browser.inspectToriiAccountIdentityViaNativeTransport({...INPUT,extra:true},()=>assert.fail('transport called')));
  assert.equal(reads,0);
});
for(const status of [200,503])for(const declared of [false,true])test(`HTTP ${status} ${declared?'declared':'streamed'} response over 16384 bytes is canceled`,async()=>{
  let canceled=false;
  const fetchImpl=async()=>new Response(new ReadableStream({pull(controller){if(!declared)controller.enqueue(new Uint8Array(16385));},cancel(){canceled=true;}}),{
    status,headers:{'content-type':'application/json',...(declared?{'content-length':'16385'}:{})},
  });
  await assert.rejects(client(fetchImpl).inspectAccountIdentity(INPUT.accountId),/16384-byte response limit/u);
  assert.equal(canceled,true);
});
test('forged handles and accessor-bearing archive bindings cannot establish identity',()=>{
  const fake=Object.freeze({accountId:INPUT.accountId,networkId:NETWORK.toString(),baseUrl:BASE});
  assert.throws(()=>browser.requireToriiNativeAccountArchiveMatch(fake,INPUT,new Uint8Array([1])),/exact account, network and Torii URL/);
  let reads=0;const binding={...INPUT};Object.defineProperty(binding,'accountId',{enumerable:true,get(){reads++;return INPUT.accountId;}});
  assert.throws(()=>browser.requireToriiNativeAccountArchiveMatch(fake,binding,new Uint8Array([1])));assert.equal(reads,0);
});
