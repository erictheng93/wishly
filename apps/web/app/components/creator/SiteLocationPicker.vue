<script setup lang="ts">
// 據點座標（選填）：點地圖、拖曳圖釘、地圖中央或瀏覽器定位。地圖載不出來時其餘欄位照常可用
import type { Map, Marker } from 'maplibre-gl'
defineProps<{ disabled?: boolean }>()
const model = defineModel<GeoPoint | null>({ required: true })
const { t } = useI18n()
const err = ref(''), locating = ref(false)
let map: Map | undefined, pin: Marker | undefined

const { el, failed } = useSiteMap(t('org.relief.locLabel'), () => model.value
  ? { center: model.value, zoom: 15 }
  : { bounds: [TAIWAN_BOUNDS.west, TAIWAN_BOUNDS.south, TAIWAN_BOUNDS.east, TAIWAN_BOUNDS.north] }, (m, mp) => {
  map = mp
  pin = new m.Marker({ color: '#c8102e', draggable: true })
  pin.getElement().addEventListener('click', e => e.stopPropagation()) // 點圖釘不算點地圖，否則圖釘會被推到游標處
  pin.on('dragend', () => set(pin!.getLngLat()))
  map.on('click', e => set(e.lngLat))
  draw()
})
// 圖釘永遠跟著 model：超出範圍的拖曳會彈回原位
function draw() {
  if (!map || !pin || failed.value) return
  if (model.value) pin.setLngLat(model.value).addTo(map)
  else pin.remove()
}
watch(model, draw)
function set(p: GeoPoint) {
  const v = { lat: +p.lat.toFixed(6), lng: +p.lng.toFixed(6) }
  err.value = inTaiwan(v) ? '' : t('org.relief.locOutside')
  if (err.value) return draw()
  model.value = v
}
function here() {
  err.value = ''; locating.value = true
  const denied = () => { locating.value = false; err.value = t('org.relief.locDenied') }
  if (!navigator.geolocation) return denied()
  navigator.geolocation.getCurrentPosition(({ coords }) => {
    locating.value = false
    const p = { lat: coords.latitude, lng: coords.longitude }
    set(p) // model 要等父層更新才讀得到新值，所以移動地圖用 p
    if (!err.value && !failed.value) map?.jumpTo({ center: p, zoom: 16 })
  }, denied, { enableHighAccuracy: true, timeout: 15000 })
}
</script>

<template>
  <fieldset class="c-field sp" :disabled="disabled">
    <legend>{{ $t('org.relief.locLabel') }}</legend>
    <p v-if="failed" class="c-err">{{ $t('org.relief.locFailed') }}</p>
    <template v-else>
      <p class="c-mute">{{ $t('org.relief.locHint') }}</p>
      <div class="sp-box" :inert="disabled"><div ref="el" class="sp-map" /><i class="sp-cross" aria-hidden="true" /></div>
    </template>
    <div class="c-row wrap">
      <button v-if="!failed" type="button" class="c-btn" @click="map && set(map.getCenter())">{{ $t('org.relief.locCenter') }}</button>
      <button type="button" class="c-btn" :disabled="locating" @click="here">{{ $t('org.relief.locHere') }}</button>
      <button v-if="model" type="button" class="c-btn" @click="err = ''; model = null">{{ $t('org.relief.locClear') }}</button>
    </div>
    <p class="c-mute" role="status">{{ model ? $t('org.relief.locSet', model) : $t('org.relief.locUnset') }}</p>
    <p v-if="err" class="c-err" role="alert">{{ err }}</p>
  </fieldset>
</template>

<style scoped>
.sp p{margin:0 0 8px}
.sp .c-row+p{margin-top:8px}
.sp-box{position:relative;margin-bottom:10px;border:1px solid var(--ink-line);background:#f5f5f3}
.sp-map{height:280px}
/* 地圖中央準星：「放在地圖中央」放的就是這一點 */
.sp-cross{position:absolute;left:50%;top:50%;width:21px;height:21px;margin:-10.5px 0 0 -10.5px;pointer-events:none;background:linear-gradient(#111,#111) center/1px 100% no-repeat,linear-gradient(#111,#111) center/100% 1px no-repeat}
</style>
