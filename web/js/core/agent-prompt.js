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
