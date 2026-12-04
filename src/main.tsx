import {createRoot} from 'react-dom/client';
import App from './App.tsx';
import './index.css';

/**
 * The API requires a bearer token for state-changing requests when the server sets ENGRAM_API_TOKEN.
 * Attach a locally stored token to same-origin /api calls and ask for one if the server answers 401.
 */
const TOKEN_KEY = 'engram_api_token';
const nativeFetch = window.fetch.bind(window);

function readToken(): string {
  try {
    return localStorage.getItem(TOKEN_KEY) || '';
  } catch {
    return '';
  }
}

window.fetch = async (input: RequestInfo | URL, init: RequestInit = {}) => {
  const url = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
  const isApi = url.startsWith('/api/') || url.startsWith(`${window.location.origin}/api/`);
  if (!isApi) return nativeFetch(input, init);

  const send = (token: string) => {
    const headers = new Headers(init.headers);
    if (token && !headers.has('Authorization')) headers.set('Authorization', `Bearer ${token}`);
    return nativeFetch(input, { ...init, headers });
  };

  let res = await send(readToken());
  if (res.status === 401) {
    const entered = window.prompt('This EngramGraph server requires an API token for changes:');
    if (entered) {
      try {
        localStorage.setItem(TOKEN_KEY, entered.trim());
      } catch {
        /* storage unavailable: token is used for this request only */
      }
      res = await send(entered.trim());
    }
  }
  return res;
};

createRoot(document.getElementById('root')!).render(<App />);
