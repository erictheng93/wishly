// 唯一知道地圖圖磚來源的檔案。來源是建置時變數 NUXT_PUBLIC_MAP_TILES：預設國土測繪中心，失效時由 useSiteMap 自動改用 R2 上的 pmtiles；設 'pmtiles' 則一開始就用 R2
import type { StyleSpecification } from 'maplibre-gl'

export type MapTiles = 'nlsc' | 'pmtiles'
export const MAPS_BASE = 'https://media.wishly.tw/maps'
export const PMTILES_FILE = 'taiwan-20261228.pmtiles'

/** 國土測繪中心圖層：中文介面用灰階底圖，其他語系用英文底圖（彩色，由 mapStyle 去飽和） */
export const nlscLayer = (locale: string): 'EMAP01' | 'EMAP8' => locale.startsWith('zh') ? 'EMAP01' : 'EMAP8'

const link = (href: string, text: string) => `<a href="${href}" target="_blank" rel="noopener">${text}</a>`

// white 樣式的道路與路名太淡：加深到接近 EMAP01 的對比（白底、灰路、深灰字）
const INK = {
  water: '#cfcfcf', buildings: '#e4e4e4', railway: '#9a9a9a', boundaries: '#8a8a8a',
  highway: '#8f8f8f', major: '#a6a6a6', link: '#a6a6a6', minor_a: '#c9c9c9', minor_b: '#c9c9c9', minor_service: '#dcdcdc', other: '#c9c9c9',
  bridges_highway: '#8f8f8f', bridges_major: '#a6a6a6', bridges_link: '#a6a6a6', bridges_minor: '#c9c9c9', bridges_other: '#c9c9c9',
  roads_label_major: '#444444', roads_label_minor: '#5a5a5a', subplace_label: '#444444', city_label: '#222222', state_label: '#6b6b6b', country_label: '#6b6b6b', ocean_label: '#6b6b6b', address_label: '#6b6b6b',
}

export async function mapStyle(tiles: MapTiles, locale: string): Promise<StyleSpecification> {
  if (tiles !== 'pmtiles') {
    return {
      version: 8,
      sources: { nlsc: { type: 'raster', tiles: [`https://wmts.nlsc.gov.tw/wmts/${nlscLayer(locale)}/default/GoogleMapsCompatible/{z}/{y}/{x}`], tileSize: 256, maxzoom: 19, attribution: link('https://maps.nlsc.gov.tw/', '內政部國土測繪中心') } },
      // 英文底圖是彩色的，去飽和後各語系一致，標記才突出
      layers: [{ id: 'nlsc', type: 'raster', source: 'nlsc', paint: { 'raster-saturation': -1 } }],
    }
  }
  const { layers, namedFlavor } = await import('@protomaps/basemaps')
  return {
    version: 8,
    glyphs: `${MAPS_BASE}/fonts/{fontstack}/{range}.pbf`,
    sprite: `${MAPS_BASE}/sprites/v4/white`,
    sources: { protomaps: { type: 'vector', url: `pmtiles://${MAPS_BASE}/${PMTILES_FILE}`, attribution: `© ${link('https://www.openstreetmap.org/copyright', 'OpenStreetMap')}、${link('https://protomaps.com', 'Protomaps')}` } },
    // 圖磚只裁到東經 122.2：沒有資料處露出底色，設成海色才不會有白邊（陸地由 earth 圖層自己畫）
    layers: layers('protomaps', { ...namedFlavor('white'), ...INK, background: INK.water }, { lang: locale }),
  }
}
