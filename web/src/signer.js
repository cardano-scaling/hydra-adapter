export function populateWallets(select) {
  const wallets = new Map();
  for (const [id, wallet] of Object.entries(window.cardano ?? {})) {
    if (typeof wallet?.enable !== 'function') continue;
    wallets.set(id, wallet);
    select.append(new Option(wallet.name || id, id));
  }
  return wallets;
}

let initialization;

export function loadCsl() {
  initialization ??= (async () => {
    const CSL = await import('./csl.js');
    const response = await fetch(new URL('./csl.wasm', import.meta.url));
    if (!response.ok) throw new Error('Signing session has ended.');
    const { instance } = await WebAssembly.instantiate(
      await response.arrayBuffer(),
      {
        './cardano_serialization_lib_bg.js': CSL,
      },
    );
    CSL.__wbg_set_wasm(instance.exports);
    return CSL;
  })();
  return initialization;
}

function resources(action) {
  const owned = [];
  const keep = (value) => {
    if (value) owned.push(value);
    return value;
  };
  try {
    return action(keep);
  } finally {
    for (const item of owned.reverse()) item.free();
  }
}

function cliKey(CSL, text, keep) {
  let envelope;
  try {
    envelope = JSON.parse(text);
  } catch {
    throw new Error('Select a Cardano CLI signing-key JSON file.');
  }
  const ordinary = envelope.type === 'PaymentSigningKeyShelley_ed25519';
  const extended =
    envelope.type === 'PaymentExtendedSigningKeyShelley_ed25519_bip32';
  if (!ordinary && !extended)
    throw new Error(
      'Unsupported key type. Select a payment signing key, not a verification key or wallet backup.',
    );
  const match = /^58([0-9a-f]{2})([0-9a-f]+)$/i.exec(envelope.cborHex ?? '');
  if (!match || match[2].length !== parseInt(match[1], 16) * 2)
    throw new Error('Invalid signing-key envelope.');
  const bytes = Uint8Array.from(match[2].match(/../g), (pair) =>
    parseInt(pair, 16),
  );
  try {
    if (ordinary && bytes.length === 32)
      return keep(CSL.PrivateKey.from_normal_bytes(bytes));
    if (extended && bytes.length === 128)
      return keep(keep(CSL.Bip32PrivateKey.from_128_xprv(bytes)).to_raw_key());
    if (extended && bytes.length === 96)
      return keep(keep(CSL.Bip32PrivateKey.from_bytes(bytes)).to_raw_key());
    throw new Error('Signing-key type and byte length do not match.');
  } finally {
    bytes.fill(0);
  }
}

export function signKeyFile(CSL, cbor, text, expectedSigner) {
  return resources((keep) => {
    const key = cliKey(CSL, text, keep);
    const hash = keep(keep(key.to_public()).hash()).to_hex();
    if (hash !== expectedSigner)
      throw new Error('This key does not match the requested signer.');
    const tx = keep(CSL.FixedTransaction.from_hex(cbor));
    tx.sign_and_add_vkey_signature(key);
    return tx.to_hex();
  });
}

export function signOwnershipKeyFile(CSL, payloadHex, text, expectedSigner) {
  if (!/^(?:[0-9a-f]{2})+$/i.test(payloadHex) || payloadHex.length > 16384)
    throw new Error('Invalid ownership challenge.');
  return resources((keep) => {
    const key = cliKey(CSL, text, keep);
    const publicKey = keep(key.to_public());
    if (keep(publicKey.hash()).to_hex() !== expectedSigner)
      throw new Error('This key does not control the selected address.');
    const payload = Uint8Array.from(payloadHex.match(/../g), (pair) =>
      parseInt(pair, 16),
    );
    return {
      kind: 'keyFile',
      publicKey: publicKey.to_hex(),
      signature: keep(key.sign(payload)).to_hex(),
    };
  });
}

export function mergeWalletWitnesses(CSL, cbor, witnessesHex, expectedSigner) {
  return resources((keep) => {
    const tx = keep(CSL.FixedTransaction.from_hex(cbor));
    const witnesses = keep(CSL.TransactionWitnessSet.from_hex(witnessesHex));
    const keys = keep(witnesses.vkeys());
    if (!keys)
      throw new Error('The wallet returned no payment-key signatures.');
    let matched = false;
    for (let i = 0; i < keys.len(); i++) {
      const witness = keep(keys.get(i));
      const publicKey = keep(keep(witness.vkey()).public_key());
      const keyHash = keep(publicKey.hash()).to_hex();
      // Only add the requested witness; other scripts/witnesses stay as prepared.
      if (keyHash === expectedSigner) {
        if (
          !publicKey.verify(
            keep(tx.transaction_hash()).to_bytes(),
            keep(witness.signature()),
          )
        ) {
          throw new Error('The wallet returned an invalid signature.');
        }
        tx.add_vkey_witness(witness);
        matched = true;
      }
    }
    if (!matched)
      throw new Error(
        'The connected wallet did not sign with the requested key.',
      );
    return tx.to_hex();
  });
}

export function describeTransaction(CSL, cbor) {
  return resources((keep) => {
    const tx = keep(CSL.FixedTransaction.from_hex(cbor));
    const body = keep(tx.body());
    const outputs = keep(body.outputs());
    const lines = [];
    const networks = [];
    for (let i = 0; i < outputs.len(); i++) {
      const output = keep(outputs.get(i));
      const address = keep(output.address());
      networks.push(address.network_id());
      lines.push(`${address.to_bech32()}\n${keep(output.amount()).to_json()}`);
    }
    return {
      txId: keep(tx.transaction_hash()).to_hex(),
      fee: keep(body.fee()).to_str(),
      outputs: lines.join('\n\n'),
      networks,
      fullBody: body.to_json(),
    };
  });
}
