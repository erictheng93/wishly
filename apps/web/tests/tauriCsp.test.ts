import { expect, it } from 'vitest'
import prod from '../src-tauri/tauri.conf.json'
import dev from '../src-tauri/tauri.dev.conf.json'

const csp = (c: { app: { security: { csp: string } } }) => Object.fromEntries(c.app.security.csp.split(';').map((d) => { const [k, ...v] = d.trim().split(/\s+/); return [k, v] }))

it.each([['prod', prod], ['dev', dev]])('%s CSP 放行 presigned 直傳與 Turnstile', (_, c) => {
  const p = csp(c)
  expect(p['connect-src']).toContain('https://*.r2.cloudflarestorage.com')
  expect(p['script-src']).toEqual(["'self'", 'https://challenges.cloudflare.com'])
  expect(p['frame-src']).toEqual(['https://challenges.cloudflare.com'])
})

it('localhost（MinIO）只出現在 dev', () => {
  expect(csp(dev)['connect-src']).toContain('http://localhost:9000')
  expect(csp(dev)['img-src']).toContain('http://localhost:9000')
  expect(prod.app.security.csp).not.toContain('localhost:9000')
})
