import {
  loadCsl,
  mergeWalletWitnesses,
  describeTransaction,
} from './signer.js';
const $ = (id) => document.getElementById(id);
const wallets = new Map();
let request;
let CSL;
let worker;
let active = true;
let busy = false;
let expiry;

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
  $('controls').hidden = true;
  message(text);
}

async function api(path, options) {
  const response = await fetch(new URL(path, location.href), {
    cache: 'no-store',
    ...options,
  });
  const data = await response.json();
  if (response.status === 410 || response.status === 404)
    finish('This signing request has ended.');
  if (!response.ok) throw new Error(data.error || 'Request failed.');
  return data;
}

async function sign(action) {
  if (!active || busy || !$('approve').checked) return;
  busy = true;
  $('methods').disabled = true;
  try {
    request = await api('request');
    const cborHex = await action();
    if (!active) return;
    await api('request', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ cborHex }),
    });
    finish(
      'Signature accepted. This signing page is now inactive. Your agent can check submission and confirmation. You can close this tab.',
    );
  } catch (error) {
    message(
      error.message ||
        'Signing was not completed. Check the request status with your agent before retrying.',
    );
  } finally {
    clearKey();
    busy = false;
    $('methods').disabled = !active || !$('approve').checked;
  }
}

$('approve').onchange = () => {
  $('methods').disabled = !active || busy || !$('approve').checked;
};
$('file-sign').onclick = () =>
  sign(async () => {
    const file = $('key-file').files[0];
    if (!file || file.size > 8192)
      throw new Error('Select a payment signing-key file smaller than 8 KiB.');
    const keyFile = await file.text();
    if (!active) throw new Error('Signing request ended.');
    return new Promise((resolve, reject) => {
      worker = new Worker(new URL('./worker.js', import.meta.url), {
        type: 'module',
      });
      worker.onmessage = ({ data }) => {
        clearKey();
        if (data.error) reject(new Error(data.error));
        else resolve(data.cborHex);
      };
      worker.onerror = () => {
        clearKey();
        reject(new Error('Signing worker failed.'));
      };
      worker.postMessage({
        cborHex: request.cborHex,
        expectedSigner: request.expectedSigner,
        keyFile,
      });
      $('key-file').value = '';
    });
  });
$('wallet-sign').onclick = () =>
  sign(async () => {
    const wallet = wallets.get($('wallet').value);
    if (!wallet) throw new Error('Select a browser wallet.');
    const connection = await wallet.enable();
    if (
      (await connection.getNetworkId()) !==
      (request.network === 'mainnet' ? 1 : 0)
    )
      throw new Error('Switch your wallet to the requested network.');
    if (!active) throw new Error('Signing request ended.');
    const witnesses = await connection.signTx(request.cborHex, true);
    return mergeWalletWitnesses(
      CSL,
      request.cborHex,
      witnesses,
      request.expectedSigner,
    );
  });
$('cancel').onclick = async () => {
  try {
    await api('cancel', { method: 'POST' });
    finish('Signing request cancelled.');
  } catch (error) {
    message(error.message);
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
  const summary = describeTransaction(CSL, request.cborHex);
  if (summary.txId !== request.txId)
    throw new Error('Transaction ID mismatch.');
  if (
    summary.networks.some(
      (id) => id !== (request.network === 'mainnet' ? 1 : 0),
    )
  )
    throw new Error('Output network mismatch.');
  $('destination').textContent =
    request.target.layer === 'l1'
      ? 'Cardano L1'
      : `Hydra L2 · ${request.target.headId}`;
  $('network').textContent = request.network;
  $('txid').textContent = request.txId;
  $('signer').textContent = request.expectedSigner;
  $('fee').textContent = `${summary.fee} lovelace`;
  $('expiry').textContent = new Date(request.expiresAt * 1000).toLocaleString();
  $('body').textContent = summary.fullBody;
  $('outputs').textContent = summary.outputs;
  for (const [key, wallet] of Object.entries(window.cardano ?? {})) {
    if (typeof wallet?.enable !== 'function') continue;
    wallets.set(key, wallet);
    const option = document.createElement('option');
    option.value = key;
    option.textContent = wallet.name || key;
    $('wallet').append(option);
  }
  $('wallet-sign').disabled = wallets.size === 0;
  $('review').hidden = false;
  $('controls').hidden = false;
  message(
    wallets.size
      ? 'Review the transaction, then choose a signing method.'
      : 'Review the transaction. No browser wallet was detected; key-file signing is available.',
  );
  expiry = setTimeout(
    () => finish('The signing deadline passed.'),
    Math.max(0, request.expiresAt * 1000 - Date.now()),
  );
} catch (error) {
  finish(error.message);
}
