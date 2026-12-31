import { describe, expect, it } from 'vitest'
import { MAPS_BASE, mapStyle, nlscLayer, PMTILES_FILE, type MapTiles } from '../app/utils/mapStyle'

describe('mapStyle', () => {
  it('中文用灰階底圖，其他語系用英文底圖', () => {
    expect(['zh-Hant', 'zh-Hans', 'en', 'vi', 'id'].map(nlscLayer)).toEqual(['EMAP01', 'EMAP01', 'EMAP8', 'EMAP8', 'EMAP8'])
  })
  it('nlsc：WMTS 點陣圖磚與標示；不認得的值一律當 nlsc', async () => {
    for (const tiles of ['nlsc', '', 'xyz'] as MapTiles[]) {
      const s = await mapStyle(tiles, 'en'), src = s.sources.nlsc
      expect(src).toMatchObject({ type: 'raster', tileSize: 256, maxzoom: 19, tiles: ['https://wmts.nlsc.gov.tw/wmts/EMAP8/default/GoogleMapsCompatible/{z}/{y}/{x}'] })
      expect((src as any).attribution).toContain('內政部國土測繪中心')
      expect(s.layers).toMatchObject([{ type: 'raster', paint: { 'raster-saturation': -1 } }]) // 英文底圖也呈灰階
    }
  })
  it('pmtiles：來源、字型、sprite、標示與地名語言', async () => {
    const s = await mapStyle('pmtiles', 'vi')
    const src = Object.values(s.sources)[0] as any
    expect(src).toMatchObject({ type: 'vector', url: `pmtiles://${MAPS_BASE}/${PMTILES_FILE}` })
    expect(src.attribution).toMatch(/openstreetmap\.org.*protomaps\.com/s)
    expect(s.glyphs).toBe(`${MAPS_BASE}/fonts/{fontstack}/{range}.pbf`)
    expect(s.sprite).toBe(`${MAPS_BASE}/sprites/v4/white`)
    expect(JSON.stringify(s.layers)).toContain('name:vi')
    expect(s.layers[0]).toMatchObject({ type: 'background', paint: { 'background-color': '#cfcfcf' } }) // 裁切範圍外與海同色
    expect(JSON.stringify((await mapStyle('pmtiles', 'zh-Hans')).layers)).toContain('name:zh-Hans')
  })
})
