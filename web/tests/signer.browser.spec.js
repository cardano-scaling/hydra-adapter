import { test, expect } from '@playwright/test';
import { createServer } from 'node:http';
import { spawn } from 'node:child_process';
import { mkdtemp, readFile, writeFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import * as C from '@emurgo/cardano-serialization-lib-nodejs';
const fixture = JSON.parse(
  await readFile(new URL('../../tests/fixtures/signing.json', import.meta.url)),
);
let backend, adapter, directory, base, calls;
const listen = (server) =>
  new Promise((done) => server.listen(0, '127.0.0.1', done));
const close = (server) => new Promise((done) => server.close(done));

async function status() {
  const response = await fetch(`${base}/message:send`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/a2a+json', 'A2A-Version': '1.0' },
    body: JSON.stringify({
      message: {
        messageId: crypto.randomUUID(),
        role: 'ROLE_USER',
        parts: [{ data: { operation: 'signing-status' } }],
      },
    }),
  });
  return (await response.json()).message.parts[0].data;
}

test.beforeEach(async () => {
  calls = [];
  backend = createServer(async (req, res) => {
    let body = '';
    for await (const chunk of req) body += chunk;
    calls.push({ path: req.url, body: JSON.parse(body) });
    res.writeHead(200, { 'content-type': 'application/json' });
    res.end(JSON.stringify({ tag: 'TransactionSubmitted' }));
  });
  await listen(backend);
  const reserve = createServer();
  await listen(reserve);
  const port = reserve.address().port;
  await close(reserve);
  base = `http://127.0.0.1:${port}`;
  directory = await mkdtemp(join(tmpdir(), 'hydra-signer-browser-'));
  await writeFile(
    join(directory, 'request.json'),
    JSON.stringify({
      cborHex: fixture.cborHex,
      target: { layer: 'l1' },
      network: 'preview',
      expectedSigners: [fixture.signerHashes[0]],
    }),
  );
  adapter = spawn(
    resolve('../target/debug/server'),
    [
      '--node-url',
      `http://127.0.0.1:${backend.address().port}`,
      '--listen',
      `127.0.0.1:${port}`,
      '--a2a-url',
      base,
      '--signing-request',
      join(directory, 'request.json'),
    ],
    { stdio: 'pipe' },
  );
  let errors = '';
  adapter.stderr.on('data', (data) => (errors += data));
  await expect
    .poll(async () => {
      if (adapter.exitCode !== null) throw new Error(errors);
      try {
        return (await fetch(`${base}/.well-known/agent-card.json`)).status;
      } catch {
        return 0;
      }
    })
    .toBe(200);
});

test.afterEach(async () => {
  if (adapter && adapter.exitCode === null) {
    adapter.kill();
    await new Promise((done) => adapter.once('exit', done));
  }
  if (backend) await close(backend);
  if (directory) await rm(directory, { recursive: true, force: true });
});

test('real browser WASM worker signs CLI file; only signed CBOR reaches server', async ({
  page,
}) => {
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));
  const posted = [];
  page.on('request', (req) => {
    if (req.method() === 'POST') posted.push(req.postData());
  });
  const link = (await status()).signingLinks[0].url;
  await page.goto(link);
  await expect(page.locator('#controls')).toBeVisible();
  await expect(page.locator('#outputs')).toContainText('5000000');
  await page.locator('#approve').check();
  await page
    .locator('#key-file')
    .setInputFiles({
      name: 'test.skey',
      mimeType: 'application/json',
      buffer: Buffer.from(JSON.stringify(fixture.cliKey)),
    });
  await page.locator('#file-sign').click();
  await expect(page.locator('#status')).toContainText('Signature accepted');
  await expect(page.locator('#controls')).toBeHidden();
  await expect
    .poll(async () => (await status()).outcome?.status)
    .toBe('submittedToL1');
  expect(calls).toHaveLength(1);
  expect(calls[0].path).toBe('/cardano-transaction');
  expect(posted).toHaveLength(1);
  expect(Object.keys(JSON.parse(posted[0]))).toEqual(['cborHex']);
  expect(posted[0]).not.toContain(fixture.cliKey.cborHex);
  expect(errors).toEqual([]);
  expect((await page.request.get(link)).status()).toBe(410);
});

test('CIP-30 wallet witnesses merge and submit; private keys are not requested', async ({
  page,
}) => {
  const witnessSet = C.FixedTransaction.from_hex(fixture.signedA)
    .witness_set()
    .to_hex();
  await page.addInitScript(
    ({ witnessSet, cbor }) => {
      window.cardano = {
        test: {
          name: 'Test wallet',
          enable: async () => ({
            getNetworkId: async () => 0,
            signTx: async (tx, partial) => {
              if (tx !== cbor || partial !== true)
                throw new Error('unexpected signing request');
              return witnessSet;
            },
          }),
        },
      };
    },
    { witnessSet, cbor: fixture.cborHex },
  );
  await page.goto((await status()).signingLinks[0].url);
  await expect(page.locator('#controls')).toBeVisible();
  await page.locator('#approve').check();
  await page.locator('#wallet-sign').click();
  await expect(page.locator('#status')).toContainText('Signature accepted');
  await expect
    .poll(async () => (await status()).outcome?.status)
    .toBe('submittedToL1');
  expect(calls).toHaveLength(1);
});

test('cancel closes the signing page without submitting', async ({ page }) => {
  const link = (await status()).signingLinks[0].url;
  await page.goto(link);
  await expect(page.locator('#controls')).toBeVisible();
  await page.locator('#cancel').click();
  await expect(page.locator('#status')).toContainText('cancelled');
  expect((await status()).phase).toBe('cancelled');
  expect(calls).toHaveLength(0);
  expect((await page.request.get(link)).status()).toBe(410);
});
