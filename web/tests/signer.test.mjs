import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import * as C from '@emurgo/cardano-serialization-lib-nodejs';
import {
  signKeyFile,
  mergeWalletWitnesses,
  describeTransaction,
  signOwnershipKeyFile,
} from '../src/signer.js';
const f = JSON.parse(
  readFileSync(new URL('../../tests/fixtures/signing.json', import.meta.url)),
);

test('ownership proofs support ordinary and extended CLI keys without returning secrets', () => {
  const hd = C.Bip32PrivateKey.from_bip39_entropy(
    new Uint8Array(16).fill(9),
    new Uint8Array(),
  );
  const payload = Buffer.from('hydra-adapter/address-ownership/v1 test nonce');
  const files = [
    f.cliKey,
    ...[
      ['5880', hd.to_128_xprv()],
      ['5860', hd.as_bytes()],
    ].map(([prefix, bytes]) => ({
      type: 'PaymentExtendedSigningKeyShelley_ed25519_bip32',
      cborHex: prefix + Buffer.from(bytes).toString('hex'),
    })),
  ];
  for (const [index, file] of files.entries()) {
    const expected =
      index === 0
        ? f.signerHashes[0]
        : hd.to_public().to_raw_key().hash().to_hex();
    const proof = signOwnershipKeyFile(
      C,
      payload.toString('hex'),
      JSON.stringify(file),
      expected,
    );
    assert.deepEqual(Object.keys(proof), ['kind', 'publicKey', 'signature']);
    assert.equal(proof.kind, 'keyFile');
    const publicKey = C.PublicKey.from_hex(proof.publicKey);
    const signature = C.Ed25519Signature.from_hex(proof.signature);
    assert.equal(publicKey.hash().to_hex(), expected);
    assert(publicKey.verify(payload, signature));
    assert(!publicKey.verify(Buffer.from('changed nonce'), signature));
    assert(!JSON.stringify(proof).includes(file.cborHex));
    signature.free();
    publicKey.free();
  }
  hd.free();
  assert.throws(
    () =>
      signOwnershipKeyFile(
        C,
        payload.toString('hex'),
        JSON.stringify(f.cliKey),
        f.signerHashes[1],
      ),
    /does not control/,
  );
});

function check(hex, before, expectedKeys) {
  const tx = C.FixedTransaction.from_hex(hex),
    original = C.FixedTransaction.from_hex(before);
  assert.deepEqual(tx.raw_body(), original.raw_body());
  assert.equal(
    tx.transaction_hash().to_hex(),
    original.transaction_hash().to_hex(),
  );
  const keys = tx.witness_set().vkeys();
  assert.equal(keys.len(), expectedKeys);
  for (let i = 0; i < keys.len(); i++) {
    const w = keys.get(i);
    assert(
      w
        .vkey()
        .public_key()
        .verify(tx.transaction_hash().to_bytes(), w.signature()),
    );
  }
}

test('CLI signing preserves an existing signature and the exact body', () => {
  const signed = signKeyFile(
    C,
    f.signedB,
    JSON.stringify(f.cliKey),
    f.signerHashes[0],
  );
  check(signed, f.signedB, 2);
});

test('extended CLI keys use the same public key as the HD wallet', () => {
  const key = C.Bip32PrivateKey.from_bip39_entropy(
    new Uint8Array(16).fill(7),
    new Uint8Array(),
  );
  for (const [prefix, bytes] of [
    ['5880', key.to_128_xprv()],
    ['5860', key.as_bytes()],
  ]) {
    const envelope = {
      type: 'PaymentExtendedSigningKeyShelley_ed25519_bip32',
      cborHex: prefix + Buffer.from(bytes).toString('hex'),
    };
    check(
      signKeyFile(
        C,
        f.cborHex,
        JSON.stringify(envelope),
        key.to_public().to_raw_key().hash().to_hex(),
      ),
      f.cborHex,
      1,
    );
  }
});

test('wrong key and malformed or unsupported key files are rejected', () => {
  assert.throws(
    () =>
      signKeyFile(C, f.cborHex, JSON.stringify(f.cliKey), f.signerHashes[1]),
    /does not match/,
  );
  for (const file of [
    'not json',
    '{}',
    JSON.stringify({
      ...f.cliKey,
      type: 'PaymentVerificationKeyShelley_ed25519',
    }),
    JSON.stringify({ ...f.cliKey, cborHex: '5840' + '01'.repeat(32) }),
  ]) {
    assert.throws(() => signKeyFile(C, f.cborHex, file, f.signerHashes[0]));
  }
});

test('CIP-30 witness set is merged without replacing original witnesses', () => {
  const walletReply = C.FixedTransaction.from_hex(f.signedA)
    .witness_set()
    .to_hex();
  check(
    mergeWalletWitnesses(C, f.signedB, walletReply, f.signerHashes[0]),
    f.signedB,
    2,
  );
  assert.throws(
    () => mergeWalletWitnesses(C, f.cborHex, walletReply, f.signerHashes[1]),
    /did not sign/,
  );
});

test('review shows addresses and exact amounts from CBOR', () => {
  const review = describeTransaction(C, f.cborHex);
  assert.equal(review.fee, '0');
  assert.match(review.outputs, /addr_test/);
  assert.match(review.outputs, /5000000/);
  assert.deepEqual(review.networks, [0]);
});
