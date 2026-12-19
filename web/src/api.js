// HTTP transport shared by the identity and signing pages. Page state stays
// with the caller; an expired capability is reported through onEnded.
export function createApi(baseUrl, onEnded, fetchRequest = fetch) {
  return async function request(path, options) {
    const response = await fetchRequest(new URL(path, baseUrl), {
      cache: 'no-store',
      ...options,
    });
    const data = await response.json();
    if (response.status === 404 || response.status === 410) onEnded();
    if (!response.ok) throw new Error(data.error || 'Request failed.');
    return data;
  };
}

export function postJson(data) {
  return {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(data),
  };
}
