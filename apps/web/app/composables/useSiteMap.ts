import type { Map, MapOptions } from 'maplibre-gl'

type MapLib = Awaited<ReturnType<typeof loadMapLibre>>

/** 事件頁地圖與設定圖釘共用：容器接近畫面才載入 MapLibre；載入失敗、沒有 WebGL 或第一批圖磚全數失敗時 failed 為真 */
export function useSiteMap(label: string, view: () => Partial<MapOptions>, ready: (m: MapLib, map: Map) => void) {
  const tiles = useRuntimeConfig().public.mapTiles as MapTiles
  const { t, locale } = useI18n()
  const el = ref<HTMLElement>(), failed = ref(false)
  let map: Map | undefined, io: IntersectionObserver | undefined, gone = false

  function fail() { failed.value = true; map?.remove(); map = undefined }
  async function start() {
    try {
      const [m, style] = await Promise.all([loadMapLibre(tiles), mapStyle(tiles, locale.value)])
      if (gone) return
      map = new m.Map({
        container: el.value!, style, maxZoom: 18, renderWorldCopies: false, dragRotate: false, pitchWithRotate: false, touchPitch: false,
        cooperativeGestures: true, // 手機單指仍能捲動頁面
        locale: {
          'Map.Title': label, 'Marker.Title': label, 'NavigationControl.ZoomIn': t('guest.relief.mapZoomIn'), 'NavigationControl.ZoomOut': t('guest.relief.mapZoomOut'),
          'Popup.Close': t('guest.relief.mapClose'), 'AttributionControl.ToggleAttribution': t('guest.relief.mapInfo'),
          'CooperativeGesturesHandler.WindowsHelpText': t('guest.relief.mapWin'), 'CooperativeGesturesHandler.MacHelpText': t('guest.relief.mapMac'), 'CooperativeGesturesHandler.MobileHelpText': t('guest.relief.mapTouch'),
        },
        ...view(),
      })
      map.touchZoomRotate.disableRotation(); map.keyboard.disableRotation()
      map.addControl(new m.NavigationControl({ showCompass: false }), 'top-right')
      // 以「第一次 idle 時有沒有任何圖磚成功」判斷，不看 error 事件：MapLibre 遇到 404 圖磚不發 error，只發帶 errored 圖磚的 sourcedata；
      // 國土測繪中心缺圖時回 200 加 0 位元組，MapLibre 換成 1×1 透明材質並算成功（向量圖磚沒有 texture，不受影響）
      let ok = false
      map.on('sourcedata', (e) => { if (e.tile && e.tile.state !== 'errored' && e.tile.texture?.size[0] !== 1) ok = true })
      map.once('idle', () => { if (!ok) fail() })
      ready(m, map)
    } catch (e) { console.error(e); if (!gone) fail() }
  }
  onMounted(() => {
    io = new IntersectionObserver((es) => { if (es.some(e => e.isIntersecting)) { io!.disconnect(); start() } }, { rootMargin: '300px' })
    if (el.value) io.observe(el.value)
  })
  onBeforeUnmount(() => { gone = true; io?.disconnect(); map?.remove() })
  return { el, failed }
}
