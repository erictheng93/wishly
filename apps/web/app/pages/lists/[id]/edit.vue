<script setup lang="ts">
import '~/assets/creator-pages.css'
definePageMeta({ middleware: 'auth' })
const { t } = useI18n()
useHead({ title: () => t('lists.edit.pageTitle') })
const route = useRoute()
const id = route.params.id as string
const { api } = useApi()
const w = ref<any>(null)
const items = ref<any[]>([])
const loading = ref(true), loadErr = ref(''), err = ref(''), msg = ref(''), stale = ref(false), kept = ref(false)
const errEl = ref<HTMLElement>()
const sheet = ref(false), editing = ref<any>(null), prefill = ref<ItemPrefill>({})
const del = ref<any>(null), delBusy = ref(false), delErr = ref('')
const pubErrs = ref<string[]>([])
const canNativeShare = ref(false), invite = ref<any>(null), inviteOn = ref(false), inviteBusy = ref(false), inviteErr = ref('')
const external = ref(false), copied = ref(false), showShare = ref(false)
const rcpt2 = reactive({ name: '', phone: '' }), rcptMask = ref<any>(null) // 組織清單收件人：後端只回遮罩值，留空 = 不修改
const loc = ref<GeoPoint | null>(null), locSaved = ref(false) // 據點座標：按「儲存位置」才送出
const locDirty = computed(() => loc.value?.lat !== w.value?.location?.lat || loc.value?.lng !== w.value?.location?.lng)
watch(loc, () => { locSaved.value = false })
const addrOpen = ref(false), addrEl = ref<HTMLElement>()
// fromItem：從品項表單過來填收件資訊，存好後自動回到品項表單（草稿由 ItemSheet 保留）
let fromItem = false
function openAddress(item = false) { fromItem = item; sheet.value = false; addrOpen.value = true; nextTick(() => addrEl.value?.scrollIntoView({ block: 'center' })) }
// ShippingForm 掛載時也會 emit 一次目前狀態，所以只認「沒有 → 有」的轉變
function shippingSaved(r: any) {
  const had = w.value.has_shipping_address
  w.value.has_shipping_address = !!r.has_shipping_address
  if (!had && r.has_shipping_address && fromItem) { fromItem = false; sheet.value = true }
}
const meta = reactive<any>({ title: '', description: '', event_date: '', closes_at: '', show_claimer_names: false, visibility: 'friends', claim_ttl_hours: 168, birthday_notify: false, surprise_mode: false })
const surpriseErr = ref('')
const relief = computed(() => w.value?.type === 'relief')
// type='relief' 且沒有事件＝公益清單（無許可）：用詞改「清單」，不顯示許可選單
const general = computed(() => relief.value && !w.value?.event_id)
// 實收登記：每筆品項一張 sheet；明細來自 GET /orgs/{org}/sites/{id}/receipts
const receipts = ref<Record<string, any>>({}), rcpt = ref<any>(null)
const rcptItem = computed(() => rcpt.value && { ...rcpt.value, total: receipts.value[rcpt.value.id]?.total ?? 0, entries: receipts.value[rcpt.value.id]?.entries })
async function loadReceipts() {
  if (!relief.value) return
  try { receipts.value = Object.fromEntries((await api(`/orgs/${w.value.org_id}/sites/${id}/receipts`)).items.map((r: any) => [r.item_id, r])) } catch { /* 明細失敗不擋編輯 */ }
}
async function receiptSaved() { rcpt.value = null; await load(true) }
const permits = ref<any[]>([])
const permitOpts = computed(() => {
  const today = taipeiToday()
  return permits.value.filter(p => p.id === w.value?.permit_id || (p.status === 'approved' && p.valid_from <= today && p.valid_to >= today))
})
async function loadPermits() {
  if (!relief.value || general.value) return
  try { permits.value = await api(`/orgs/${w.value.org_id}/permits`) } catch { /* 許可清單失敗不擋編輯 */ }
}
const coverPreset = ref<string | null>(null), coverKey = ref<string | null>(null), coverBusy = ref(false), coverErr = ref('')
const metaOf = (x: any): Record<string, any> => ({ title: x.title, description: x.description ?? '', event_date: x.event_date ?? '', closes_at: toLocalInput(x.closes_at), show_claimer_names: x.show_claimer_names, visibility: x.visibility, claim_ttl_hours: x.claim_ttl_hours, birthday_notify: !!x.birthday_notify, surprise_mode: !!x.surprise_mode })
// 未儲存偵測：與最後一次載入 / 儲存的設定比對（封面另外即時儲存，不算在內）
const snap = ref('')
const snapNow = () => JSON.stringify(meta)
const dirty = computed(() => !!snap.value && snapNow() !== snap.value)
// 表單輸入所依據的版本：背景重抓會推進 w.updated_at，拿它送出就偵測不到別處的修改
const base: Record<string, string | undefined> = { meta: undefined, loc: undefined }
// keep：保留使用者改過的欄位，其餘換成伺服器的值
function syncForm(keep = false) {
  const was = keep ? JSON.parse(snap.value) : null, now = metaOf(w.value)
  for (const k in now) if (!was || meta[k] === was[k]) meta[k] = now[k]
  snap.value = JSON.stringify(now); base.meta = w.value.updated_at
}
function revert() { syncForm(); surpriseErr.value = '' }
// 驚喜模式開關或活動日一有變動就清掉舊的錯誤訊息
watch(() => [meta.surprise_mode, meta.event_date], () => { surpriseErr.value = '' })
let poll: any

const COVER = `list-cover:${id}`, ORDER = `item-order:${id}`, STATUS = `list-status:${id}`
// writes：每次寫入成功加一，讀取期間有寫入完成就重抓，避免較早的回應蓋掉新狀態
let loadSeq = 0, writes = 0, gone = false, adopt = false
async function load(quiet = false) {
  if (gone) return
  const seq = ++loadSeq
  if (!quiet) loading.value = true
  try {
    let r: any, at: number
    do {
      at = writes
      r = await api(`/wishlists/${id}`)
      if (gone || seq !== loadSeq) return
    } while (at !== writes)
    const keep = dirty.value, keepLoc = locDirty.value // 背景重載不蓋掉還沒存的設定
    const mine = (key: string) => !!w.value && optimisticPending(key) // 剛進頁時沒有畫面狀態可保留
    const keepCover = mine(COVER)
    if (mine(STATUS)) r.wishlist.status = w.value.status
    items.value = mine(ORDER) ? inOrder(items.value.map(i => i.id), r.items) : r.items
    w.value = r.wishlist
    if (!keep || adopt) syncForm(keep)
    if (!keepLoc) loc.value = r.wishlist.location ?? null
    if (!keepLoc || adopt) base.loc = r.wishlist.updated_at
    if (!keepCover) coverPreset.value = r.wishlist.cover_preset ?? null
    if (adopt) { adopt = false; err.value = ''; stale.value = false; kept.value = dirty.value || locDirty.value || !!coverKey.value }
    loadErr.value = ''
  } catch (e) { if (gone || seq !== loadSeq) return; loadErr.value = errMsg(e) } finally { if (seq === loadSeq) loading.value = false }
  loadReceipts(); if (!permits.value.length) loadPermits()
  clearTimeout(poll)
  if (items.value.some(i => i.image_status === 'pending')) poll = setTimeout(() => load(true), 4000) // 圖片處理中輪詢
  if (relief.value) rcptMask.value = await api(`/wishlists/${id}/shipping-address`).catch(() => null)
}
// 版本衝突後改以最新版本為準；使用者還沒存的輸入保留，由他再次儲存
function reload() { adopt = true; return load(true) }
onMounted(async () => {
  canNativeShare.value = typeof navigator !== 'undefined' && !!navigator.share
  await load()
  // 靈感頁連結帶 ?add=1 開啟新增；開完即清掉 query，重整/返回不再重開
  if (!route.query.add || !w.value) return // 載入失敗時保留 query，重整可再試
  if (route.query.add === '1' && !closed.value) openItem(null, sanitizeItemPrefill(route.query))
  navigateTo({ path: route.path, query: {} }, { replace: true })
})
onBeforeUnmount(() => { gone = true; clearTimeout(poll) })

const hidden = computed(() => w.value?.moderation_status === 'hidden')
const shareUrl = computed(() => {
  if (!w.value) return ''
  const u = (inviteOn.value && invite.value?.url) || w.value.share_url || `${siteOrigin()}/s/${w.value.slug}`
  return external.value ? u + (u.includes('?') ? '&' : '?') + 'openExternalBrowser=1' : u
})
function openItem(i: any = null, p: ItemPrefill = {}) { editing.value = i; prefill.value = p; sheet.value = true }
const tour = useOnboarding()
// 回應可能缺 support 等欄位，合併而非取代
function putItem(n: any) {
  const k = items.value.findIndex(i => i.id === n.id)
  if (k < 0) items.value.push(n)
  else items.value[k] = { ...items.value[k], ...n }
}
// 品項表單在版本衝突後取得的最新版本
function reloadedItem(i: any) { putItem(i); editing.value = i }
function saved(keepOpen = false, item?: any) {
  if (!keepOpen) sheet.value = false
  if (item) putItem(item)
  writes++; load(true); tour.refresh()
}
function clearMsg() { msg.value = ''; err.value = ''; stale.value = false; kept.value = false }
// 錯誤在頁首、按鈕可能在很下方：捲過去才看得到
function fail(e: any) {
  stale.value = e.code === 'STALE_VERSION'
  err.value = stale.value ? t('lists.edit.errStale') : errMsg(e)
  nextTick(() => errEl.value?.scrollIntoView({ block: 'center' }))
}
// 清單 PATCH 依序送出、送出當下才讀版本：並行時後面的請求會帶舊版本而得到假的衝突
let patchQ: Promise<unknown> = Promise.resolve()
function sendPatch(body: any, form?: string): Promise<any> {
  const run = patchQ.then(async () => {
    const at = w.value.updated_at
    const r = await api(`/wishlists/${id}`, { method: 'PATCH', body: { ...body, expected_updated_at: form ? base[form] : at } })
    // 自己的操作只推進與伺服器同步的表單；落後的（別處改過）留著，儲存時才會提示衝突
    for (const k in base) if (k === form || base[k] === at) base[k] = r.updated_at
    w.value = r; writes++
    return r
  })
  patchQ = run.catch(() => {})
  return run
}
// 進行中的操作：值為選單等待中要顯示的新值，或 true
const busy = reactive<Record<string, any>>({})
async function patchList(key: string, body: any, ok = t('lists.edit.saved')) {
  if (busy[key]) return false
  clearMsg()
  busy[key] = body[key] || true
  try { await sendPatch(body, key in base ? key : undefined); msg.value = ok; return true }
  catch (e: any) {
    fail(e)
    if (e.code === 'WISHLIST_NOT_PUBLISHABLE') {
      pubErrs.value = (e.errors || []).map((x: any) => x.detail)
      if ((e.errors || []).some((x: any) => x.code === 'SHIPPING_ADDRESS_REQUIRED')) openAddress()
    }
    return false
  } finally { delete busy[key] }
}
const closedEl = ref<HTMLElement>()
function unarchive() {
  clearMsg()
  optimisticSet(STATUS, 'archived', 'closed', (v) => { w.value = { ...w.value, status: v } }, v => sendPatch({ status: v })).catch(fail)
  nextTick(() => closedEl.value?.focus()) // 按鈕隨即消失，焦點留在同一段說明
}
async function saveRecipient() {
  const body: any = {}
  if (rcpt2.name.trim()) body.recipient_name = rcpt2.name.trim()
  if (rcpt2.phone.trim()) body.recipient_phone = rcpt2.phone.trim()
  if (!Object.keys(body).length) return
  if (await patchList('rcpt', body)) { rcpt2.name = ''; rcpt2.phone = ''; rcptMask.value = await api(`/wishlists/${id}/shipping-address`).catch(() => null) }
}
async function saveLocation() { locSaved.value = await patchList('loc', { location: loc.value }, '') } // 成功訊息顯示在位置欄位旁，不用設定區的 msg
async function saveMeta() {
  surpriseErr.value = ''
  const surprise = !relief.value && meta.surprise_mode !== !!w.value?.surprise_mode // 只有變更才送
  if (surprise && meta.surprise_mode) {
    if (!meta.event_date) { surpriseErr.value = t('lists.edit.errSurprise'); return }
    if (meta.event_date <= taipeiToday()) { surpriseErr.value = t('lists.edit.errEventDate'); return }
  }
  const body: any = { title: meta.title.trim(), description: meta.description || null, event_date: meta.event_date || null, closes_at: closesAtChange(meta.closes_at, w.value?.closes_at), claim_ttl_hours: meta.claim_ttl_hours }
  if (!relief.value) body.show_claimer_names = meta.show_claimer_names
  if (!relief.value && !w.value?.org_id && meta.birthday_notify !== !!w.value?.birthday_notify) body.birthday_notify = meta.birthday_notify
  if (!relief.value) body.visibility = meta.visibility // 救災據點的可見性由後端固定
  if (surprise) body.surprise_mode = meta.surprise_mode
  // 封面平常即時儲存；只有上次沒存成功的上傳圖會跟著送
  const key = optimisticPending(COVER) ? null : coverKey.value
  if (key) Object.assign(body, { cover_image_key: key, cover_preset: null })
  const sent = snapNow() // 等待中新輸入的內容仍算未儲存
  if (!await patchList('meta', body)) return
  if (key && coverKey.value === key) { coverKey.value = null; coverErr.value = ''; coverPreset.value = w.value.cover_preset ?? null }
  snap.value = sent
}
// 封面上傳完成或點選預設圖就直接儲存；失敗時選取還原，上傳的圖留著 key，可按重試或「儲存設定」再送
const pickCover = () => nextTick(saveCover) // 元件一次操作會先後更新兩個值，等都到齊再送
async function saveCover() {
  coverErr.value = ''
  const key = coverKey.value, was = w.value.cover_preset ?? null
  if (!key && coverPreset.value === was && !optimisticPending(COVER)) return
  clearMsg()
  try {
    const r = await optimisticSet(COVER, { key: null, preset: was }, { key, preset: key ? null : coverPreset.value },
      (v: { key: string | null, preset: string | null }) => { coverPreset.value = v.preset },
      v => sendPatch({ cover_image_key: v.key, cover_preset: v.preset }))
    if (!r) return // 已有更新的一次選取，由它負責
    msg.value = t('lists.edit.coverSaved')
    if (coverKey.value === key) coverKey.value = null
  } catch (e: any) { if (e.code === 'STALE_VERSION') fail(e); else coverErr.value = errMsg(e) }
}
async function publish() {
  pubErrs.value = []
  if (await patchList('status', { status: 'active' }, t('lists.edit.published'))) {
    showShare.value = true; tour.refresh()
  }
}
async function remove(force = false) {
  const it = del.value
  delBusy.value = true; delErr.value = ''
  try {
    await ordering // 排序的品項集合要與後端一致，先讓它送完
    await api(`/items/${it.id}`, { method: 'DELETE', query: force ? { force: true } : {} })
    const k = items.value.findIndex(i => i.id === it.id)
    items.value = items.value.filter(i => i.id !== it.id)
    del.value = null; writes++; load(true)
    nextTick(() => ((document.querySelectorAll('.ed-edit')[k] ?? document.querySelector('.ed-add')) as HTMLElement | null)?.focus({ preventScroll: true }))
  } catch (e: any) {
    // 眾籌品項已達標（點數已扣款、進入採購）時 force 也刪不掉：顯示後端原因，不提供「一併刪除」
    const funded = it.funding_mode === 'crowdfund' && it.funding_status && it.funding_status !== 'open'
    if (e.code === 'ITEM_HAS_CLAIMS' && !force && !funded) delErr.value = t('lists.edit.errHasClaims')
    else delErr.value = errMsg(e)
    if (e.code === 'ITEM_HAS_CLAIMS' && !funded) it.force = true
  } finally { delBusy.value = false }
}
// 依 ids 重排；不在其中的（期間新增）排最後，與後端一致
function inOrder(ids: string[], list: any[]) {
  const at = new Map(ids.map((x, k) => [x, k]))
  return [...list].sort((a, b) => (at.get(a.id) ?? ids.length) - (at.get(b.id) ?? ids.length))
}
let ordering: Promise<unknown> = Promise.resolve()
function move(i: number, d: number) {
  const prev = items.value.map(x => x.id), next = [...prev], j = i + d
  if (j < 0 || j >= next.length) return
  ;[next[i], next[j]] = [next[j], next[i]]
  clearMsg()
  ordering = optimisticSet(ORDER, prev, next, (ids) => { items.value = inOrder(ids, items.value) },
    // 送出當下才取品項：期間新增 / 刪除過，後端要求 id 集合完全一致
    async () => { await api(`/wishlists/${id}/items/reorder`, { method: 'POST', body: { item_ids: items.value.map(x => x.id) } }); writes++ })
    .catch((e) => { fail(e); load(true) })
}
async function copy() {
  try { await copyText(shareUrl.value); copied.value = true; setTimeout(() => (copied.value = false), 2000) }
  catch { (document.getElementById('c-share-input') as HTMLInputElement)?.select() }
}
const canInvite = computed(() => ['friends', 'selected'].includes(w.value?.visibility) && w.value?.status !== 'draft')
// 可見度變更 → 舊邀請作廢（後端也會依清單撤銷），重置開關與快取
watch(() => w.value?.visibility, () => { invite.value = null; inviteOn.value = false; inviteErr.value = '' })
// 好友清單每次打開分享面板都自動附上邀請（附清單的邀請可並存，不會讓舊連結失效）；已有快取就不重建
// 摯友清單不自動附上：接受邀請的人會被加入擁有者的摯友名單，須由使用者手動打開
watch(showShare, (open) => { if (open && w.value?.visibility === 'friends' && canInvite.value) { inviteOn.value = true; toggleInvite() } })
async function toggleInvite() {
  inviteErr.value = ''
  if (!inviteOn.value || invite.value) return // 已有快取就不再建新權杖
  inviteBusy.value = true
  try { invite.value = await api('/friends/invites', { method: 'POST', body: { wishlist_id: id } }) }
  catch (e) { inviteOn.value = false; inviteErr.value = errMsg(e) } finally { inviteBusy.value = false }
}
// 收回邀請：撤銷這份清單所有有效邀請；面板仍開著時不會自動重建（自動附上只在打開面板時觸發）
const revokeAsk = ref(false), revokeBusy = ref(false), revokeErr = ref(''), revokedOk = ref(false)
async function revokeInvites() {
  revokeBusy.value = true; revokeErr.value = ''
  try {
    await api(`/friends/invites?wishlist_id=${encodeURIComponent(String(id))}`, { method: 'DELETE' })
    invite.value = null; inviteOn.value = false; inviteErr.value = ''; revokedOk.value = true; revokeAsk.value = false
  } catch (e) { revokeErr.value = errMsg(e) } finally { revokeBusy.value = false }
}
watch(showShare, () => { revokedOk.value = false; revokeErr.value = '' })
const shareText = computed(() => `${w.value?.title ?? ''} ${shareUrl.value}`)
async function nativeShare() {
  try { await navigator.share({ title: w.value?.title ?? '', text: w.value?.title ?? '', url: shareUrl.value }) }
  catch (e: any) { if (e?.name !== 'AbortError') await copy() }
}
const mailHref = computed(() => `mailto:?subject=${encodeURIComponent(w.value?.title ?? '')}&body=${encodeURIComponent(shareText.value)}`)
const waHref = computed(() => `https://wa.me/?text=${encodeURIComponent(shareText.value)}`)
const threadsHref = computed(() => `https://www.threads.net/intent/post?text=${encodeURIComponent(shareText.value)}`)
const lineHref = computed(() => `https://line.me/R/share?text=${encodeURIComponent(shareText.value)}`)
const prio = (p: string) => ['high', 'medium', 'low'].includes(p) ? t(`lists.edit.pri.${p}`) : ''
const closed = computed(() => w.value && ['closed', 'archived'].includes(w.value.status))
</script>
<template>
  <main class="c-page">
    <CreatorHeader :title="w?.title || $t('lists.edit.pageTitle')" back="/dashboard">
      <CreatorStatusBadge v-if="w" :v="w.status" />
      <NuxtLink :to="`/lists/${id}/progress`" class="c-btn">{{ $t('lists.common.progress') }}</NuxtLink>
    </CreatorHeader>
    <p v-if="loading" class="c-mute" role="status">{{ $t('lists.common.loading') }}</p>
    <p v-if="loadErr" class="c-err" role="alert">{{ loadErr }} <button class="c-btn" @click="load(!!w)">{{ $t('lists.common.retry') }}</button></p>
    <p v-if="err" ref="errEl" class="c-err" role="alert">{{ err }} <button v-if="stale" class="c-btn" @click="reload">{{ $t('lists.common.reload') }}</button></p>
    <p v-if="kept" class="c-mute" role="status">{{ $t('lists.common.kept') }}</p>
    <template v-if="w">
      <div v-if="hidden" class="c-card bad c-err" role="alert">{{ $t('lists.edit.hidden', { reason: w.moderation_reason ? $t('lists.common.reasonSuffix', { reason: w.moderation_reason }) : '' }) }} <SupportLink :topic="w.title" /></div>
      <p v-if="closed" ref="closedEl" class="c-mute" tabindex="-1">{{ $t('lists.edit.closedMsg', { state: w.status === 'closed' ? $t('lists.edit.stateClosed') : $t('lists.edit.stateArchived') }) }} <button v-if="w.status === 'archived'" class="c-btn" @click="unarchive">{{ $t('lists.edit.unarchive') }}</button></p>
      <ul v-if="pubErrs.length" class="c-err" role="alert"><li v-for="x in pubErrs" :key="x">{{ x }}</li></ul>

      <div class="c-split"><div>
      <p v-if="!items.length && !loading" class="x-empty">{{ $t('lists.edit.noItems') }}</p>
      <div class="c-grid">
      <article v-for="(i, k) in items" :key="i.id" class="c-card ed-item">
        <div class="c-row">
          <img v-if="i.image_url" class="c-thumb" :src="i.image_url" alt="">
          <div v-else-if="i.image_status === 'pending'" class="c-thumb">{{ $t('lists.edit.processing') }}</div>
          <div v-else class="c-thumb is-empty" aria-hidden="true" />
          <div class="c-grow">
            <strong>{{ i.title }}</strong>
            <div v-if="i.funding_mode === 'support'" class="c-mute">{{ $t('lists.edit.supportLine', { name: i.support?.target?.title ?? $t('lists.edit.supportEnded'), points: i.support?.points ?? '–', qty: i.support?.qty ?? '–' }) }}{{ $t('lists.edit.priority', { p: prio(i.priority) }) }}</div>
            <div v-else-if="i.funding_mode === 'crowdfund'" class="c-mute">{{ $t('lists.edit.crowdLine', { pledged: fmtPts(i.pledged_points), target: fmtPts(i.target_points) }) }}<template v-if="i.funding_deadline">{{ $t('lists.edit.until', { time: fmtTime(i.funding_deadline) }) }}</template>{{ $t('lists.edit.priority', { p: prio(i.priority) }) }}</div>
            <div v-else class="c-mute">{{ $t('lists.edit.qtyLine', { n: i.qty_needed }) }}{{ $t('lists.edit.priority', { p: prio(i.priority) }) }}</div>
            <div v-if="relief" class="c-mute">{{ $t(`org.relief.category.${i.category}`) }} · {{ $t(`org.relief.urgency.${i.urgency}`) }} <template v-if="i.funding_mode !== 'support'"><template v-if="i.funding_mode !== 'crowdfund'"> · {{ $t('org.relief.claimed', { n: i.qty_claimed ?? 0 }) }}</template> · {{ $t('org.relief.received', { n: i.qty_received ?? 0 }) }}</template></div>
            <CreatorStatusBadge v-if="i.image_status === 'pending' || i.image_status === 'rejected'" :v="i.image_status" />
            <div v-if="i.image_status === 'rejected'" class="c-err">{{ $t('lists.edit.imgRejected') }}</div>
          </div>
        </div>
        <div v-if="!closed" class="c-row c-mt ed-act">
          <button class="c-btn" :disabled="k === 0" :aria-label="$t('lists.edit.up')" @click="move(k, -1)"><UiIcon name="arrow-up" :size="18" /></button>
          <button class="c-btn" :disabled="k === items.length - 1" :aria-label="$t('lists.edit.down')" @click="move(k, 1)"><UiIcon name="arrow-down" :size="18" /></button>
          <button class="c-btn ed-edit" @click="openItem(i)">{{ $t('lists.common.edit') }}</button>
          <button v-if="relief" class="c-btn" @click="rcpt = i">{{ $t('org.relief.receiptBtn') }}</button>
          <button class="c-btn danger" @click="del = { ...i }; delErr = ''">{{ $t('lists.edit.delete') }}</button>
        </div>
      </article>
      </div>
      <button v-if="!closed" class="c-btn block c-mb16 ed-add" @click="openItem()"><UiIcon name="plus" :size="16" />{{ $t('lists.edit.addItem') }}</button>
      </div>
      <aside>

      <section v-if="relief" class="c-card">
        <h2 class="c-h2">{{ $t(general ? 'org.relief.gSite' : 'org.relief.site') }}</h2>
        <p class="c-mute">{{ $t('org.relief.siteAddr') }}</p><p><a :href="mapsUrl(w.site_address)" target="_blank" rel="noopener">{{ w.site_address }}</a></p>
        <form v-if="!general" class="c-mb16" @submit.prevent="saveLocation">
          <CreatorSiteLocationPicker v-model="loc" :disabled="w.status === 'archived'" />
          <p v-if="locSaved" class="c-ok" role="status">{{ $t('lists.edit.saved') }}</p>
          <button class="c-btn" :disabled="w.status === 'archived' || !locDirty || busy.loc">{{ $t('org.relief.locSave') }}</button>
          <span v-if="locDirty" class="ed-unsaved" role="status">{{ $t('lists.edit.unsaved') }}</span>
        </form>
        <label v-if="!general" class="c-field"><span>{{ $t('org.relief.permitLabel') }}</span>
          <select name="permit_id" :value="busy.permit_id || w.permit_id" :disabled="!!busy.permit_id" @change="patchList('permit_id', { permit_id: ($event.target as HTMLSelectElement).value })"><option v-for="p in permitOpts" :key="p.id" :value="p.id">{{ p.permit_no }} · {{ p.valid_from }} - {{ p.valid_to }}{{ p.valid_to < taipeiToday() ? ` (${$t('org.relief.permitExpiredOpt')})` : '' }}</option></select>
          <small class="c-mute">{{ $t('org.relief.permitResumeHint') }}</small>
        </label>
        <form class="c-mt12 c-mb16" @submit.prevent="saveRecipient">
          <label class="c-field"><span>{{ $t('org.relief.stRecipient') }}</span><input v-model="rcpt2.name" name="recipient_name" maxlength="50" :disabled="closed"></label>
          <label class="c-field"><span>{{ $t('org.relief.stPhone') }}</span><input v-model="rcpt2.phone" name="recipient_phone" type="tel" maxlength="20" :disabled="closed"></label>
          <small v-if="rcptMask?.has_shipping_address" class="c-mute">{{ $t('org.relief.rcptKeep', { name: rcptMask.recipient_name, phone: rcptMask.phone }) }}</small>
          <button class="c-btn c-mt" :disabled="closed || busy.rcpt || (!rcpt2.name.trim() && !rcpt2.phone.trim())">{{ $t('org.relief.rcptSave') }}</button>
        </form>
        <label class="c-field"><span>{{ $t(general ? 'org.relief.gSiteStatusLabel' : 'org.relief.siteStatusLabel') }}</span>
          <select name="site_status" :value="busy.site_status || w.site_status" :disabled="!!busy.site_status" @change="patchList('site_status', { site_status: ($event.target as HTMLSelectElement).value })"><option v-for="s in ['active', 'paused', 'closed']" :key="s" :value="s">{{ $t(`org.relief.siteStatus.${s}`) }}</option></select>
          <small v-if="items.some(i => i.funding_mode === 'crowdfund')" class="c-mute">{{ $t('org.relief.fundingNoRefundHint') }}</small>
        </label>
      </section>
      <details v-if="!relief" ref="addrEl" class="c-card ed-side" :open="addrOpen" @toggle="addrOpen = ($event.target as HTMLDetailsElement).open">
        <summary>{{ $t('lists.edit.shipSummary') }}<span v-if="w.has_shipping_address" class="c-badge active">{{ $t('lists.edit.filled') }}</span><UiIcon class="ed-plus" name="plus" :size="18" /></summary>
        <CreatorShippingForm :wishlist-id="id" @saved="shippingSaved" />
      </details>

      <!-- 封存後只能取消封存（後端拒絕其他修改），不顯示設定與分享 -->
      <details v-if="w.status !== 'archived'" class="c-card ed-side">
        <summary>{{ $t('lists.edit.settings') }}<UiIcon class="ed-plus" name="plus" :size="18" /></summary>
        <form id="ed-settings" class="c-mt12" @submit.prevent="saveMeta">
          <label class="c-field"><span>{{ $t('lists.edit.name') }}</span><input v-model="meta.title" maxlength="100" required></label>
          <label class="c-field"><span>{{ $t('lists.edit.desc') }}</span><textarea v-model="meta.description" rows="2" /></label>
          <label class="c-field"><span>{{ $t('lists.edit.event') }}</span><input v-model="meta.event_date" type="date"></label>
          <label class="c-field"><span>{{ $t('lists.edit.closes') }}</span><input v-model="meta.closes_at" type="datetime-local"></label>
          <CreatorCoverPicker v-model:preset="coverPreset" v-model:image-key="coverKey" :current-url="w.cover_image_url" @update:preset="pickCover" @update:image-key="pickCover" @busy="coverBusy = $event" />
          <p v-if="coverErr" class="c-err" role="alert">{{ coverErr }} <button v-if="coverKey" type="button" class="c-btn" @click="saveCover">{{ $t('lists.common.retry') }}</button></p>
          <CreatorTtlPicker v-model="meta.claim_ttl_hours" />
          <label v-if="!relief" class="c-switch"><input v-model="meta.show_claimer_names" type="checkbox"><span>{{ $t('lists.edit.showNames') }}<br><small class="c-mute">{{ $t('lists.edit.showNamesHint') }}</small></span></label>
          <CreatorVisibilityPicker v-if="!relief" v-model:visibility="meta.visibility" />
          <CreatorBirthdayNotify v-if="!relief && !w.org_id" v-model="meta.birthday_notify" :visibility="meta.visibility" />
          <template v-if="!relief">
            <label class="c-switch"><input v-model="meta.surprise_mode" type="checkbox" :disabled="w.surprise_locked"><span>{{ $t('lists.edit.surpriseSwitch') }}<br><small class="c-mute">{{ w.surprise_mode ? (w.surprise_locked ? $t('lists.edit.surpriseLocked') : $t('lists.edit.surpriseUnlocked')) : $t('lists.edit.surpriseHint') }}</small></span></label>
            <p v-if="surpriseErr" class="c-err" role="alert">{{ surpriseErr }}</p>
          </template>
          <p v-if="msg" class="c-ok" role="status">{{ msg }}</p>
          <button class="c-btn block" :disabled="coverBusy || busy.meta">{{ $t('lists.edit.saveSettings') }}</button>
        </form>
        <div class="c-row c-mt">
          <button v-if="w.status === 'active'" class="c-btn c-grow" :disabled="!!busy.status" @click="patchList('status', { status: 'closed' }, $t('lists.edit.ended'))">{{ $t('lists.edit.endList') }}</button>
          <button v-if="w.status === 'closed'" class="c-btn c-grow" :disabled="!!busy.status" @click="patchList('status', { status: 'active' }, $t('lists.edit.reopened'))">{{ $t('lists.edit.reopen') }}</button>
        </div>
      </details>
      </aside></div>

      <div v-if="dirty || w.status !== 'archived'" class="c-bottom"><div v-if="dirty" class="ed-dirty">
        <span class="c-grow" role="status">{{ $t('lists.edit.unsaved') }}</span>
        <button type="button" class="c-btn" @click="revert">{{ $t('lists.edit.revert') }}</button>
        <button form="ed-settings" class="c-btn primary" :disabled="coverBusy || busy.meta">{{ $t('lists.edit.saveShort') }}</button>
      </div><div v-else>
        <span v-if="w.status === 'draft' && !items.length" class="c-mute c-small ed-why">{{ $t('lists.edit.needItem') }}</span>
        <button v-if="w.status === 'draft'" class="c-btn primary c-grow" :disabled="!!busy.status || !items.length" @click="publish">{{ busy.status ? $t('lists.edit.publishing') : $t('lists.edit.publish') }}</button>
        <button v-else-if="w.status !== 'archived'" class="c-btn primary c-grow" :disabled="hidden" @click="showShare = true">{{ $t('lists.edit.share') }}</button>
      </div></div>
    </template>

    <CreatorItemSheet :open="sheet" :wishlist-id="id" :item="editing" :prefill="prefill" :relief="relief" :event-date="w?.event_date" :has-address="!!w?.has_shipping_address" @close="sheet = false" @saved="saved" @reload="reloadedItem" @address="openAddress(true)" />
    <CreatorReceiptSheet :org="w?.org_id ?? ''" :item="rcptItem" @close="rcpt = null" @saved="receiptSaved" />
    <CreatorConfirm :open="!!del" :title="$t('lists.edit.delTitle')" :text="$t('lists.edit.delText', { title: del?.title })" :ok="del?.force ? $t('lists.edit.delForce') : $t('lists.edit.delOk')" danger :busy="delBusy" :error="delErr" @close="del = null" @ok="remove(!!del?.force)" />
    <CreatorConfirm :open="revokeAsk" :title="$t('lists.edit.revokeTitle')" :text="$t('lists.edit.revokeText')" :ok="$t('lists.edit.revoke')" danger :busy="revokeBusy" :error="revokeErr" @close="revokeAsk = false" @ok="revokeInvites" />
    <CreatorSheet :open="showShare" :title="$t('lists.edit.shareTitle')" @close="showShare = false">
      <p v-if="w?.status === 'draft'" class="c-err">{{ $t('lists.edit.draftWarn') }}</p>
      <p class="c-mute">{{ visDesc(w?.visibility) }}</p>
      <!-- 私人清單只有自己看得到，不給連結、QR 與分享按鈕 -->
      <p v-if="w?.visibility === 'private'">{{ $t('lists.edit.privateShare') }}</p>
      <template v-else>
      <input id="c-share-input" class="c-input c-mb" :value="shareUrl" readonly :aria-label="$t('lists.edit.shareLink')" @focus="($event.target as HTMLInputElement).select()">
      <label class="c-switch"><input v-model="external" type="checkbox"><span>{{ $t('lists.edit.external') }}</span></label>
      <template v-if="canInvite">
        <label class="c-switch"><input v-model="inviteOn" type="checkbox" :disabled="inviteBusy" @change="toggleInvite()"><span>{{ $t('lists.edit.invite') }}</span></label>
        <p class="c-mute">{{ $t(`lists.edit.invite_${w.visibility}`) }}</p>
        <p v-if="inviteErr" class="c-err" role="alert">{{ inviteErr }}</p>
        <button type="button" class="c-btn c-mb" :disabled="revokeBusy" @click="revokeAsk = true">{{ $t('lists.edit.revoke') }}</button>
        <p v-if="revokedOk" class="c-mute" role="status">{{ $t('lists.edit.revokeDone') }}</p>
      </template>
      <div class="c-row wrap">
        <button v-if="canNativeShare" class="c-btn primary c-grow" @click="nativeShare">{{ $t('lists.edit.nativeShare') }}</button>
        <button class="c-btn c-grow" @click="copy">{{ copied ? $t('lists.edit.copied') : $t('lists.edit.copy') }}</button>
        <a class="c-btn c-grow" :href="lineHref" target="_blank" rel="noopener">{{ $t('lists.edit.line') }}</a>
        <a class="c-btn c-grow" :href="`sms:?&body=${encodeURIComponent(shareUrl)}`">{{ $t('lists.edit.sms') }}</a>
        <a class="c-btn c-grow" :href="mailHref">{{ $t('lists.edit.email') }}</a>
        <a class="c-btn c-grow" :href="waHref" target="_blank" rel="noopener">WhatsApp</a>
        <a class="c-btn c-grow" :href="threadsHref" target="_blank" rel="noopener">Threads</a>
        <a class="c-btn c-grow" :href="`https://www.facebook.com/sharer/sharer.php?u=${encodeURIComponent(shareUrl)}`" target="_blank" rel="noopener">Facebook</a>
      </div>
      <CreatorQr :text="shareUrl" :size="180" />
      </template>
      <button class="c-btn block c-mt" @click="showShare = false">{{ $t('lists.common.close') }}</button>
    </CreatorSheet>
  </main>
</template>
<style scoped>
.ed-item{padding:16px 16px 14px 16px}
.ed-item .c-thumb{width:72px;height:72px}
.ed-item .c-grow strong{font-size:17px;line-height:1.3;display:block}
.ed-act{flex-wrap:wrap;gap:8px;padding-top:12px;border-top:1px dashed var(--line);margin-top:14px}
/* ↑ ↓ 併成一組方塊靠左；編輯／刪除靠右、不撐滿；刪除無框紅字 */
.ed-act>.c-btn:nth-child(-n+2){flex:none;width:44px;padding:0}
.ed-act>.c-btn:nth-child(2){margin-left:-9px}
.ed-act>.ed-edit{margin-left:auto}
.ed-act>.c-btn.danger{border-color:transparent;font-weight:600}
.ed-add{margin-top:16px;border-style:dashed;min-height:52px;background:var(--bg-alt)}
.ed-side{padding:0 18px}
.ed-side>summary{justify-content:space-between;font-size:15px;letter-spacing:.02em;list-style:none}
.ed-side>summary::-webkit-details-marker{display:none}
.ed-plus{flex:none;margin-left:auto;color:var(--red-text);transition:transform var(--t) var(--ease)}
.ed-side[open]>summary .ed-plus{transform:rotate(45deg)}
.ed-side[open]{border-color:var(--ink-line);padding-bottom:18px}
.ed-side[open]>summary{border-bottom:1px solid var(--line);margin-bottom:6px}
@media (max-width:767px){.ed-item .c-thumb{width:60px;height:60px}}
.ed-dirty{align-items:center}
.ed-dirty>span,.ed-unsaved{font:600 12px/1.3 var(--mono);letter-spacing:.06em;color:var(--red-text)}
.ed-dirty>.c-btn{flex:none}
.ed-unsaved{display:inline-block;margin-left:12px}
.ed-why{flex:none;align-self:center;max-width:45%}
</style>
