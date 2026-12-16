// One invitation per tab, consumed on sign-up or sign-in. No tracking cookie.
const KEY = 'nlh.invitation';

export function playerNumber(search) {
  if (!/^\?[1-9]\d{0,15}$/.test(search)) return null;
  const value = Number(search.slice(1));
  return Number.isSafeInteger(value) ? value : null;
}

export function invitationLink(origin, path, number) {
  const url = new URL(path, origin);
  url.search = number ? `?${number}` : '';
  url.hash = '';
  return url.href;
}

export let invitedBy = null;

export function captureInvitation(search) {
  invitedBy = playerNumber(search);
  try {
    if (invitedBy) sessionStorage.setItem(KEY, String(invitedBy));
    else invitedBy = playerNumber(`?${sessionStorage.getItem(KEY)}`);
  } catch { /* In-memory attribution still works without storage. */ }
}

export function clearInvitation() {
  invitedBy = null;
  try {
    sessionStorage.removeItem(KEY);
  } catch { /* Storage unavailable. */ }
}
