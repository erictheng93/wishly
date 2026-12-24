import { fileURLToPath } from 'node:url'
import vue from '@vitejs/plugin-vue'
import { defineConfig } from 'vitest/config'
import baseline from './tests/coverage-baseline.json' with { type: 'json' }

export default defineConfig({
  // define 只能把 import.meta.server 換成常值；要讓測試切換 SSR 分支得自己改寫
  plugins: [vue(), { name: 'import-meta-server', enforce: 'pre', transform: (code, id) => id.includes('/app/') && code.includes('import.meta.server') ? { code: code.replaceAll('import.meta.server', '(globalThis.__SERVER__===true)'), map: null } : undefined }],
  resolve: { alias: { '~': fileURLToPath(new URL('./app', import.meta.url)) } },
  define: { 'import.meta.client': true, __NATIVE__: 'globalThis.__NATIVE__ === true' },
  test: {
    include: ['tests/**/*.test.ts'],
    setupFiles: ['tests/setup.ts'],
    coverage: {
      provider: 'v8',
      include: ['app/composables/**/*.ts', 'app/utils/**/*.ts', 'app/components/**/*.vue'],
      reporter: ['text', 'json-summary', 'lcov'],
      thresholds: baseline.thresholds,
    },
  },
})
