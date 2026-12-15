export function promptDefaults(symbols, playSymbol = null) {
  if (playSymbol && symbols.includes(playSymbol)) return { symbol: playSymbol, limit: '1000' };
  return symbols.includes('USDC') ? { symbol: 'USDC', limit: '10' } : { symbol: symbols[0], limit: '' };
}

// Display addresses only. Never carry page credentials, query strings or hashes.
export function promptAddresses(web, api, invitation) {
  const suffix = invitation ? `?${invitation}` : '';
  return {
    skill: `${new URL(web).host}/skill.md${suffix}`,
    mcp: `${new URL(api).host}/mcp${suffix}`,
  };
}

export function playPrompt(t, addresses, { token, limit } = {}) {
  const play = limit ? `/goal ${t('agents.goal', { ...addresses, limit })}` : t('agents.play', addresses);
  return token ? `${play} ${t('agents.bearer', { token })}` : play;
}
