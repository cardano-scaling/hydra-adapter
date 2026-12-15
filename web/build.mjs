import { createHash } from 'node:crypto';
import { mkdir, readFile, writeFile, copyFile } from 'node:fs/promises';
const vendor = 'node_modules/@emurgo/cardano-serialization-lib-browser/';
await mkdir('dist', { recursive: true });
for (const name of [
  'index.html',
  'style.css',
  'app.js',
  'api.js',
  'signer.js',
  'worker.js',
  'identity.html',
  'identity.js',
]) {
  await copyFile(`src/${name}`, `dist/${name}`);
}
await copyFile(`${vendor}cardano_serialization_lib_bg.js`, 'dist/csl.js');
await copyFile(`${vendor}cardano_serialization_lib_bg.wasm`, 'dist/csl.wasm');
await copyFile('THIRD_PARTY_LICENSES.txt', 'dist/license.txt');
const digest = createHash('sha256')
  .update(await readFile('dist/csl.wasm'))
  .digest('hex');
await writeFile(
  'dist/vendor.json',
  JSON.stringify(
    {
      package: '@emurgo/cardano-serialization-lib-browser',
      version: '14.1.2',
      wasmSha256: digest,
    },
    null,
    2,
  ) + '\n',
);
