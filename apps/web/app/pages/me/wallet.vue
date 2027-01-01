<script setup lang="ts">
import '~/assets/creator-pages.css'
import { maybeApplied } from '~/utils/errors'
import { optimisticSet } from '~/utils/optimistic'
definePageMeta({ middleware: 'auth' })
const { t } = useI18n()
useHead({ title: () => t('me.wallet.title') })
const { api, base } = useApi()
const wallet = ref<any>(null), ledger = ref<any[]>([]), lCursor = ref<string | null>(null)
const contribs = ref<any[]>([]), cCursor = ref<string | null>(null)
const loading = ref(true), err = ref(''), msg = ref('')

async function loadWallet(more = false) {
  const r = await api('/wallet', { query: { limit: 20, cursor: more ? lCursor.value : undefined } })
  wallet.value = r.wallet
  ledger.value = more ? [...ledger.value, ...r.data] : r.data; lCursor.value = r.next_cursor
}
async function loadContribs(more = false) {
  const r = await api('/wallet/contributions', { query: { limit: 20, cursor: more ? cCursor.value : undefined } })
  contribs.value = more ? [...contribs.value, ...r.data] : r.data; cCursor.value = r.next_cursor
}
async function load() {
  err.value = ''
  try { await Promise.all([loadWallet(), loadContribs()]) } catch (e) { err.value = errMsg(e) } finally { loading.value = false }
}
// 純展示：凍結／贊助中點數佔（可用＋贊助中）的比例，畫在刻度尺上
const heldPct = computed(() => { const h = Number(wallet.value?.held_points) || 0, b = Number(wallet.value?.balance) || 0; return h + b > 0 ? Math.round(h / (h + b) * 100) : 0 })
onMounted(load)
const more = (f: () => Promise<void>) => f().catch((e) => { err.value = errMsg(e) })

const find = (id: string) => contribs.value.find(r => r.contribution.id === id)
const visErr = reactive<Record<string, string>>({})
function setVis(row: any, ev: Event) {
  const id = row.contribution.id
  const apply = (v: string) => { const r = find(id); if (r) r.contribution.visibility = v }
  visErr[id] = ''; msg.value = ''
  optimisticSet(`contrib-vis:${id}`, row.contribution.visibility, (ev.target as HTMLSelectElement).value, apply, async v => {
    await api(`/contributions/${id}`, { method: 'PATCH', body: { visibility: v } })
    if (find(id) !== row) apply(v) // 寫入期間清單被重抓，回應可能是舊的
    msg.value = t('me.wallet.visUpdated')
  }).catch(e => { visErr[id] = errMsg(e) })
}

// 寫入成功後安靜補抓回應沒有的欄位：併進已載入的資料，不重置分頁與捲動
const staleErr = ref('')
let refreshSeq = 0
async function refresh() {
  const n = ++refreshSeq
  staleErr.value = ''
  try {
    const [w, c] = await Promise.all([api('/wallet', { query: { limit: 20 } }), api('/wallet/contributions', { query: { limit: 20 } })])
    if (n !== refreshSeq) return
    wallet.value = w.wallet
    const known = new Set(ledger.value.map(e => e.id))
    if (!ledger.value.length) lCursor.value = w.next_cursor
    ledger.value = [...w.data.filter((e: any) => !known.has(e.id)), ...ledger.value]
    const fresh = new Map<string, any>(c.data.map((r: any) => [r.contribution.id, r]))
    const merged = contribs.value.map(old => {
      const f = fresh.get(old.contribution.id)
      if (!f) return old
      fresh.delete(old.contribution.id)
      f.contribution.visibility = old.contribution.visibility // 可見度只在本頁改，本地值最新
      return f
    })
    contribs.value = [...fresh.values(), ...merged]
  } catch (e) { if (n === refreshSeq) staleErr.value = errMsg(e) }
}
// 撤回 / 轉投後原贊助的結果直接套用回應
function closeContrib(id: string, c?: any) {
  const r = find(id)
  if (!r) return
  if (c) r.contribution = { ...c, visibility: r.contribution.visibility }
  r.can_withdraw = r.can_reallocate = false
}

// 撤回
const wd = ref<any>(null), wdBusy = ref(false), wdErr = ref('')
async function withdraw() {
  wdBusy.value = true; wdErr.value = ''
  const { id, points } = wd.value.contribution
  try {
    const r = await api(`/contributions/${id}`, { method: 'DELETE' })
    closeContrib(id, r.contribution)
    wallet.value = { ...wallet.value, balance: r.wallet.balance }
    msg.value = t('me.wallet.withdrawn', { pts: fmtPts(points) }); wd.value = null; refresh()
  } catch (e: any) {
    wdErr.value = e.code === 'CONTRIBUTION_LOCKED' ? t('me.wallet.locked') : errMsg(e)
    if (e.code === 'CONTRIBUTION_LOCKED') { closeContrib(id); await refresh() }
  } finally { wdBusy.value = false }
}

// 轉投：目標限同一份清單、仍在募集中的其他眾籌品項（從公開頁資料取得）
const re = ref<any>(null), reTargets = ref<any[]>([]), reTarget = ref(''), reBusy = ref(false), reErr = ref(''), reKey = ref('')
let reSeq = 0
async function openRe(row: any) {
  const n = ++reSeq
  re.value = row; reTargets.value = []; reTarget.value = ''; reErr.value = ''; reKey.value = crypto.randomUUID()
  try {
    // 受限路徑：好友 / 摯友清單也讀得到（公開路徑只回 public）
    const w = await fetchListWithCreds(useRuntimeConfig().public.apiBase, row.wishlist.slug)
    if (n !== reSeq) return // 已換成另一筆，舊候選丟棄
    reTargets.value = (w.items || []).filter((i: any) => i.funding_mode === 'crowdfund' && i.id !== row.item.id && deriveDisplayStatus(i) === 'open')
    reTarget.value = reTargets.value[0]?.id ?? ''
  } catch { if (n === reSeq) reErr.value = t('me.wallet.loadOthersFailed') }
}
async function reallocate() {
  reBusy.value = true; reErr.value = ''
  const id = re.value.contribution.id, target_item_id = reTarget.value
  try {
    const r = await api(`/contributions/${id}/reallocate`, { method: 'POST', headers: { 'Idempotency-Key': reKey.value }, body: { target_item_id } })
    closeContrib(id, r.original)
    msg.value = t('me.wallet.reallocated'); re.value = null; refresh() // 新贊助的品項資料回應沒有
  } catch (e: any) {
    reErr.value = e.code === 'REALLOCATION_NOT_ALLOWED' ? t('me.wallet.reallocNotAllowed') : errMsg(e)
    if (!maybeApplied(e)) reKey.value = crypto.randomUUID()
  } finally { reBusy.value = false }
}
</script>
<template>
  <main class="c-page">
    <CreatorHeader :title="$t('me.wallet.title')" back="/dashboard" />
    <p v-if="loading" class="c-mute" role="status">{{ $t('me.loading') }}</p>
    <p v-if="err" class="c-err" role="alert">{{ err }} <button class="c-btn" @click="load">{{ $t('me.retry') }}</button></p>
    <p v-if="msg" class="c-ok" role="status">{{ msg }}</p>
    <p v-if="staleErr" class="c-err" role="alert">{{ staleErr }} <button class="c-btn" data-testid="refresh-retry" @click="refresh">{{ $t('me.retry') }}</button></p>
    <template v-if="wallet">
      <section class="x-ink w-hero">
        <div class="x-tag" aria-hidden="true"><span><b>POINT WALLET</b></span></div>
        <strong class="c-big x-num">{{ fmtPts(wallet.balance) }}</strong>
        <p class="x-cap">{{ $t('me.wallet.available') }}<span v-if="wallet.status === 'frozen'" class="c-badge frozen">{{ $t('me.wallet.frozen') }}</span></p>
        <div class="x-ruler" aria-hidden="true"><i :style="{ width: Math.max(heldPct, 2) + '%' }" /></div>
        <p class="c-mute w-held">{{ $t('me.wallet.held', { pts: fmtPts(wallet.held_points) }) }}</p>
        <p v-if="wallet.status === 'frozen'" class="c-err" role="alert">{{ $t('me.wallet.frozenWarn') }} <SupportLink /></p>
        <div class="c-row wrap w-act">
          <button v-if="wallet.status === 'frozen'" type="button" class="c-btn primary" disabled>{{ $t('me.wallet.topup') }}</button>
          <NuxtLink v-else to="/me/topup" class="c-btn primary">{{ $t('me.wallet.topup') }}</NuxtLink>
          <NuxtLink v-if="Number(wallet.cash_refundable_balance) > 0 && wallet.status !== 'frozen'" to="/me/refund" class="c-btn" data-testid="refund-entry">{{ $t('me.wallet.refund') }}</NuxtLink>
        </div>
        <p v-if="!(Number(wallet.cash_refundable_balance) > 0 && wallet.status !== 'frozen')" class="c-mute c-small c-m0" data-testid="refund-none">{{ $t(wallet.status === 'frozen' ? 'me.wallet.refundFrozen' : 'me.wallet.refundNone') }}</p>
        <p v-if="Number(wallet.cash_refundable_balance) > 0" class="c-mute c-small c-m0">{{ $t('me.wallet.refundable', { pts: fmtPts(wallet.cash_refundable_balance) }) }}</p>
        <p class="c-mute c-small w-plat">{{ $t('me.wallet.issuedByPlatform') }}</p>
      </section>

      <h2 class="c-h2 x-h">{{ $t('me.wallet.myPledges') }}</h2>
      <p v-if="!contribs.length" class="x-empty">{{ $t('me.wallet.noPledges') }}</p>
      <article v-for="r in contribs" :key="r.contribution.id" class="c-card w-pledge">
        <div class="c-row">
          <img v-if="r.item.image_url" class="c-thumb" :src="r.item.image_url" alt="">
          <div v-else class="c-thumb">{{ $t('me.wallet.noImg') }}</div>
          <div class="c-grow">
            <strong>{{ r.item.title }}</strong>
            <div class="c-mute">
              <template v-if="r.wishlist_deleted">{{ r.wishlist.title }}　<span class="c-badge" data-testid="list-deleted">{{ $t('me.wallet.listDeleted') }}</span></template>
              <NuxtLink v-else :to="`/s/${r.wishlist.slug}`">{{ r.wishlist.title }}</NuxtLink>
            </div>
            <div>{{ $t('me.wallet.pts', { pts: fmtPts(r.contribution.points) }) }}　<span class="c-badge" :class="r.contribution.status">{{ label(CONTRIBUTION_STATUS, r.contribution.status) }}</span>
              <span v-if="r.item.display_status" class="c-badge" :class="r.item.display_status">{{ displayStatusLabel(r.item.display_status) }}</span></div>
          </div>
        </div>
        <div v-if="r.contribution.message" class="c-mute">{{ $t('me.wallet.quoted', { msg: r.contribution.message }) }}{{ r.contribution.is_anonymous ? $t('me.wallet.anon') : '' }}</div>
        <div class="c-mute c-small">{{ $t('me.wallet.pledgedAt', { time: fmtTime(r.contribution.created_at) }) }}<template v-if="r.contribution.captured_at">{{ $t('me.wallet.reachedAt', { time: fmtTime(r.contribution.captured_at) }) }}</template></div>
        <div v-if="r.contribution.refunded_points" class="c-mute c-small">{{ $t('me.wallet.refunded', { pts: fmtPts(r.contribution.refunded_points) }) }}</div>
        <label class="c-field c-mt w-vis"><span>{{ $t('me.whoSees') }}</span>
          <select :value="r.contribution.visibility" @change="setVis(r, $event)">
            <option value="public">{{ $t('me.vis.public') }}</option><option value="friends">{{ $t('me.vis.friends') }}</option><option value="private">{{ $t('me.vis.private') }}</option>
          </select>
        </label>
        <p v-if="visErr[r.contribution.id]" class="c-err c-small" role="alert">{{ visErr[r.contribution.id] }}</p>
        <p v-if="r.contribution.is_anonymous" class="c-mute c-small">{{ $t('me.wallet.anonNote') }}</p>
        <div v-if="r.item.display_status === 'expired' && r.item.reallocation_deadline && (r.can_withdraw || r.can_reallocate)" class="c-err c-small">{{ $t('me.wallet.expiredNote', { time: fmtTime(r.item.reallocation_deadline) }) }}</div>
        <div v-if="r.can_withdraw || r.can_reallocate" class="c-row wrap c-mt">
          <button v-if="r.can_reallocate" class="c-btn c-grow" @click="openRe(r)">{{ $t('me.wallet.realloc') }}</button>
          <button v-if="r.can_withdraw" class="c-btn danger c-grow" @click="wd = r; wdErr = ''">{{ $t('me.wallet.withdraw') }}</button>
        </div>
      </article>
      <button v-if="cCursor" class="c-btn block c-mb16" @click="more(() => loadContribs(true))">{{ $t('me.wallet.loadMore') }}</button>

      <h2 class="c-h2 x-h">{{ $t('me.wallet.ledger') }}</h2>
      <p v-if="!ledger.length" class="x-empty">{{ $t('me.wallet.noLedger') }}</p>
      <section v-else class="w-ledger">
        <ul class="x-rows">
          <li v-for="e in ledger" :key="e.id" class="w-led">
            <span class="w-led-t"><strong>{{ label(LEDGER_TYPE, e.entry_type) }}</strong><span v-if="e.note" class="c-mute">　{{ e.note }}</span>
              <span class="c-mute c-small" style="display:block">{{ $t('me.wallet.ledgerMeta', { time: fmtTime(e.created_at), bal: fmtPts(e.balance_after) }) }}</span></span>
            <b class="w-delta" :class="e.delta >= 0 ? 'c-pos' : 'c-neg'">{{ e.delta > 0 ? '+' : '' }}{{ fmtPts(e.delta) }}</b>
          </li>
        </ul>
        <button v-if="lCursor" class="c-btn block c-mt" @click="more(() => loadWallet(true))">{{ $t('me.wallet.loadMore') }}</button>
      </section>
    </template>

    <CreatorConfirm :open="!!wd" :title="$t('me.wallet.wdTitle')" :text="$t('me.wallet.wdText', { item: wd?.item.title, pts: fmtPts(wd?.contribution.points) })" :ok="$t('me.wallet.wdOk')" danger :busy="wdBusy" :error="wdErr" @close="wd = null" @ok="withdraw" />
    <CreatorConfirm :open="!!re" :title="$t('me.wallet.reTitle')" :text="$t('me.wallet.reText', { pts: fmtPts(re?.contribution.points) })" :ok="$t('me.wallet.reOk')" :busy="reBusy" :disabled="!reTarget" :error="reErr" @close="re = null" @ok="reallocate">
      <p v-if="re && !reTargets.length && !reErr" class="c-mute">{{ $t('me.wallet.noTargets') }}</p>
      <label v-if="reTargets.length" class="c-field"><span>{{ $t('me.wallet.moveTo') }}</span>
        <select v-model="reTarget"><option v-for="tg in reTargets" :key="tg.id" :value="tg.id">{{ $t('me.wallet.targetOpt', { title: tg.title, pts: fmtPts(tg.remaining_points) }) }}</option></select></label>
    </CreatorConfirm>
  </main>
</template>
<style scoped>
.w-hero .x-num{font-size:clamp(56px,10vw,104px)}
.w-hero .c-badge{margin-left:10px;vertical-align:2px}
.w-held{margin:0 0 4px;font:600 12px/1.5 var(--mono);letter-spacing:.04em}
.w-act{margin:18px 0 14px}
.w-act .c-btn{flex:1 1 160px}
.w-plat{margin:12px 0 0!important;padding-top:12px;border-top:1px solid color-mix(in srgb,var(--xi-fg) 22%,transparent)}
.w-pledge{padding:16px}
.w-pledge .c-thumb{width:72px;height:72px}
.w-pledge .c-row:first-child strong{font-size:17px;line-height:1.3}
.w-vis{display:flex;align-items:center;gap:12px;flex-wrap:wrap;margin-bottom:0}
.w-vis>span{margin:0}
.w-vis select{width:auto;min-width:160px}
.w-led{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:4px 16px;align-items:center;animation:rise .45s var(--ease) both}
.w-led-t strong{font-size:15px}
.w-delta{font:800 22px/1 var(--mono);letter-spacing:-.02em;text-align:right}
@media (max-width:767px){.w-pledge .c-thumb{width:60px;height:60px}}
</style>
