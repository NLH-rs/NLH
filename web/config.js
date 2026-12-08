// API origin. Production is https://api.nlhe.top; open the site once with
// `?api=http://127.0.0.1:18080` to point it elsewhere (kept in localStorage,
// `?api=` with an empty value resets it).

const PRODUCTION = 'https://api.nlhe.top';
const KEY = 'nlh.api';

function resolve() {
  try {
    const query = new URLSearchParams(location.search);
    const param = query.get('api');
    if (param !== null) {
      // The choice is kept in storage: keep it out of the address, which is shared and indexed.
      query.delete('api');
      const search = query.toString();
      history.replaceState(null, '', location.pathname + (search ? `?${search}` : '') + location.hash);
    }
    if (param === '') {
      localStorage.removeItem(KEY);
    } else if (param !== null) {
      const url = new URL(param);
      if (url.protocol === 'http:' || url.protocol === 'https:') {
        localStorage.setItem(KEY, url.origin);
      }
    }
    return localStorage.getItem(KEY) ?? PRODUCTION;
  } catch {
    return PRODUCTION;
  }
}

export const API_ORIGIN = resolve();
