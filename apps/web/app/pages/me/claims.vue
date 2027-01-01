<script setup lang="ts">
import '~/assets/guest.css'
import { optimisticSet } from '~/utils/optimistic'
const { t } = useI18n()
useSeoMeta({ title: () => t('me.claims.title'), robots: 'noindex' })
const { api } = useGuest()
const route = useRoute()
const selectedClaim = computed(() => typeof route.query.claim === 'string' ? route.query.claim : '')
// 未登入時空狀態要給登入入口（D50：認捐需登入，不能只顯示空清單）
const { user, fetchMe } = useAuth()
onMounted(() => { fetchMe().catch(() => {}) })
const state = ref<'loading' | 'ok' | 'empty' | 'error'>('loading')
const guest = ref<any>(null), rows = ref<any[]>([]), recoverFailed = ref(false), msg = ref('')
const editing = ref(false), nick = ref('')
const label = (s: string) => t(`me.claims.status.${s}`)
// 清單結束後仍可標記已購買 / 已送達或取消，但不能改數量、不能延長期限（CTO 決議放寬 Q2）
const closed = (w: any) => ['closed', 'archived'].includes(w.status)
const active = computed(() => rows.value.filter(r => ['reserved', 'purchased', 'delivered'].includes(r.claim.status)))
const past = computed(() => rows.value.filter(r => !active.value.includes(r)))
const groups = computed(() => {
  const m = new Map<string, any>()
  for (const r of active.value) (m.get(r.wishlist.slug) ?? m.set(r.wishlist.slug, { w: r.wishlist, list: [] }).get(r.wishlist.slug)).list.push(r)
  return [...m.values()]
})

const cursor = ref<string | null>(null), more = ref(false)
let loadSeq = 0
async function load(append = false) {
  if (append && (more.value || !cursor.value)) return
  const seq = ++loadSeq
  const params = new URLSearchParams({ limit: '50' })
  if (selectedClaim.value) params.set('claim_id', selectedClaim.value)
  if (append && cursor.value) params.set('cursor', cursor.value)
  more.value = append
  if (!append) state.value = 'loading'
  msg.value = ''
  try {
    const r = await api(`/guest/me?${params}`)
    if (seq !== loadSeq) return
    cursor.value = r.next_cursor
    rows.value = append ? [...rows.value, ...r.claims] : r.claims
    guest.value = r.guest; nick.value = r.guest.display_name
    state.value = rows.value.length ? 'ok' : 'empty'
  } catch (e: any) {
    if (seq !== loadSeq) return
    if (e.status === 401) { setGuestToken(null); state.value = 'empty' }
    else if (append) msg.value = t('me.claims.loadFailed')
    else state.value = 'error'
  } finally { if (seq === loadSeq) more.value = false }
}
watch(selectedClaim, () => load())
onMounted(async () => {
  const m = location.hash.match(/^#r=(.+)$/)
  if (m) {
    history.replaceState(null, '', location.pathname) // 一次性權杖，立即從網址移除
    try { setGuestToken((await api('/guest/recover', { method: 'POST', body: { token: m[1] } })).guest_token) } catch { recoverFailed.value = true }
  }
  load()
})

const find = (id: string) => rows.value.find(r => r.claim.id === id)
const patch = (id: string, body: Record<string, any>) => api(`/claims/${id}`, { method: 'PATCH', body })
// 回應帶整份 claim，但各操作只取自己負責的欄位，舊回應才不會蓋掉同一筆其他進行中的樂觀值
const merge = (id: string, fields: Record<string, any>) => { const r = find(id); if (r) Object.assign(r.claim, fields) }
const busy = reactive<Record<string, boolean>>({}), rowErr = reactive<Record<string, string>>({})
async function act(id: string, f: () => Promise<unknown>) {
  if (busy[id]) return
  busy[id] = true; rowErr[id] = ''
  try { await f() } catch (e: any) { rowErr[id] = e.detail } finally { busy[id] = false }
}
function optimistic<V>(id: string, name: string, prev: V, next: V, set: (r: any, v: V) => void, body: (v: V) => Record<string, any>) {
  const apply = (v: V) => { const r = find(id); if (r) set(r, v) }
  const start = find(id)
  // 寫入期間清單若被重抓（列物件換掉），回應可能是舊的：成功後再套一次
  return optimisticSet(`claim-${name}:${id}`, prev, next, apply, async v => { await patch(id, body(v)); if (find(id) !== start) apply(v) })
}
const showErr = (id: string, p: Promise<unknown>) => { rowErr[id] = ''; p.catch((e: any) => { rowErr[id] = e.detail }) }
// 已購買可樂觀；已送達不可退回，等伺服器成功
const advance = (r: any) => {
  const id = r.claim.id
  return act(id, async () => {
    if (r.claim.status === 'reserved') return optimistic(id, 'status', 'reserved', 'purchased', (x, v) => { x.claim.status = v }, v => ({ status: v }))
    const { claim } = await patch(id, { status: 'delivered' })
    merge(id, { status: claim.status, delivered_at: claim.delivered_at })
  })
}
// Q12：購買期限延長 7 天，一次為限
const extend = (r: any) => act(r.claim.id, async () => {
  const { claim } = await patch(r.claim.id, { extend: true })
  merge(claim.id, { expires_at: claim.expires_at, extended_at: claim.extended_at })
})
const cancel = (r: any) => {
  const id = r.claim.id
  const text = t(r.claim.status === 'purchased' ? 'me.claims.confirmCancelPurchased' : 'me.claims.confirmCancel')
  if (!busy[id] && confirm(text)) act(id, async () => { await api(`/claims/${id}`, { method: 'DELETE' }); merge(id, { status: 'cancelled' }) })
}
// Q13：建立者改過品項內容，捐助者按「知道了」後隱藏
const ackChange = (r: any, ev: Event) => {
  (ev.target as HTMLElement).closest<HTMLElement>('.g-item')?.focus() // 按鈕即將消失，焦點留在該卡
  showErr(r.claim.id, optimistic<string | null>(r.claim.id, 'ack', r.item_changed_at, null, (x, v) => { x.item_changed_at = v }, () => ({ ack_item_change: true })))
}
const setVis = (r: any, ev: Event) => showErr(r.claim.id, optimistic(r.claim.id, 'vis', r.claim.visibility, (ev.target as HTMLSelectElement).value, (x, v) => { x.claim.visibility = v }, v => ({ visibility: v })))
const nickBusy = ref(false), nickErr = ref('')
async function saveNick() {
  if (nickBusy.value) return
  nickBusy.value = true; nickErr.value = ''
  try { guest.value = (await api('/guest/me', { method: 'PATCH', body: { display_name: nick.value } })).guest; editing.value = false }
  catch (e: any) { nickErr.value = e.detail } finally { nickBusy.value = false }
}
const wipeBusy = ref(false), wipeErr = ref('')
async function wipe() {
  if (wipeBusy.value || !confirm(t('me.claims.confirmWipe'))) return
  wipeBusy.value = true; wipeErr.value = ''
  try { await api('/guest/me', { method: 'DELETE' }); setGuestToken(null); guest.value = null; rows.value = []; state.value = 'empty' }
  catch (e: any) { wipeErr.value = e.detail } finally { wipeBusy.value = false }
}
</script>

<template>
  <GuestTop />
  <main class="g-wrap">
    <div class="cl-head"><h1>{{ $t('me.claims.title') }}</h1></div>
    <NuxtLink v-if="selectedClaim" to="/me/claims" class="g-link">{{ $t('me.claims.allGifts') }}</NuxtLink>
    <div v-if="recoverFailed" class="g-banner err" role="alert">{{ $t('me.claims.recoverFailed') }} <SupportLink /></div>
    <p v-if="state === 'loading'" class="g-mute cl-loading" role="status">{{ $t('me.loading') }}</p>
    <div v-else-if="state === 'error'" class="g-center cl-state bad"><p>{{ $t('me.claims.loadFailed') }}</p><button class="g-btn" @click="load()">{{ $t('me.retry') }}</button></div>
    <div v-else-if="state === 'empty'" class="g-center cl-state">
      <p>{{ $t(selectedClaim ? 'me.claims.noSuchGift' : 'me.claims.empty1') }}</p>
      <p v-if="!selectedClaim" class="g-mute">{{ $t('me.claims.empty2') }}</p>
      <NuxtLink v-if="!user" class="g-btn" :to="{ path: '/login', query: { redirect: route.fullPath.split('#')[0] } }">{{ $t('me.home.login') }}</NuxtLink>
    </div>
    <template v-else>
      <div class="g-card" v-if="guest">
        <template v-if="!editing"><b>{{ guest.display_name }}</b>{{ guest.is_user ? $t('me.claims.signedIn') : $t('me.claims.thisDevice') }}<button v-if="!guest.is_user" class="g-link" @click="editing = true">{{ $t('me.claims.editNick') }}</button></template>
        <form v-else class="g-inline" @submit.prevent="saveNick"><input v-model="nick" maxlength="30" required :aria-label="$t('me.claims.nick')"><button class="g-btn sm" :disabled="nickBusy">{{ $t('me.claims.save') }}</button></form>
        <p v-if="nickErr" class="g-banner err" role="alert">{{ nickErr }}</p>
      </div>
      <section v-for="g in groups" :key="g.w.slug" class="cl-group">
        <h2 class="g-h2 cl-h2">
          <template v-if="g.list[0].wishlist_deleted">{{ g.w.title }}<span class="g-badge" data-testid="list-deleted">{{ $t('me.claims.listDeleted') }}</span></template>
          <NuxtLink v-else :to="`/s/${g.w.slug}`">{{ g.w.title }}</NuxtLink>
        </h2>
        <div v-for="r in g.list" :key="r.claim.id" class="g-card g-item" tabindex="-1">
          <img v-if="r.item.image_url" class="g-thumb" :src="r.item.image_url" alt=""><div v-else class="g-thumb">{{ $t('me.claims.noImg') }}</div>
          <div class="g-body">
            <div class="g-title">{{ r.item.title }} × {{ r.claim.qty }}<span class="g-badge">{{ label(r.claim.status) }}</span></div>
            <p v-if="r.receipt_received" class="g-mute">{{ $t('org.relief.receiptAcknowledged') }}</p>
            <p v-else-if="r.wishlist.type === 'relief'" class="g-mute cl-reference">{{ $t('org.relief.donorClaimReference') }}<br><code>{{ r.claim.id }}</code></p>
            <details v-if="!r.receipt_received && r.wishlist.type === 'relief'" class="cl-qr" data-testid="claim-qr"><summary class="g-link">{{ $t('org.relief.donorClaimQr') }}</summary>
              <CreatorQr :text="receiptQrUrl(siteOrigin(), r.wishlist.slug, r.claim.id, r.item.id, r.claim.qty)" :size="180" :download="false" :label="$t('org.relief.donorClaimQr')" /></details>
            <div v-if="r.thank_you" class="g-banner"><strong>{{ $t('me.claims.thankYouCard') }}</strong>
              <p class="cl-thanks">{{ r.thank_you }}</p></div>
            <div v-if="r.item_changed_at" class="g-banner js-item-changed" role="status">{{ $t('me.claims.itemChanged', { time: fmtTime(r.item_changed_at) }) }}<button class="g-link" @click="ackChange(r, $event)">{{ $t('me.claims.ackItemChange') }}</button></div>
            <label v-if="r.claim.visibility" class="g-mute g-vis">{{ $t('me.whoSees') }}
              <select :value="r.claim.visibility" @change="setVis(r, $event)"><option value="public">{{ $t('me.vis.public') }}</option><option value="friends">{{ $t('me.vis.friends') }}</option><option value="private">{{ $t('me.vis.private') }}</option></select>
            </label>
            <div v-if="r.claim.status === 'reserved' && r.claim.expires_at" class="g-mute js-deadline">{{ $t('me.claims.deadline', { date: fmtTime(r.claim.expires_at) }) }}</div>
            <div v-if="closed(r.wishlist) && r.claim.status !== 'delivered'" class="g-mute">{{ $t('me.claims.closedHint') }}</div>
            <div class="g-actions">
              <!-- 同一顆按鈕換文案、用 aria-disabled：狀態改變與等待中焦點不掉到 body -->
              <button v-if="['reserved', 'purchased'].includes(r.claim.status)" class="g-btn sm js-advance" :aria-disabled="!!busy[r.claim.id]" @click="advance(r)">{{ $t(r.claim.status === 'reserved' ? 'me.claims.markPurchased' : 'me.claims.markDelivered') }}</button>
              <button v-if="r.claim.status === 'reserved' && r.claim.expires_at && !r.claim.extended_at && !closed(r.wishlist)" class="g-btn ghost sm js-extend" :aria-disabled="!!busy[r.claim.id]" @click="extend(r)">{{ $t('me.claims.extend') }}</button>
              <button v-if="r.claim.status !== 'delivered'" class="g-btn ghost sm js-cancel" :aria-disabled="!!busy[r.claim.id]" @click="cancel(r)">{{ $t('me.claims.cancel') }}</button>
            </div>
            <p v-if="busy[r.claim.id]" class="g-mute" role="status">{{ $t('creator.confirm.busy') }}</p>
            <p v-if="rowErr[r.claim.id]" class="g-banner err" role="alert">{{ rowErr[r.claim.id] }}</p>
          </div>
        </div>
      </section>
      <details v-if="past.length"><summary class="g-mute">{{ $t('me.claims.past', { n: past.length }) }}</summary>
        <div v-for="r in past" :key="r.claim.id" class="g-mute">{{ r.item.title }} × {{ r.claim.qty }}・{{ label(r.claim.status) }}<template v-if="r.wishlist_deleted">・{{ $t('me.claims.listDeleted') }}</template><template v-if="r.receipt_received">・{{ $t('org.relief.receiptAcknowledged') }}</template></div>
      </details>
      <button v-if="cursor" class="g-btn" :disabled="more" @click="load(true)">{{ $t('me.wallet.loadMore') }}</button>
      <div v-if="msg" class="g-banner err" role="alert">{{ msg }}</div>
      <div v-if="!guest?.is_user" class="g-foot"><button class="g-link" :disabled="wipeBusy" @click="wipe">{{ $t('me.claims.wipe') }}</button><p v-if="wipeErr" class="g-banner err" role="alert">{{ wipeErr }}</p></div>
    </template>
  </main>
</template>
<style scoped>
.g-btn[aria-disabled=true]{opacity:.35;cursor:not-allowed}
.cl-thanks{white-space:pre-wrap;margin:.4em 0 0}
.cl-head{position:relative;margin:28px 0 24px;padding-bottom:16px;border-bottom:1px solid var(--line);animation:rise .5s var(--ease) both}
.cl-head::after{content:"";position:absolute;left:0;bottom:-1px;width:48px;height:2px;background:var(--red)}
.cl-head h1{margin:0;font-size:clamp(30px,4.6vw,44px);font-weight:800;letter-spacing:-.025em;line-height:1.08}
html:lang(vi) .cl-head h1{line-height:1.22}
.cl-state{display:grid;justify-items:center;gap:10px;margin:8px 0 0;padding:44px 20px;text-align:center;border:1px dashed var(--line);background:var(--hatch)}
.cl-state p{margin:0;max-width:34em;line-height:1.7;text-wrap:balance}
.cl-state.bad{border:1px solid var(--bad);background:var(--bad-bg)}
.cl-qr{margin:6px 0}
.cl-qr summary{display:flex;justify-content:flex-start;padding:0;list-style:none}
.cl-qr summary::-webkit-details-marker{display:none}
.cl-qr :deep(.c-qr){align-items:flex-start;margin:12px 0 18px 0}
.cl-loading{display:flex;align-items:center;min-height:72px;margin:0;padding:0 16px;border:1px solid var(--line);background:var(--hatch);font:600 12px/1.4 var(--mono);letter-spacing:.14em}
.cl-reference code{overflow-wrap:anywhere;user-select:all}
.cl-group{margin-top:36px}
.cl-h2{display:flex;align-items:baseline;margin:0 0 6px;padding-bottom:10px;border-bottom:1px solid var(--ink-line);font-size:20px}
.cl-group .g-vis select{min-height:44px;padding:0 10px;border:1px solid var(--line);border-bottom-color:var(--ink-line);background:var(--bg-alt);color:var(--fg);font:inherit}
.cl-h2 a{display:inline-flex;align-items:center;min-height:44px}
.cl-group .g-item{margin:0;border-width:0 0 1px;border-color:var(--line);padding:16px 0}
.cl-group .g-thumb{width:80px;height:80px}
.cl-group .g-item:hover{box-shadow:none;transform:none}
@media (max-width:767px){.cl-head{margin-top:20px}}
</style>
