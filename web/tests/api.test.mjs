import test from 'node:test';
import assert from 'node:assert/strict';
import { createApi, postJson } from '../src/api.js';

test('browser API preserves the capability path and disables caching', async () => {
  const calls = [];
  const api = createApi('https://adapter.example/identity/token/', () => {
    assert.fail('successful requests do not end the page');
  }, async (url, options) => {
    calls.push({ url: url.href, options });
    return new Response(JSON.stringify({ status: 'verified' }));
  });
  assert.deepEqual(await api('proof', postJson({})), {
    status: 'verified',
  });
  assert.deepEqual(calls, [{
    url: 'https://adapter.example/identity/token/proof',
    options: {
      cache: 'no-store',
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: '{}',
    },
  }]);
});

test('expired or missing capabilities end the page and preserve the HTTP error', async () => {
  for (const status of [404, 410]) {
    let ended = 0;
    const api = createApi('https://adapter.example/signing/token/', () => {
      ended += 1;
    }, async () => new Response(JSON.stringify({ error: 'Request ended' }), { status }));
    await assert.rejects(api('request'), /Request ended/);
    assert.equal(ended, 1);
  }
});

test('other HTTP failures do not expire the page', async () => {
  const api = createApi('https://adapter.example/identity/token/', () => {
    assert.fail('a validation error must allow another attempt');
  }, async () => new Response('{}', { status: 400 }));
  await assert.rejects(api('challenge'), /Request failed/);
});
