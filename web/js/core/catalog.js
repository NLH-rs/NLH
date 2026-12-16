// Public sit-and-go tables always start full. A privately hosted tournament
// can start early, so project the smallest field that can actually play.
export function projectedField(config, entrants, lobby) {
  return lobby ? config.max_entrants : Math.max(config.min_entrants, entrants);
}

export function prizePool(item) {
  if (item.phase === 'cancelled') return 0n;
  if (item.phase !== 'registering') return BigInt(item.prize_pool);
  return BigInt(item.entry_fee) * BigInt(projectedField(item, item.entrants, item.lobby));
}

/** Apply non-network filters before deriving the network chips' facet counts. */
export function filterCatalog(items, { category, selectedCategory, query, searchText, network, selectedNetwork }) {
  const needle = query.toLowerCase();
  const filtered = items.filter(item =>
    (!selectedCategory || category(item) === selectedCategory) &&
    (!needle || searchText(item).toLowerCase().includes(needle)));
  const counts = new Map();
  for (const item of filtered) {
    const key = network(item);
    counts.set(key, (counts.get(key) ?? 0) + 1);
  }
  return {
    items: selectedNetwork === 'all' ? filtered : filtered.filter(item => network(item) === selectedNetwork),
    counts,
    total: filtered.length,
  };
}

// Keep the same anchors (including keyboard focus) when other games change.
// Signatures are local to the view, not serialized into DOM attributes.
export function ticketList(grid, create) {
  const document = grid.ownerDocument;
  let previous = new Map();
  return (items, signature) => {
    const next = new Map();
    const focused = grid.contains(document.activeElement) ? document.activeElement : null;
    if (!previous.size && items.length) grid.replaceChildren();
    for (const item of items) {
      const key = signature(item);
      const old = previous.get(item.id);
      const entry = old?.key === key ? old : { key, node: create(item) };
      next.set(item.id, entry);
      if (old && old !== entry) old.node.replaceWith(entry.node);
    }
    for (const [id, entry] of previous) if (!next.has(id)) entry.node.remove();
    let cursor = grid.firstChild;
    for (const [id, { node }] of next) {
      if (cursor !== node) grid.insertBefore(node, cursor);
      cursor = node.nextSibling;
      if (focused && previous.get(id)?.node === focused && document.activeElement !== node) node.focus({ preventScroll: true });
    }
    previous = next;
  };
}

/**
 * The account's running games. Games of the other money mode stay listed (a
 * seat is not a preference), flagged `other` and after the current mode's.
 */
export function runningGames(games, inCurrentMode) {
  const mark = (list) => (list ?? [])
    .map((game) => ({ ...game, other: !inCurrentMode(game.asset) }))
    .sort((a, b) => Number(a.other) - Number(b.other));
  const tables = mark(games?.tables), tournaments = mark(games?.tournaments);
  return { tables, tournaments, other: [...tables, ...tournaments].filter((game) => game.other).length };
}
