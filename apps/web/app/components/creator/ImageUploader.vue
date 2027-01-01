<script setup lang="ts">
// 選圖 -> 檢查型別/大小 -> 最長邊 1280 壓縮 -> presign -> PUT。modelValue = object_key
const props = defineProps<{ purpose: 'cover' | 'item' | 'catalog'; modelValue?: string | null; currentUrl?: string | null; label?: string }>()
const emit = defineEmits<{ 'update:modelValue': [string | null]; busy: [boolean] }>()
const { api } = useApi()
const { t } = useI18n()
const MAX = 5 * 1024 * 1024
const preview = ref<string | null>(null)
let before: string | null = null // 上傳中先留著上一張的預覽，失敗時還原
const free = (u: string | null) => { if (u) URL.revokeObjectURL(u) }
const state = ref<'idle' | 'uploading' | 'done' | 'fail'>(props.modelValue ? 'done' : 'idle') // 重新掛載時（還原草稿）仍提示已上傳
const msg = ref('')
const last = shallowRef<File | null>(null)

async function shrink(f: File): Promise<Blob> {
  try {
    const bmp = await createImageBitmap(f, { imageOrientation: 'from-image' })
    const k = Math.min(1, 1280 / Math.max(bmp.width, bmp.height))
    const c = document.createElement('canvas')
    c.width = Math.round(bmp.width * k); c.height = Math.round(bmp.height * k)
    c.getContext('2d')!.drawImage(bmp, 0, 0, c.width, c.height)
    const b: Blob | null = await new Promise(r => c.toBlob(r, 'image/webp', 0.85))
    if (b && b.type === 'image/webp') return b
  } catch {}
  return f
}
async function upload(f: File) {
  last.value = f; msg.value = ''
  if (!['image/jpeg', 'image/png', 'image/webp'].includes(f.type)) { state.value = 'fail'; msg.value = t('creator.image.typeError'); return }
  if (f.size > MAX * 4) { state.value = 'fail'; msg.value = t('creator.image.tooBig'); return }
  before = preview.value; preview.value = URL.createObjectURL(f) // 不等上傳完成就先顯示
  state.value = 'uploading'; emit('busy', true)
  try {
    const blob = await shrink(f)
    if (blob.size > MAX) throw new Error(t('creator.image.tooBig'))
    const p = await api('/uploads/presign', { method: 'POST', body: { purpose: props.purpose, content_type: blob.type, content_length: blob.size } })
    const headers: Record<string, string> = {}
    for (const [k, v] of Object.entries(p.headers || {})) if (k.toLowerCase() !== 'content-length') headers[k] = v as string
    const r = await fetch(p.upload_url, { method: p.method || 'PUT', headers, body: blob })
    if (!r.ok) throw new Error(t('creator.image.uploadFail'))
    await api('/uploads/confirm', { method: 'POST', body: { object_key: p.object_key } }) // 後端去 EXIF 並寫入公開 key
    free(before); before = null
    emit('update:modelValue', p.object_key)
    state.value = 'done'
  } catch (e: any) {
    free(preview.value); preview.value = before; before = null
    state.value = 'fail'; msg.value = e instanceof CreatorApiError ? errMsg(e) : e.message || t('creator.image.uploadFail')
  } finally { emit('busy', false) }
}
// 上傳中表單被關閉：卸載後的 emit 會被 Vue 忽略，要趁現在解除父層的停用狀態
onBeforeUnmount(() => { if (state.value === 'uploading') emit('busy', false); free(preview.value); free(before) })
function pick(ev: Event) {
  const f = (ev.target as HTMLInputElement).files?.[0]
  if (f) upload(f)
}
</script>
<template>
  <div class="c-field">
    <span>{{ label ?? (purpose === 'cover' ? $t('creator.image.cover') : $t('creator.image.item')) }}</span>
    <div class="c-row">
      <img v-if="preview || currentUrl" class="c-thumb" :src="preview || currentUrl!" alt="">
      <div v-else class="c-thumb is-empty" aria-hidden="true" />
      <div class="c-grow">
        <label class="c-btn c-file" :aria-disabled="state === 'uploading'">
          {{ $t('creator.image.pick') }}
          <input type="file" accept="image/jpeg,image/png,image/webp" :disabled="state === 'uploading'" @change="pick">
        </label>
        <div v-if="state === 'uploading'" class="c-mute" role="status">{{ $t('creator.image.uploading') }}</div>
        <div v-else-if="state === 'done'" class="c-ok">{{ $t('creator.image.done') }}</div>
        <div v-else-if="state === 'fail'" class="c-err" role="alert">{{ msg }} <button v-if="last" type="button" class="c-btn" @click="upload(last)">{{ $t('creator.image.retry') }}</button></div>
      </div>
    </div>
    <p class="c-mute">{{ $t('creator.image.hint') }}</p>
  </div>
</template>
<style scoped>
.c-thumb{width:72px;height:72px}
div.c-thumb:not(img){border:1px dashed var(--mute)}
.c-file{align-self:flex-start}
</style>
