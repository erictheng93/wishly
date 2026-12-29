import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { describe, expect, it } from 'vitest'
import { CATEGORIES, COUNTIES, HAZARDS, URGENCIES, inTaiwan, mapsUrl, taipeiToday, topUrgency } from '../app/utils/relief'

describe('relief utils', () => {
  it('縣市共 22 筆且用「臺」', () => {
    expect(COUNTIES.length).toBe(22)
    expect(COUNTIES.some(c => c.includes('台'))).toBe(false)
  })
  it('mapsUrl 編碼地址', () => {
    expect(mapsUrl('臺北市 中正路 1&2號')).toBe('https://www.google.com/maps/search/?api=1&query=' + encodeURIComponent('臺北市 中正路 1&2號'))
  })
  it('taipeiToday 為 YYYY-MM-DD', () => {
    expect(taipeiToday()).toMatch(/^\d{4}-\d{2}-\d{2}$/)
  })
  it('topUrgency 取數量大於 0 的最高級', () => {
    const n = { critical: 0, high: 0, medium: 0, low: 0 }
    expect(topUrgency({ critical: 1, high: 2, medium: 3, low: 4 })).toBe('critical')
    expect(topUrgency({ ...n, high: 1, low: 4 })).toBe('high')
    expect(topUrgency({ ...n, medium: 1, low: 1 })).toBe('medium')
    expect(topUrgency({ ...n, low: 1 })).toBe('low')
    expect(topUrgency(n)).toBe('none')
  })
  it('inTaiwan 含離島、不含國外', () => {
    for (const [lat, lng] of [[23.98, 121.6], [24.43, 118.32], [26.16, 119.95]] as const) expect(inTaiwan({ lat, lng })).toBe(true)
    expect(inTaiwan({ lat: 35.68, lng: 139.76 })).toBe(false)
  })
})

describe('救災值的 i18n 標籤', () => {
  const groups = { hazard: HAZARDS, category: CATEGORIES, urgency: URGENCIES, siteStatus: ['active', 'paused', 'closed'] }
  for (const loc of ['zh-Hant', 'zh-Hans', 'en', 'vi', 'id']) {
    it(`${loc} 每個值都有字串標籤`, () => {
      const r = JSON.parse(readFileSync(fileURLToPath(new URL(`../i18n/locales/${loc}/org.json`, import.meta.url)), 'utf8')).org.relief
      for (const [g, vals] of Object.entries(groups)) for (const v of vals) expect(typeof r[g][v], `${g}.${v}`).toBe('string')
      for (const k of ['categoryLabel', 'urgencyLabel', 'siteStatusLabel']) expect(typeof r[k]).toBe('string')
    })
  }
})
