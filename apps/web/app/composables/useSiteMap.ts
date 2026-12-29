import type { Map, MapOptions, StyleSpecification } from 'maplibre-gl'

type MapLib = Awaited<ReturnType<typeof loadMapLibre>>
const STALL_MS = 8000 // 等圖磚等了這麼久、沒有任何一張成功，就當作來源失效（對方不回應時沒有錯誤可收）
const MAX_BAD = 4 // 用到一半時，連續這麼多張失敗才算失效；零星失敗不算
let nlscDown = false // 這個分頁切換過就不再先試國土測繪中心

/**
 * 事件頁地圖與設定圖釘共用：容器接近畫面才載入 MapLibre。
 * 國土測繪中心失效時在同一張地圖換成 R2 的圖磚（最多一次）；R2 也失敗、載入失敗或沒有 WebGL 時 failed 為真
 */
export function useSiteMap(label: string, view: () => Partial<MapOptions>, ready: (m: MapLib, map: Map) => void) {
  const tiles = useRuntimeConfig().public.mapTiles as MapTiles
  const { t, locale } = useI18n()
  const el = ref<HTMLElement>(), failed = ref(false)
  let map: Map | undefined, io: IntersectionObserver | undefined, gone = false, timer: ReturnType<typeof setTimeout> | undefined

  const stop = () => { clearTimeout(timer); timer = undefined }
  function fail() { stop(); failed.value = true; map?.remove(); map = undefined }
  async function start() {
    try {
      const from: MapTiles = nlscDown ? 'pmtiles' : tiles
      const [m, style] = await Promise.all([loadMapLibre(from), mapStyle(from, locale.value)])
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
      watchTiles(map, from, style)
      ready(m, map)
    } catch (e) { console.error(e); if (!gone) fail() }
  }
  function watchTiles(map: Map, use: MapTiles, style: StyleSpecification) {
    const sourceOf = (s: StyleSpecification) => Object.keys(s.sources)[0]
    let source = sourceOf(style), ok = false, bad = 0 // source 為空＝切換中：舊來源殘留的事件一律不算
    const wait = () => {
      stop()
      timer = setTimeout(() => {
        if (document.hidden) wait() // 分頁在背景時瀏覽器不繪圖，圖磚本來就不會載入
        else if (ok && map.areTilesLoaded()) stop() // 沒有在等圖磚，只是還在拖曳所以沒有 idle
        else down()
      }, STALL_MS)
    }
    async function down() {
      if (use === 'pmtiles') return fail()
      use = 'pmtiles'; nlscDown = true; source = undefined; ok = false
      wait()
      try {
        const [, next] = await Promise.all([loadMapLibre(use), mapStyle(use, locale.value)])
        if (gone || failed.value) return
        source = sourceOf(next)
        wait()
        map.setStyle(next, { diff: false }) // 視野、標記與小卡不屬於樣式，會留著
      } catch (e) { console.error(e); if (!gone) fail() }
    }
    // MapLibre 遇到 404 圖磚不發 error，只發帶 errored 圖磚的 sourcedata，所以兩種事件都要看
    function onTile({ tile, sourceId }: any) {
      if (!tile || !source || sourceId !== source) return
      if (tile.state === 'errored') { if (ok && use !== 'pmtiles' && ++bad >= MAX_BAD) down() }
      // 國土測繪中心缺圖時回 200 加 0 位元組，MapLibre 換成 1×1 透明材質並算載入成功：
      // 還沒有真的圖磚成功前不算數；之後就只是有回應（海面本來就沒有圖）
      else if (ok || tile.texture?.size[0] !== 1) { ok = true; bad = 0; if (use === 'pmtiles') stop(); else wait() }
    }
    map.on('sourcedata', onTile)
    map.on('error', (e) => { if ('tile' in e) onTile(e); else console.error(e.error) })
    // 之後每次有新圖磚要載入就重新計時，才抓得到用到一半對方不回應
    map.on('sourcedataloading', (e) => { if (e.tile && e.sourceId === source && use !== 'pmtiles' && !timer) wait() })
    map.on('idle', () => { if (source) { if (ok) stop(); else down() } })
    wait()
  }
  onMounted(() => {
    io = new IntersectionObserver((es) => { if (es.some(e => e.isIntersecting)) { io!.disconnect(); start() } }, { rootMargin: '300px' })
    if (el.value) io.observe(el.value)
  })
  onBeforeUnmount(() => { gone = true; stop(); io?.disconnect(); map?.remove() })
  return { el, failed }
}
