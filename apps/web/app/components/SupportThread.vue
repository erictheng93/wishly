<script setup lang="ts">
type Message = { id: string, side: 'requester' | 'staff', body: string, created_at: string, attachment: boolean }
const props = defineProps<{ endpoint: string, writable: boolean, token?: string }>()
const { api } = useApi()
const { t } = useI18n()
const messages = ref<Message[]>([]), body = ref(''), fileInput = ref<HTMLInputElement>()
const expanded = ref(false), busy = ref(false), loading = ref(false), error = ref('')
const options = () => props.token ? { headers: { 'x-support-token': props.token }, noRedirect: true } : {}

async function load() {
  if (loading.value) return
  loading.value = true
  error.value = ''
  try {
    messages.value = (await api<{ data: Message[] }>(props.endpoint, options())).data
  } catch (e) { error.value = errMsg(e) } finally { loading.value = false }
}
function toggle() {
  expanded.value = !expanded.value
  if (expanded.value) load()
}
async function send() {
  if (busy.value || !props.writable || !body.value.trim()) return
  const file = fileInput.value?.files?.[0]
  if (file && (file.size === 0 || file.size > 1024 * 1024 || !/\.(png|jpe?g|pdf)$/i.test(file.name))) {
    error.value = t('me.support.fileHint')
    return
  }
  busy.value = true
  error.value = ''
  try {
    let attachment
    if (file) {
      const data = await new Promise<string>((resolve, reject) => {
        const reader = new FileReader()
        reader.onload = () => resolve(String(reader.result).split(',')[1]!)
        reader.onerror = () => reject(reader.error)
        reader.readAsDataURL(file)
      })
      attachment = { name: file.name, data }
    }
    const text = body.value.trim()
    const sent = await api<{ id?: string }>(props.endpoint, { ...options(), method: 'POST', body: { body: text, attachment } })
    // 先把剛送出的訊息放上畫面：下面重抓失敗時才不會看起來沒送出而重送
    if (sent?.id) messages.value.push({ id: sent.id, side: props.endpoint.startsWith('/admin/') ? 'staff' : 'requester', body: text, created_at: new Date().toISOString(), attachment: !!attachment })
    body.value = ''
    if (fileInput.value) fileInput.value.value = ''
    await load()
  } catch (e) { error.value = errMsg(e) } finally { busy.value = false }
}
async function download(id: string) {
  error.value = ''
  try {
    const file = await api<{ name: string, data: string }>(`${props.endpoint}/${id}/attachment`, options())
    const bytes = Uint8Array.from(atob(file.data), char => char.charCodeAt(0))
    const link = document.createElement('a')
    const url = URL.createObjectURL(new Blob([bytes], { type: 'application/octet-stream' }))
    link.href = url
    link.download = file.name
    link.click()
    setTimeout(() => URL.revokeObjectURL(url), 1000)
  } catch (e) { error.value = errMsg(e) }
}
</script>
<template>
  <div class="c-mt">
    <button type="button" class="c-btn small" :aria-expanded="expanded" :disabled="busy || loading" @click="toggle">{{ $t('me.support.conversation') }}</button>
    <div v-if="expanded">
      <p v-if="loading" role="status" class="c-mute">{{ $t('me.loading') }}</p>
      <p v-for="m in messages" :key="m.id" class="message">
        <strong>{{ $t(m.side === 'staff' ? 'me.support.title' : 'me.support.requester') }}</strong>
        <time class="c-small c-mute" :datetime="m.created_at">{{ fmtTime(m.created_at) }}</time>
        <span>{{ m.body }}</span>
        <button v-if="m.attachment" type="button" class="c-btn small" @click="download(m.id)">{{ $t('me.support.download') }}</button>
      </p>
      <p v-if="error" class="c-err" role="alert">{{ error }} <button type="button" class="c-btn small" :disabled="busy || loading" @click="load">{{ $t('me.retry') }}</button></p>
      <form v-if="writable" @submit.prevent="send">
        <label class="c-field"><span>{{ $t('me.support.followUp') }}</span><textarea v-model="body" rows="3" maxlength="2000" required :disabled="busy" /></label>
        <label class="c-field"><span>{{ $t('me.support.fileHint') }}</span><input ref="fileInput" type="file" accept=".png,.jpg,.jpeg,.pdf" :disabled="busy"></label>
        <button class="c-btn primary" :disabled="loading || busy || !body.trim()">{{ $t('me.support.submit') }}</button>
      </form>
    </div>
  </div>
</template>
<style scoped>
.message { border-inline-start: 2px solid var(--line); padding-inline-start: 12px; }
.message time { margin-inline-start: 8px; }
.message span { display: block; white-space: pre-wrap; overflow-wrap: anywhere; }
</style>
