import { loadCsl } from './signer.js';
const $ = (id) => document.getElementById(id);
const wallets = new Map();
let CSL, request, challenge, connection, worker, expiry;
let active = true;
let busy = false;

function message(text) {
  $('status').textContent = text;
}

function clearKey() {
  worker?.terminate();
  worker = undefined;
  $('key-file').value = '';
}

function finish(text) {
  active = false;
  clearTimeout(expiry);
  clearKey();
  connection = undefined;
  $('controls').hidden = true;
  message(text);
}

async function api(path, data) {
  const response = await fetch(new URL(path, location.href), {
    cache: 'no-store',
    ...(data === undefined
      ? {}
      : {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(data),
        }),
  });
  const body = await response.json();
  if (response.status === 404 || response.status === 410)
    finish(
      'This verification request has ended. Return to your agent to start again.',
    );
  if (!response.ok) throw new Error(body.error || 'Request failed.');
  return body;
}

function invalidate() {
  challenge = undefined;
  $('review').hidden = true;
  $('approve').checked = false;
  $('methods').disabled = true;
  clearKey();
}

async function run(action) {
  if (!active || busy) return;
  busy = true;
  $('choice-controls').disabled = true;
  $('address-controls').disabled = true;
  $('methods').disabled = true;
  try {
    await action();
  } catch (error) {
    if (active)
      message(
        error.message ||
          error.info ||
          'The operation was declined or could not be completed.',
      );
  } finally {
    busy = false;
    $('choice-controls').disabled = !active;
    $('address-controls').disabled = !active;
    $('methods').disabled = !active || !$('approve').checked;
  }
}

function bech32(value) {
  const address = CSL.Address.from_hex(value);
  try {
    return address.to_bech32();
  } finally {
    address.free();
  }
}

for (const input of document.querySelectorAll(
  'input[name="verification-method"]',
)) {
  input.onchange = () => {
    if (!active || busy) return;
    invalidate();
    connection = undefined;
    $('address').value = '';
    $('addresses').replaceChildren();
    const wallet = input.value === 'wallet';
    $('address-step').hidden = false;
    $('wallet-controls').hidden = !wallet;
    $('key-guidance').hidden = wallet;
    $('key-signing').hidden = wallet;
    $('wallet-sign').hidden = !wallet;
    $('prepare').disabled = wallet;
    message(
      wallet
        ? 'Connect your browser wallet, then choose an address.'
        : 'Enter your payment address. You will select your key file after reviewing the challenge.',
    );
  };
}

$('connect').onclick = () =>
  run(async () => {
    invalidate();
    connection = undefined;
    $('prepare').disabled = true;
    const wallet = wallets.get($('wallet').value);
    if (!wallet) throw new Error('Select a browser wallet.');
    const enabled = await wallet.enable();
    if (
      (await enabled.getNetworkId()) !== (request.network === 'mainnet' ? 1 : 0)
    )
      throw new Error('Switch the wallet to the requested network.');
    const addresses = [
      ...new Set([
        await enabled.getChangeAddress(),
        ...(await enabled.getUsedAddresses()),
        ...(await enabled.getUnusedAddresses()),
      ]),
    ].slice(0, 200);
    if (!active) return;
    connection = enabled;
    $('prepare').disabled = false;
    $('addresses').replaceChildren();
    for (const hex of addresses) {
      const option = document.createElement('option');
      option.value = option.textContent = bech32(hex);
      $('addresses').append(option);
    }
    if (!$('address').value) $('address').value = $('addresses').value;
    message('Choose the address to connect, then review the challenge.');
  });

$('wallet').onchange = () => {
  connection = undefined;
  $('prepare').disabled = true;
  $('address').value = '';
  $('addresses').replaceChildren();
  invalidate();
};
$('addresses').onchange = () => {
  $('address').value = $('addresses').value;
  invalidate();
};
$('address').oninput = invalidate;
$('prepare').onclick = () =>
  run(async () => {
    invalidate();
    challenge = await api('challenge', { address: $('address').value.trim() });
    if (!active) return;
    const payload = Uint8Array.from(challenge.payloadHex.match(/../g), (pair) =>
      parseInt(pair, 16),
    );
    const text = new TextDecoder().decode(payload);
    const contents = JSON.parse(text);
    if (
      contents.origin !== location.origin ||
      contents.purpose !== 'hydra-adapter/address-ownership/v1' ||
      contents.participantId !== request.participantId ||
      contents.address !== challenge.addressHex
    )
      throw new Error('Challenge does not match this service and session.');
    $('challenge').textContent =
      `Address: ${challenge.address}\n\n${JSON.stringify(contents, null, 2)}`;
    $('review').hidden = false;
    $('wallet-sign').disabled = !connection;
    message(
      'Review the address and session. Approve to sign this ownership message.',
    );
  });

$('approve').onchange = () => {
  $('methods').disabled = !active || busy || !$('approve').checked;
};

async function prove(action) {
  if (!challenge || !$('approve').checked) return;
  await run(async () => {
    try {
      const proof = await action();
      if (!active) return;
      await api('proof', proof);
      finish(
        'Address verified. This page is now inactive. Return to your agent and choose 3 to check address status.',
      );
    } finally {
      clearKey();
    }
  });
}

$('wallet-sign').onclick = () =>
  prove(async () => {
    if (!connection) throw new Error('Connect your wallet first.');
    const { signature, key } = await connection.signData(
      challenge.addressHex,
      challenge.payloadHex,
    );
    return { kind: 'wallet', signature, key };
  });

$('file-sign').onclick = () =>
  prove(async () => {
    const file = $('key-file').files[0];
    if (!file || file.size > 8192)
      throw new Error('Select a payment signing-key file smaller than 8 KiB.');
    const keyFile = await file.text();
    if (!active) throw new Error('Verification request ended.');
    return new Promise((resolve, reject) => {
      worker = new Worker(new URL('./worker.js', import.meta.url), {
        type: 'module',
      });
      worker.onmessage = ({ data }) => {
        clearKey();
        if (data.error) reject(new Error(data.error));
        else resolve(data.proof);
      };
      worker.onerror = () => {
        clearKey();
        reject(new Error('Signing worker failed.'));
      };
      worker.postMessage({
        operation: 'ownership',
        payloadHex: challenge.payloadHex,
        expectedSigner: challenge.paymentKeyHash,
        keyFile,
      });
      $('key-file').value = '';
    });
  });

$('cancel').onclick = async () => {
  try {
    await api('cancel', {});
    finish('Verification cancelled. Return to your agent to start again.');
  } catch (error) {
    if (active) message(error.message);
  }
};
window.addEventListener('pagehide', () => {
  active = false;
  clearKey();
  clearTimeout(expiry);
});

try {
  if (!window.isSecureContext)
    throw new Error('Open this page over HTTPS or localhost.');
  request = await api('request');
  CSL = await loadCsl();
  $('network').textContent = request.network;
  $('participant').textContent = request.participantId;
  $('expiry').textContent = new Date(request.expiresAt * 1000).toLocaleString();
  for (const [id, wallet] of Object.entries(window.cardano ?? {})) {
    if (typeof wallet?.enable !== 'function') continue;
    wallets.set(id, wallet);
    const option = document.createElement('option');
    option.value = id;
    option.textContent = wallet.name || id;
    $('wallet').append(option);
  }
  $('connect').disabled = wallets.size === 0;
  $('wallet-help').hidden = wallets.size > 0;
  $('controls').hidden = false;
  message('Choose Browser wallet or Cardano CLI key file to begin.');
  expiry = setTimeout(
    () => finish('Verification expired. Return to your agent to start again.'),
    Math.max(0, request.expiresAt * 1000 - Date.now()),
  );
} catch (error) {
  finish(error.message);
}
