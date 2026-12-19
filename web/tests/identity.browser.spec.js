import { test, expect } from '@playwright/test';
import { createServer } from 'node:http';
import { spawn } from 'node:child_process';
import { resolve } from 'node:path';
import * as C from '@emurgo/cardano-serialization-lib-nodejs';

let adapter, upstream, base, session, calls;
const listen = (server) =>
  new Promise((done) => server.listen(0, '127.0.0.1', done));
const close = (server) => new Promise((done) => server.close(done));

async function menu(
  input,
  token = session?.sessionToken,
  contextId = 'browser-test',
) {
  const response = await fetch(`${base}/message:send`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/a2a+json', 'A2A-Version': '1.0' },
    body: JSON.stringify({
      message: {
        messageId: crypto.randomUUID(),
        contextId,
        role: 'ROLE_USER',
        parts: [{ data: { operation: 'menu', input, sessionToken: token } }],
      },
    }),
  });
  const data = await response.json();
  expect(response.status, JSON.stringify(data)).toBe(200);
  return data.message.parts[0].data;
}

function fixture(extended = false) {
  const hd = C.Bip32PrivateKey.from_bip39_entropy(
    new Uint8Array(16).fill(21),
    new Uint8Array(),
  );
  const key = extended
    ? hd.to_raw_key()
    : C.PrivateKey.from_normal_bytes(new Uint8Array(32).fill(22));
  const publicKey = key.to_public();
  const address = C.BaseAddress.new(
    0,
    C.Credential.from_keyhash(publicKey.hash()),
    C.Credential.from_keyhash(
      C.Ed25519KeyHash.from_bytes(new Uint8Array(28).fill(23)),
    ),
  ).to_address();
  return {
    key,
    publicKey,
    address,
    file: {
      type: extended
        ? 'PaymentExtendedSigningKeyShelley_ed25519_bip32'
        : 'PaymentSigningKeyShelley_ed25519',
      cborHex:
        (extended ? '5880' : '5820') +
        Buffer.from(extended ? hd.to_128_xprv() : key.as_bytes()).toString(
          'hex',
        ),
    },
  };
}

// Independent test encoder for the small CIP-30 COSE structures returned by the wallet stub.
function cbor(value) {
  const header = (major, length) =>
    length < 24
      ? Buffer.from([major * 32 + length])
      : length < 256
        ? Buffer.from([major * 32 + 24, length])
        : Buffer.from([major * 32 + 25, length >> 8, length & 255]);
  if (typeof value === 'number')
    return header(value < 0 ? 1 : 0, value < 0 ? -1 - value : value);
  if (typeof value === 'boolean') return Buffer.from([value ? 245 : 244]);
  if (typeof value === 'string') {
    const bytes = Buffer.from(value);
    return Buffer.concat([header(3, bytes.length), bytes]);
  }
  if (value instanceof Uint8Array)
    return Buffer.concat([header(2, value.length), Buffer.from(value)]);
  if (Array.isArray(value))
    return Buffer.concat([header(4, value.length), ...value.map(cbor)]);
  if (value instanceof Map)
    return Buffer.concat([
      header(5, value.size),
      ...[...value].flatMap(([k, v]) => [cbor(k), cbor(v)]),
    ]);
  throw new Error('unsupported test CBOR');
}

test.beforeEach(async () => {
  calls = 0;
  session = undefined;
  upstream = createServer((_req, res) => {
    calls++;
    res.writeHead(500);
    res.end();
  });
  await listen(upstream);
  const reserve = createServer();
  await listen(reserve);
  const port = reserve.address().port;
  await close(reserve);
  base = `http://127.0.0.1:${port}`;
  adapter = spawn(
    resolve('../target/debug/server'),
    [
      '--node-url',
      `http://127.0.0.1:${upstream.address().port}`,
      '--listen',
      `127.0.0.1:${port}`,
      '--a2a-url',
      base,
      '--network',
      'preview',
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
  const card = await fetch(`${base}/.well-known/agent-card.json`);
  expect((await card.json()).skills.map((s) => s.id)).not.toContain('signing-status');
  session = await menu('3');
});

test.afterEach(async () => {
  if (adapter && adapter.exitCode === null) {
    adapter.kill();
    await new Promise((done) => adapter.once('exit', done));
  }
  if (upstream) await close(upstream);
});

for (const extended of [false, true]) {
  test(`${extended ? 'extended' : 'ordinary'} CLI key verifies in a real browser worker without key upload`, async ({
    page,
  }) => {
    const f = fixture(extended),
      posted = [],
      errors = [];
    page.on('request', (req) => {
      if (req.method() === 'POST')
        posted.push({ url: req.url(), body: req.postData() });
    });
    page.on('pageerror', (error) => errors.push(error.message));
    await page.goto(session.verificationUrl);
    await expect(page.locator('#controls')).toBeVisible();
    await page.locator('#method-key').check();
    await expect(page.locator('#connect')).toBeHidden();
    await page.locator('#address').fill(f.address.to_bech32());
    await page.locator('#prepare').click();
    await expect(page.locator('#review')).toBeVisible();
    await expect(page.locator('#wallet-sign')).toBeHidden();
    await expect(page.locator('#challenge')).toContainText(
      'hydra-adapter/address-ownership/v1',
    );
    await page.locator('#approve').check();
    await page.locator('#key-file').setInputFiles({
      name: 'test.skey',
      mimeType: 'application/json',
      buffer: Buffer.from(JSON.stringify(f.file)),
    });
    await page.locator('#file-sign').click();
    await expect(page.locator('#status')).toContainText('Address verified');
    await expect(page.locator('#status')).toContainText(
      'Return to your agent to check address status.',
    );
    await expect(page.locator('#controls')).toBeHidden();
    const verified = await menu('4');
    expect(verified.identity.status).toBe('verified');
    expect(verified.identity.address).toBe(f.address.to_bech32());
    expect(posted).toHaveLength(2);
    expect(Object.keys(JSON.parse(posted[1].body))).toEqual([
      'kind',
      'publicKey',
      'signature',
    ]);
    expect(JSON.stringify(posted)).not.toContain(f.file.cborHex);
    expect(calls).toBe(0);
    expect(errors).toEqual([]);
    expect((await page.request.get(session.verificationUrl)).status()).toBe(
      410,
    );
    const independent = await menu('4', null, 'other-conversation');
    // Explicitly omit the token rather than reusing this test's authenticated session.
    expect(independent.identity.status).not.toBe('verified');
  });
}

test('CIP-30 wallet connects a base address and signs only a message', async ({
  page,
}) => {
  const f = fixture();
  await page.exposeFunction('walletProof', ({ address, payload }) => {
    expect(address).toBe(f.address.to_hex());
    const protectedBytes = cbor(
      new Map([
        [1, -8],
        ['address', Buffer.from(address, 'hex')],
      ]),
    );
    const bytes = Buffer.from(payload, 'hex');
    const signature = f.key
      .sign(cbor(['Signature1', protectedBytes, Buffer.alloc(0), bytes]))
      .to_bytes();
    return {
      signature: cbor([
        protectedBytes,
        new Map([['hashed', false]]),
        bytes,
        signature,
      ]).toString('hex'),
      key: cbor(
        new Map([
          [1, 1],
          [3, -8],
          [-1, 6],
          [-2, f.publicKey.as_bytes()],
        ]),
      ).toString('hex'),
    };
  });
  await page.addInitScript(
    ({ address }) => {
      window.cardano = {
        test: {
          name: 'Test wallet',
          enable: async () => ({
            getNetworkId: async () => 0,
            getChangeAddress: async () => address,
            getUsedAddresses: async () => [address],
            getUnusedAddresses: async () => [],
            signData: async (address, payload) =>
              window.walletProof({ address, payload }),
            signTx: () => {
              throw new Error(
                'Transactions must not be signed during address verification',
              );
            },
          }),
        },
      };
    },
    { address: f.address.to_hex() },
  );
  await page.goto(session.verificationUrl);
  await expect(page.locator('#controls')).toBeVisible();
  await page.locator('#method-wallet').check();
  await page.locator('#connect').click();
  await expect(page.locator('#address')).toHaveValue(f.address.to_bech32());
  await page.locator('#prepare').click();
  await expect(page.locator('#key-file')).toBeHidden();
  await page.locator('#approve').check();
  await page.locator('#wallet-sign').click();
  await expect(page.locator('#status')).toContainText('Address verified');
  expect((await menu('4')).identity.address).toBe(f.address.to_bech32());
  expect(calls).toBe(0);
});

test('method choices are explicit and switching clears the key and approval', async ({
  page,
}) => {
  const f = fixture();
  await page.goto(session.verificationUrl);
  await expect(page.locator('#method-wallet')).toBeVisible();
  await expect(page.locator('#method-key')).toBeVisible();
  await expect(page.locator('#method-wallet')).not.toBeChecked();
  await expect(page.locator('#method-key')).not.toBeChecked();
  await expect(page.locator('#address-step')).toBeHidden();
  await page.locator('#method-key').check();
  await page.locator('#address').fill(f.address.to_bech32());
  await page.locator('#prepare').click();
  await page.locator('#approve').check();
  await page.locator('#key-file').setInputFiles({
    name: 'test.skey',
    mimeType: 'application/json',
    buffer: Buffer.from(JSON.stringify(f.file)),
  });
  await page.locator('#method-wallet').check();
  await expect(page.locator('#review')).toBeHidden();
  await expect(page.locator('#address')).toHaveValue('');
  await expect(page.locator('#key-file')).toHaveValue('');
  await expect(page.locator('#prepare')).toBeDisabled();
  await expect(page.locator('#wallet-help')).toBeVisible();
  await page.locator('#method-key').check();
  await page.locator('#address').fill(f.address.to_bech32());
  await page.locator('#prepare').click();
  await expect(page.locator('#approve')).not.toBeChecked();
  await expect(page.locator('#file-sign')).toBeDisabled();
  expect((await menu('4')).identity.status).toBe('pending');
  expect(calls).toBe(0);
});

test('cancel invalidates the browser link and permits a fresh request', async ({
  page,
}) => {
  await page.goto(session.verificationUrl);
  await expect(page.locator('#controls')).toBeVisible();
  await page.locator('#cancel').click();
  await expect(page.locator('#status')).toContainText('Verification cancelled');
  expect((await menu('4')).identity.status).toBe('cancelled');
  expect((await page.request.get(session.verificationUrl)).status()).toBe(410);
  expect((await menu('3')).verificationUrl).not.toBe(session.verificationUrl);
  expect(calls).toBe(0);
});
