<script setup lang="ts">
// 事件頁的據點地圖：輔助用，載入失敗就整塊移除，據點列表不受影響。
// 外框與圖例由 SSR 輸出（不位移），地圖本身只在瀏覽器執行。
import type { Popup } from 'maplibre-gl'
type Level = ReturnType<typeof topUrgency>
const props = defineProps<{ sites: any[] }>()
const { t } = useI18n()
const pins = computed(() => props.sites.filter(s => s.location))
const urgency = (u: string) => t(`org.relief.urgency.${u}`)
const label = (l: Level) => l === 'low' || l === 'none' ? t('guest.relief.mapLow') : urgency(l)
// 形狀與顏色都要能區分急迫度；內容是固定字串，不含使用者資料
const PATHS = { critical: 'M12 2.500L22.500 21h-21z', high: 'M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18z', medium: 'M4 4h16v16H4z', low: 'M12 4.500a7.500 7.500 0 1 0 0 15 7.500 7.500 0 0 0 0-15z' }
const shape = (l: Level) => { const k = l === 'none' ? 'low' : l; return `<svg class="rm-shape ${k}" viewBox="0 0 24 24" aria-hidden="true"><path d="${PATHS[k]}"/></svg>` }

// 小卡用 Teleport 渲染進 MapLibre 的 Popup：據點與組織名稱走 Vue 綁定，不經 setHTML
const active = shallowRef<any[]>(), card = shallowRef<HTMLElement>()
let popup: Popup | undefined
const { el, failed } = useSiteMap(t('guest.relief.map'), () => {
  const lng = pins.value.map(s => s.location.lng), lat = pins.value.map(s => s.location.lat)
  return { bounds: [Math.min(...lng), Math.min(...lat), Math.max(...lng), Math.max(...lat)], fitBoundsOptions: { padding: 56, maxZoom: 14 } }
}, (m, map) => {
  let opener: HTMLElement | undefined
  card.value = document.createElement('div')
  popup = new m.Popup({ offset: 18, maxWidth: '260px' }).setDOMContent(card.value)
  // 關閉後焦點若隨小卡消失，還給開啟它的標記
  popup.on('close', () => { active.value = undefined; if (document.activeElement === document.body) opener?.focus({ preventScroll: true }) })
  // 同一座標的據點合併成一個標記，否則只點得到最上面那個
  const spots: Record<string, any[]> = {}
  for (const s of pins.value) (spots[`${s.location.lat},${s.location.lng}`] ??= []).push(s)
  for (const group of Object.values(spots)) {
    const at = group[0].location, levels = group.map(s => topUrgency(s.needs)), b = document.createElement('button')
    const l = URGENCIES.find(u => levels.includes(u)) ?? 'none'
    b.type = 'button'; b.className = `rm-pin ${l}`; b.innerHTML = shape(l)
    b.setAttribute('aria-label', `${group.map(s => s.title).join('、')} (${label(l)})`)
    b.addEventListener('click', async (e) => {
      e.stopPropagation() // 冒泡到地圖會立刻關掉剛開的小卡
      popup!.remove(); active.value = group; opener = b
      await nextTick() // 內容先就位，Popup 開啟時才能把焦點移到連結
      if (active.value !== group) return
      popup!.setLngLat(at).addTo(map)
      map.easeTo({ center: at, offset: [0, 80] }) // 標記移到中央偏下，小卡才不會被地圖邊緣切掉（MapLibre 不會自動平移）
    })
    new m.Marker({ element: b }).setLngLat(at).addTo(map)
  }
})
const needs = (s: any) => URGENCIES.filter(u => s.needs[u] > 0).map(u => `${urgency(u)} ${s.needs[u]}`).join('・')
</script>

<template>
  <section v-if="pins.length && !failed" class="rm" :aria-label="$t('guest.relief.map')" @keydown.esc="popup?.remove()">
    <div ref="el" class="rm-map" />
    <ul class="rm-legend"><li v-for="l in (['critical', 'high', 'medium', 'low'] as const)" :key="l"><span v-html="shape(l)" />{{ label(l) }}</li></ul>
    <p v-if="pins.length < sites.length" class="g-mute">{{ $t('guest.relief.mapMissing', { n: sites.length - pins.length }) }}</p>
    <Teleport v-if="card && active" :to="card">
      <ul class="rm-card">
        <li v-for="s in active" :key="s.slug">
          <strong>{{ s.title }}</strong>
          <span class="g-mute">{{ s.org.display_name }}</span>
          <span class="rm-needs">{{ needs(s) || label('none') }}</span>
          <NuxtLink :to="localizedPath(`/s/${s.slug}`, $i18n.locale)">{{ $t('guest.relief.viewSite') }}<UiIcon name="arrow-right" :size="16" /></NuxtLink>
        </li>
      </ul>
    </Teleport>
  </section>
</template>

<style scoped>
.rm{margin:20px 0 24px}
.rm-map{height:320px;border:1px solid var(--ink-line);background:#f5f5f3}
@media (min-width:768px){.rm-map{height:420px}}
.rm-legend{display:flex;flex-wrap:wrap;gap:4px 18px;margin:0;padding:10px 0 0;list-style:none;font:500 13px/1.7 var(--mono);letter-spacing:.02em}
.rm-legend li{display:flex;align-items:center;gap:6px}
.rm-legend span{display:flex;box-sizing:border-box;width:24px;height:24px;padding:4px;background:#f5f5f3}
.rm>.g-mute{margin:4px 0 0}
/* 底圖固定淺色，標記顏色不隨主題變；圖例圖示因此也墊淺底，否則深色主題下實心黑圓會看成空心 */
.rm :deep(.rm-shape){display:block;width:100%;height:100%;overflow:visible;fill:#111;stroke:#fff;stroke-width:3;paint-order:stroke;stroke-linejoin:miter}
.rm :deep(.rm-shape.critical){fill:#c8102e}
.rm :deep(.rm-shape.medium){fill:#6b6b6b}
.rm :deep(.rm-shape.low){fill:#fff;stroke:#111;stroke-width:3}
.rm :deep(.rm-pin){width:32px;height:32px;padding:5px;border:0;background:none;cursor:pointer}
.rm :deep(.rm-pin.critical){z-index:1}
.rm :deep(.rm-pin:focus-visible){outline:2px solid #c8102e;outline-offset:0}
.rm :deep(.maplibregl-popup){z-index:3}
.rm :deep(.maplibregl-popup-tip){display:none}
.rm :deep(.maplibregl-popup-content){padding:14px 40px 12px 16px;border:1px solid var(--ink-line);border-radius:0;background:var(--card);color:var(--fg);box-shadow:none;font:400 14px/1.5 var(--font)}
.rm :deep(.maplibregl-popup-close-button){width:40px;height:40px;color:var(--fg);font-size:20px}
/* 高度上限配合開啟時的平移量：標記上方約有 220px（桌機 270px），超出的據點在卡內捲動 */
.rm-card{max-height:180px;margin:0 0 0 -6px;padding:0 6px 6px;overflow-y:auto;list-style:none;overflow-wrap:anywhere}
@media (min-width:768px){.rm-card{max-height:230px}}
.rm-card li{display:grid;gap:4px}
.rm-card li+li{margin-top:8px;padding-top:12px;border-top:1px solid var(--line)}
.rm-card strong{font-size:16px;line-height:1.35}
.rm-needs{font:600 13px/1.6 var(--mono)}
.rm-card a{display:inline-flex;align-items:center;gap:6px;min-height:44px;width:fit-content;font-weight:700;text-decoration:underline;text-decoration-color:var(--red);text-underline-offset:4px}
</style>
