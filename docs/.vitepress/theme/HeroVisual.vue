<template>
  <svg class="hero-visual" viewBox="0 0 360 300" role="img"
       aria-label="Illustration: two hole cards, ace of spades and king of hearts, beside a stack of poker chips on green felt">
    <ellipse cx="180" cy="160" rx="170" ry="120" class="felt" />
    <ellipse cx="180" cy="160" rx="150" ry="102" fill="none" stroke="#e5b84b" stroke-width="2" stroke-dasharray="3 6" opacity=".8" />
    <g transform="translate(95 60) rotate(-10 45 65)">
      <rect class="card" width="90" height="130" rx="8" stroke-width="2" />
      <text x="10" y="28" font-size="24" font-weight="700" font-family="Georgia, serif" class="ink-black">A</text>
      <text x="45" y="95" text-anchor="middle" font-size="56" class="ink-black">&#9824;</text>
    </g>
    <g transform="translate(150 66) rotate(8 45 65)">
      <rect class="card" width="90" height="130" rx="8" stroke-width="2" />
      <text x="10" y="28" font-size="24" font-weight="700" font-family="Georgia, serif" class="ink-red">K</text>
      <text x="45" y="95" text-anchor="middle" font-size="56" class="ink-red">&#9829;</text>
    </g>
    <g v-for="(y, i) in [232, 222, 212, 202]" :key="i">
      <ellipse cx="280" :cy="y" rx="30" ry="10" fill="#e5b84b" stroke="#8a6a12" stroke-width="2" />
      <ellipse cx="280" :cy="y" rx="20" ry="6" fill="none" stroke="#fff" stroke-width="2" stroke-dasharray="5 4" />
    </g>
    <g v-for="(y, i) in [240, 230, 220]" :key="'b'+i">
      <ellipse cx="82" :cy="y" rx="26" ry="9" fill="#c62828" stroke="#7f1717" stroke-width="2" />
      <ellipse cx="82" :cy="y" rx="17" ry="5" fill="none" stroke="#fff" stroke-width="2" stroke-dasharray="4 4" />
    </g>
  </svg>
</template>
