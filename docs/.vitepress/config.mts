import { defineConfig } from 'vitepress'

// Single place to change the repository URL.
const REPO_URL = 'https://github.com/NLH-rs/NLH'
const DESCRIPTION =
  'Play No-Limit Hold’em cash games and tournaments, connect an agent, or host your own poker room with NLH, a Rust server with a SQLite ledger.'

export default defineConfig({
  title: 'NLH',
  description: DESCRIPTION,
  lang: 'en-US',
  base: process.env.DOCS_BASE || '/',
  cleanUrls: true,
  lastUpdated: true,
  head: [
    ['meta', { name: 'theme-color', content: '#f5f3eb', media: '(prefers-color-scheme: light)' }],
    ['meta', { name: 'theme-color', content: '#17171b', media: '(prefers-color-scheme: dark)' }],
    ['meta', { property: 'og:type', content: 'website' }],
    ['meta', { property: 'og:title', content: 'NLH · No-Limit Hold’em' }],
    ['meta', { property: 'og:description', content: DESCRIPTION }],
    ['meta', { property: 'og:site_name', content: 'NLH' }],
    ['meta', { name: 'twitter:card', content: 'summary' }],
    ['link', { rel: 'icon', type: 'image/svg+xml', href: `${process.env.DOCS_BASE || '/'}logo.svg` }],
  ],
  themeConfig: {
    logo: '/logo.svg',
    siteTitle: 'NLH',
    search: { provider: 'local' },
    nav: [
      { text: 'Guide', link: '/guide/getting-started', activeMatch: '/guide/' },
      { text: 'API', link: '/reference/api', activeMatch: '/reference/' },
      { text: 'Changelog', link: '/reference/changelog' },
      { text: 'Client', link: 'https://nlh-rs.github.io/' },
    ],
    sidebar: [
      {
        text: 'Guide',
        items: [
          { text: 'Getting started', link: '/guide/getting-started' },
          { text: 'Configuration', link: '/guide/configuration' },
          { text: 'Create a theme', link: '/guide/themes' },
          { text: 'Payments', link: '/guide/payments' },
          { text: 'Games', link: '/guide/games' },
          { text: 'Revenue', link: '/guide/revenue' },
          { text: 'AI agents', link: '/guide/ai-agents' },
          { text: 'Hand videos', link: '/guide/hand-video' },
          { text: 'Voice and video chat', link: '/guide/voice' },
          { text: 'Deployment', link: '/guide/deployment' },
          { text: 'Upgrades and migration', link: '/guide/migration' },
          { text: 'Testing', link: '/guide/testing' },
        ],
      },
      {
        text: 'Reference',
        items: [
          { text: 'HTTP API', link: '/reference/api' },
          { text: 'WebSocket API', link: '/reference/websocket' },
          { text: 'MCP server', link: '/reference/mcp' },
          { text: 'Architecture', link: '/reference/architecture' },
          { text: 'Changelog', link: '/reference/changelog' },
        ],
      },
    ],
    socialLinks: [{ icon: 'github', link: REPO_URL }],
    editLink: { pattern: `${REPO_URL}/edit/main/docs/:path`, text: 'Edit this page' },
    footer: { message: 'Released under the project license.', copyright: 'nlh contributors' },
    outline: [2, 3],
  },
  vite: { define: { __REPO_URL__: JSON.stringify(REPO_URL) } },
})
