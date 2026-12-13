import { defineConfig } from 'vite'
import { svelte } from '@sveltejs/vite-plugin-svelte'

const local = {
  host: '127.0.0.1',
  strictPort: true,
  proxy: { '/api/': 'http://127.0.0.1:8787' },
}

export default defineConfig({ plugins: [svelte()], server: local, preview: local })
