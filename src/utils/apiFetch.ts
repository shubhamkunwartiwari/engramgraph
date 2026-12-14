/**
 * Attaches an optional locally stored bearer token to same-origin /api and /mcp requests
 * when the server configures ENGRAM_API_TOKEN, without overriding window.fetch.
 */
const TOKEN_KEY = 'engram_api_token';

function readToken(): string {
  try {
    return localStorage.getItem(TOKEN_KEY) || '';
  } catch {
    return '';
  }
}

export async function apiFetch(input: RequestInfo | URL, init: RequestInit = {}): Promise<Response> {
  const nativeFetch = globalThis.fetch.bind(globalThis);
  const url = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
  const isSameOriginApi =
    url.startsWith('/api/') ||
    url.startsWith('/mcp') ||
    (typeof window !== 'undefined' &&
      (url.startsWith(`${window.location.origin}/api/`) ||
        url.startsWith(`${window.location.origin}/mcp`)));

  if (!isSameOriginApi) {
    return nativeFetch(input, init);
  }

  const send = (token: string) => {
    const headers = new Headers(init.headers);
    if (token && !headers.has('Authorization')) {
      headers.set('Authorization', `Bearer ${token}`);
    }
    return nativeFetch(input, { ...init, headers });
  };

  let res = await send(readToken());
  if (res.status === 401 && typeof window !== 'undefined') {
    const entered = window.prompt('This EngramGraph server requires an API token for changes:');
    if (entered && entered.trim()) {
      const cleaned = entered.trim();
      try {
        localStorage.setItem(TOKEN_KEY, cleaned);
      } catch {
        /* storage unavailable: token is used for this request only */
      }
      res = await send(cleaned);
    }
  }
  return res;
}
