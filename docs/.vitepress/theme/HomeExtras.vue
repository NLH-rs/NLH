<script setup lang="ts">
import { withBase } from 'vitepress'
</script>

<template>
  <section class="home-extra" aria-labelledby="quick">
    <h2 id="quick">docker run in 30 seconds</h2>
    <p class="lead">Play-money works out of the box, with no chain and no keys. Add ETH or ERC-20 assets when you are ready.</p>
    <div class="language-sh"><pre><code>docker run -d --name nlh -p 8080:8080 \
  -v nlh-data:/data ghcr.io/nlh-rs/nlh:0.4.1

curl -s localhost:8080/healthz
curl -s -X POST localhost:8080/v1/accounts \
  -H 'content-type: application/json' -d '{"name":"alice"}'</code></pre></div>
    <p>See <a :href="withBase('/guide/getting-started')">Getting started</a> for the binary, <code>cargo install</code> and first requests.</p>
  </section>

  <section class="home-extra" aria-labelledby="arch">
    <h2 id="arch">Architecture</h2>
    <p class="lead">nlh never holds deposit keys. Payroof watches deposit addresses and tells nlh by signed webhook; withdrawals are signed by nlh's own hot wallet.</p>
    <svg class="arch" viewBox="0 0 900 250" role="img"
         aria-label="Players call the nlh HTTP API. nlh allocates deposit addresses at Payroof, which watches the EVM chain and sends signed webhooks back to nlh. nlh's payout worker signs and broadcasts withdrawals directly to the EVM chain.">
      <defs>
        <marker id="ah" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse">
          <path d="M0 0L10 5L0 10z" class="head" />
        </marker>
      </defs>
      <rect class="box" x="10" y="60" width="150" height="70" rx="10" />
      <text x="85" y="92" text-anchor="middle">Players</text>
      <text x="85" y="112" text-anchor="middle" class="sub">bots, clients, UIs</text>

      <rect class="box box-nlh" x="260" y="40" width="170" height="110" rx="10" />
      <text x="345" y="80" text-anchor="middle" font-weight="700">nlh</text>
      <text x="345" y="102" text-anchor="middle" class="sub">tables, MTTs, ledger</text>
      <text x="345" y="120" text-anchor="middle" class="sub">SQLite, payout worker</text>

      <rect class="box" x="530" y="60" width="150" height="70" rx="10" />
      <text x="605" y="92" text-anchor="middle">Payroof</text>
      <text x="605" y="112" text-anchor="middle" class="sub">watch-only</text>

      <rect class="box" x="740" y="60" width="150" height="70" rx="10" />
      <text x="815" y="92" text-anchor="middle">EVM chain</text>
      <text x="815" y="112" text-anchor="middle" class="sub">ETH, ERC-20</text>

      <path class="line" d="M160 95H258" marker-start="url(#ah)" marker-end="url(#ah)" />
      <text class="lbl" x="209" y="85" text-anchor="middle">HTTP</text>
      <path class="line" d="M430 80H528" marker-end="url(#ah)" />
      <text class="lbl" x="479" y="70" text-anchor="middle">allocate</text>
      <path class="line dash" d="M528 112H430" marker-end="url(#ah)" />
      <text class="lbl" x="479" y="130" text-anchor="middle">webhook</text>
      <path class="line" d="M680 95H738" marker-start="url(#ah)" />
      <text class="lbl" x="709" y="85" text-anchor="middle">watch</text>
      <path class="line" d="M345 150V215H815V132" marker-end="url(#ah)" />
      <text class="lbl" x="580" y="235" text-anchor="middle">payout: signed tx broadcast by nlh</text>
    </svg>
  </section>
</template>
