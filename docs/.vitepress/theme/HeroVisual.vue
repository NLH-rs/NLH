<script setup lang="ts">
// Use the same Lucky artwork as the web room rather than maintaining a second illustration.
import lucky from '../../../web/art/lucky.svg?inline'
</script>

<template>
  <div class="hero-visual" aria-hidden="true">
    <span class="hero-label">♠ &nbsp; THE POKER ROOM</span>
    <img :src="lucky" alt="" width="440" height="204">
  </div>
</template>
