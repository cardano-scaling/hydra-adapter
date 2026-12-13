import { loadCsl, signKeyFile } from './signer.js';
self.onmessage = async ({ data }) => {
  try {
    const CSL = await loadCsl();
    const cborHex = signKeyFile(
      CSL,
      data.cborHex,
      data.keyFile,
      data.expectedSigner,
    );
    self.postMessage({ cborHex });
  } catch {
    // Never send raw library errors that might contain key material.
    self.postMessage({
      error:
        'Could not sign. Check the payment-key file type and expected signer.',
    });
  } finally {
    self.close();
  }
};
