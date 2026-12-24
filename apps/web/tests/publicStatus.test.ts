import { afterEach, expect, it, vi } from 'vitest'
import { fetchPublicStatus } from '../app/composables/useSysStatus'

afterEach(() => vi.unstubAllGlobals())

it('SSR 每次都重抓，不沿用上一個請求（含失敗）的結果', async () => {
  const fetch = vi.fn().mockRejectedValueOnce(new Error('down')).mockResolvedValue({ orgs_enabled: true })
  vi.stubGlobal('$fetch', fetch)
  vi.stubGlobal('__SERVER__', true)
  await expect(fetchPublicStatus('http://api')).rejects.toThrow('down')
  await expect(fetchPublicStatus('http://api')).resolves.toEqual({ orgs_enabled: true })
  expect(fetch).toHaveBeenCalledTimes(2)
})
