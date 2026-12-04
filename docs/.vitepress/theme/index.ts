import DefaultTheme from 'vitepress/theme'
import type { Theme } from 'vitepress'
import HomeExtras from './HomeExtras.vue'
import HeroVisual from './HeroVisual.vue'
import { h } from 'vue'
import './custom.css'

export default {
  extends: DefaultTheme,
  Layout() {
    return h(DefaultTheme.Layout, null, {
      'home-hero-image': () => h(HeroVisual),
      'home-features-after': () => h(HomeExtras),
    })
  },
} satisfies Theme
