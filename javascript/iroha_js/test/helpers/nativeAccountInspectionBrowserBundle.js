import { build } from 'esbuild';
import { fileURLToPath } from 'node:url';
import { resolve } from 'node:path';
const sdk = fileURLToPath(new URL('../../src/', import.meta.url));
const browserNames = { 'native.js': 'native.browser.js', 'crypto.js': 'cryptoInternal.browser.js', 'cryptoHash.js': 'cryptoHash.browser.js' };
export const bundle = await build({
  stdin: { contents: [
    'export { inspectToriiAccountIdentityViaNativeTransport, requireToriiNativeIdentity, requireToriiNativeAccountArchiveMatch } from "./nativeAccountInspection.js";',
    'export { inspectInstitutionalTransactionOriginalV1 } from "./public/transactionCodec.js";',
    'export { NetworkId } from "./networkId.js";',
    'export { assertNativeAccountIdentityArchiveV1, assertNativeAssetIdentityArchiveV1, assertNativeFeeSponsorProgramArchiveV1, assertNativeAssetDefinitionUuidV1 } from "./browser.js";',
    'export { ToriiBrowserClient } from "./toriiBrowserClient.js";',
    'export { getNativeBinding } from "./native.browser.js";',
  ].join('\n'), resolveDir: sdk },
  platform: 'browser', format: 'esm', bundle: true, write: false, metafile: true,
  plugins: [{ name: 'official-browser-source-substitutions', setup(build) {
    build.onResolve({filter: /(?:^|\/)(?:native|crypto|cryptoHash)\.js$/}, args => {
      const name=args.path.split('/').at(-1);
      if (resolve(args.resolveDir,args.path) !== resolve(sdk,name)) return undefined;
      return {path:resolve(sdk,browserNames[name])};
    });
  }}],
});
export const browser = await import(`data:text/javascript;base64,${Buffer.from(bundle.outputFiles[0].text).toString('base64')}`);
