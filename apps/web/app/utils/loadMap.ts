import type { MapTiles } from './mapStyle'

let pmtilesReady = false
/** 動態載入 MapLibre（約 440 KB gzip）、樣式與 worker；只在瀏覽器呼叫 */
export async function loadMapLibre(tiles: MapTiles) {
  const [m, worker] = await Promise.all([import('maplibre-gl'), import('maplibre-gl/dist/maplibre-gl-worker.mjs?worker&url'), import('~/assets/map.css')])
  m.setWorkerUrl(worker.default)
  if (tiles === 'pmtiles') {
    const { Protocol } = await import('pmtiles')
    if (!pmtilesReady) { m.addProtocol('pmtiles', new Protocol().tile); pmtilesReady = true }
  }
  return m
}
