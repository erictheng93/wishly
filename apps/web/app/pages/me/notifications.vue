<script setup lang="ts">
import '~/assets/creator-pages.css'
import { safeRedirect } from '~/utils/redirect'
definePageMeta({ middleware: 'auth' })
const { t } = useI18n()
useHead({ title: () => t('me.notifications.title') })
const { api } = useApi()
const { unread, version, items, fresh, readOne, readAll: markAll } = useInbox()
const route = useRoute(), router = useRouter()
const CATS = ['all', 'account', 'gifts', 'social'] as const
const cat = computed(() => CATS.find(c => c === route.query.category) ?? 'all')
items.value = [] // 上次造訪的清單不沿用
const cursor = ref<string | null>(null)
const loading = ref(true), more = ref(false), err = ref('')
// 快速切分頁時請求會重疊：只套用最後一次發出的請求，載入旗標也由它收尾
let loadSeq = 0
async function load(next = false, quiet = false) {
  const seq = ++loadSeq
  more.value = next
  if (!next && !quiet) loading.value = true
  if (!quiet) err.value = '' // 背景重抓不可清掉剛顯示的錯誤
  try {
    const r: any = await fresh(() => api('/me/notifications', { query: { limit: 20, ...(cat.value !== 'all' ? { category: cat.value } : {}), ...(next && cursor.value ? { before: cursor.value } : {}) } }), () => seq === loadSeq)
    if (!r) return
    items.value = next ? [...items.value, ...r.items] : r.items
    cursor.value = r.next_cursor; unread.value = r.unread
  } catch (e) { if (seq === loadSeq) err.value = errMsg(e) } finally { if (seq === loadSeq) loading.value = more.value = false }
}
async function open(n: any) {
  void readOne(n)
  const to = safeRedirect(n.link, '')
  if (to) await navigateTo(to)
}
async function readAll(e: Event) {
  // 按鈕隨即 disabled，先把焦點移到目前分頁，免得掉到 body
  ;(e.currentTarget as HTMLElement).closest('main')?.querySelector<HTMLElement>('.c-tabs .on')?.focus()
  err.value = ''
  try { await markAll() } catch (x) { err.value = errMsg(x) }
}
const when = (iso: string) => new Date(iso).toLocaleString(intlLocale(), { dateStyle: 'short', timeStyle: 'short' })
const pick = (c: string) => router.replace({ query: c === 'all' ? {} : { category: c } })
// 切分頁重抓；收到即時更新時，只要還沒載入更多就悄悄重抓第一頁（版本號由 useInbox.refresh 遞增）
watch(cat, () => load())
watch(version, () => { if (!loading.value && !more.value && items.value.length <= 20) load(false, true) })
onMounted(() => load())
onBeforeUnmount(() => { loadSeq++ }) // items 是共用狀態，離開後才回來的回應不可寫進去
</script>
<template>
  <main class="c-page">
    <CreatorHeader :title="$t('me.notifications.title')" back="/dashboard" />
    <p v-if="err" class="c-err" role="alert">{{ err }}</p>
    <nav class="c-tabs" :aria-label="$t('me.notifications.title')">
      <button v-for="c in CATS" :key="c" type="button" class="c-btn" :class="{ on: cat === c }" :aria-current="cat === c ? 'true' : undefined" @click="pick(c)">{{ $t(`me.notifications.cat.${c}`) }}</button>
    </nav>
    <p v-if="loading" class="c-mute" role="status">{{ $t('me.loading') }}</p>
    <template v-else>
      <div class="c-row c-mb"><span class="c-grow c-mute">{{ $t('common.unreadCount', { n: unread }) }}</span><button class="c-btn" :disabled="!unread" @click="readAll">{{ $t('me.notifications.readAll') }}</button></div>
      <p v-if="!items.length" class="c-mute">{{ $t('me.notifications.empty') }}</p>
      <ul v-else class="c-inbox">
        <li v-for="n in items" :key="n.id" :class="{ unread: !n.read_at }">
          <button type="button" @click="open(n)"><span class="dot" aria-hidden="true" /><span class="t"><span v-if="!n.read_at" class="sr-only">{{ $t('me.notifications.unread') }}：</span><b>{{ n.title }}</b><span v-if="n.body" class="c-inbox-body">{{ n.body }}</span></span><time :datetime="n.created_at">{{ when(n.created_at) }}</time></button>
        </li>
      </ul>
      <button v-if="cursor" class="c-btn c-mt" :disabled="more" @click="load(true)">{{ $t('me.notifications.loadMore') }}</button>
    </template>
  </main>
</template>
<style scoped>
/* 未讀點與時間對齊第一行，不垂直置中在多行內文旁 */
.c-inbox button{align-items:flex-start;padding:14px 12px}
.c-inbox .dot{margin-top:.6em}
.c-inbox time{margin-top:.35em}
</style>
