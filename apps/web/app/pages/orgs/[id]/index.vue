<script setup lang="ts">
// 組織後台總覽：事件與據點；owner / coordinator 可新增，volunteer 唯讀
definePageMeta({ middleware: 'auth' })
const { t } = useI18n()
useHead({ title: () => t('org.console.title') })
const { api } = useApi()
const id = useRoute().params.id as string
const charityOn = await useCharityEnabled() // 公益清單 = 沒有事件與許可的組織清單
const { orgs, current, adopt } = useOrgMode()
const role = computed(() => orgs.value.find(o => o.id === id)?.role)
const canEdit = computed(() => role.value === 'owner' || role.value === 'coordinator')
const org = ref<any>(null), sites = ref<any[]>([]), events = ref<any[]>([])
// 撤銷 / 退件後新增會被後端以 ORG_NOT_VERIFIED 擋下：直接說明原因並隱藏新增入口
const verified = computed(() => org.value?.verification_status === 'verified')
// 「接下來」：只給有權新增的角色；「讓據點上線」連到第一個未上線據點的編輯頁，尚無據點時連到新增據點
const steps = computed(() => nextSteps(events.value, sites.value, { hasPermit: hasValid.value, charity: charityOn.value }))
const showNext = computed(() => canEdit.value && verified.value && steps.value.some(s => !s.done))
const newList = `/orgs/${id}/sites/new?general=1`
const nextTo = (k: string) => k === 'event' ? `/orgs/${id}/events/new` : k === 'list' || (k === 'liveList' && !sites.value.length) ? newList : k === 'site' || !sites.value.length ? `/orgs/${id}/sites/new` : `/lists/${(sites.value.find(s => s.status !== 'active') ?? sites.value[0]).id}/edit`
const loading = ref(true), err = ref(''), msg = ref(''), busy = ref(false)
const permits = ref<any[]>([])
const permit = reactive({ permit_no: '', valid_from: '', valid_to: '' })
const permitFile = ref<File | null>(null)
const today = taipeiToday()
const expired = (p: any) => p.valid_to < today
const soon = (p: any) => (p.status === 'approved' && !expired(p) ? permitDaysLeft(p.valid_to, today) : null)
const usable = (p: any) => p.status === 'approved' && p.valid_from <= today && !expired(p)
const hasValid = computed(() => permits.value.some(usable))
// 未關閉、但綁著失效許可的據點：可一鍵換成有效許可
const stale = computed(() => staleSites(sites.value, permits.value, usable))
// 沒有有效許可就不能開救災事件 / 據點（後端會擋）：隱藏入口並說明，公益清單不受影響
const reliefOk = computed(() => hasValid.value)
const hasGeneral = computed(() => sites.value.some(s => !s.event_id))
// 已通過組織的 owner 可維護公開簡介與聯絡方式（不重審）；只送有改的欄位
const PROFILE = ['website', 'intro', 'contact_name', 'contact_title', 'contact_phone', 'public_email', 'public_phone']
const profile = reactive<Record<string, string>>({}), profileMsg = ref(''), profileErr = ref('')
const fillProfile = () => PROFILE.forEach((f) => { profile[f] = org.value?.[f] ?? '' })
async function saveProfile() {
  err.value = profileMsg.value = profileErr.value = ''; busy.value = true
  // 這三欄後端不接受空字串（422）：還原並說明；其餘欄位送 '' 即清空
  const cleared = ['contact_name', 'contact_phone', 'public_email'].filter(f => !profile[f]?.trim() && org.value[f])
  cleared.forEach((f) => { profile[f] = org.value[f] })
  if (cleared.length) profileErr.value = `${cleared.map(f => t(`org.apply.f.${f}`)).join('、')}：${t('errors.fields.REQUIRED')}`
  try {
    const body = Object.fromEntries(PROFILE.map(f => [f, profile[f]?.trim() ?? '']).filter(([f, v]) => v !== (org.value[f!] ?? '')))
    if (Object.keys(body).length) {
      const sent = { ...profile }
      const r = await api<any>(`/orgs/${id}`, { method: 'PATCH', body })
      org.value = { ...r, logo_url: org.value.logo_url } // Logo 由 setLogo 管，避免舊回應蓋掉
      PROFILE.forEach((f) => { if (profile[f] === sent[f]) profile[f] = org.value?.[f] ?? '' }) // 等待中新打的字不蓋掉
    }
    if (!cleared.length || Object.keys(body).length) profileMsg.value = t('org.console.profileSaved')
  } catch (e) { err.value = errMsg(e) } finally { busy.value = false }
}
// Logo：上傳元件取得 key 後立即掛上（null＝移除）；verified 改 Logo 不重審
const logoReset = ref(0), logoErr = ref(''), logoRetry = ref<string | null>(null)
let logoSeq = 0, logoTail: Promise<unknown> = Promise.resolve()
async function setLogo(k: string | null) {
  const mine = ++logoSeq, prev = org.value.logo_url
  logoErr.value = profileMsg.value = ''; logoRetry.value = null
  if (!k) { org.value.logo_url = null; logoReset.value++ }
  const send = logoTail.then(() => api<any>(`/orgs/${id}`, { method: 'PATCH', body: { logo_key: k } }))
  logoTail = send.catch(() => {})
  try {
    const r = await send
    if (mine === logoSeq) org.value.logo_url = r?.logo_url ?? null
  } catch (e) {
    if (mine !== logoSeq) return
    // 重掛上傳元件，拿掉沒掛上的預覽與「完成」
    org.value.logo_url = prev; logoErr.value = errMsg(e); logoRetry.value = k; logoReset.value++
  }
}
const loadPermits = async () => { permits.value = await api(`/orgs/${id}/permits`) }
if (current.value !== id) adopt(id)
onMounted(async () => {
  try {
    ;[org.value, sites.value, events.value] = await Promise.all([api(`/orgs/${id}`), api(`/orgs/${id}/sites`), api(`/orgs/${id}/events`)])
    fillProfile(); await loadPermits()
  } catch (e) { err.value = errMsg(e) } finally { loading.value = false }
  if (location.hash === '#permits') nextTick(() => document.getElementById('permits')?.scrollIntoView()) // 區塊載入後才渲染，瀏覽器原生錨點跳不到
})
async function addPermit() {
  err.value = msg.value = ''; busy.value = true
  try {
    const bad = docFileError(permitFile.value!)
    if (bad) { err.value = t(bad); return }
    await addPermitWithDoc(api, id, permit, permitFile.value!)
    Object.assign(permit, { permit_no: '', valid_from: '', valid_to: '' }); permitFile.value = null
    await loadPermits(); msg.value = t('org.console.permitSaved')
  } catch (e) { err.value = errMsg(e) } finally { busy.value = false }
}
async function applyPermit(pid: string) {
  err.value = msg.value = ''; busy.value = true
  try {
    const r = await api<any>(`/orgs/${id}/permits/${pid}/apply`, { method: 'POST' })
    sites.value = await api(`/orgs/${id}/sites`); msg.value = t('org.console.permitApplied', { n: r.updated })
  } catch (e) { err.value = errMsg(e) } finally { busy.value = false }
}
</script>

<template>
  <main class="c-page oh">
    <CreatorHeader :title="org?.display_name || $t('org.console.title')" />
    <p v-if="err" class="c-err c-errbox" role="alert">{{ err }}</p>
    <p v-if="loading" class="c-mute oe-load" role="status">{{ $t('org.apply.loading') }}</p>
    <template v-else-if="org">
      <div v-if="!verified" class="c-err" role="status">
        <p>{{ $t('org.console.notVerified') }}</p>
        <p v-if="org.review_note">{{ $t('org.console.notVerifiedReason', { note: org.review_note }) }}</p>
        <NuxtLink to="/org/apply">{{ $t('org.console.toApply') }}</NuxtLink>
      </div>
      <nav class="c-row oh-nav">
        <NuxtLink :to="`/orgs/${id}/members`" class="c-btn">{{ $t('org.console.members') }}</NuxtLink>
        <NuxtLink v-if="canEdit" :to="`/orgs/${id}/audit`" class="c-btn">{{ $t('org.audit.link') }}</NuxtLink>
      </nav>

      <!-- 通過審核後的下一步：由本頁已載入的事件與據點推導，三步都完成就不顯示 -->
      <section v-if="showNext" class="c-card oh-sec">
        <h2 class="c-h2">{{ $t('org.console.nextTitle') }}</h2>
        <ul class="c-list oh-list oh-next">
          <li v-for="s in steps" :key="s.key" :class="{ done: s.done }">
            <UiIcon v-if="s.done" name="check" :size="16" class="oh-tick" />
            <strong v-if="s.done">{{ $t(`org.console.next.${s.key}`) }}</strong>
            <NuxtLink v-else :to="nextTo(s.key)" class="oh-go">{{ $t(`org.console.next.${s.key}`) }}<UiIcon name="arrow-right" :size="14" /></NuxtLink>
          </li>
        </ul>
      </section>

      <section class="c-card oh-sec">
        <h2 class="c-h2">{{ $t('org.console.events') }}<b class="oh-count" aria-hidden="true">{{ String(events.length).padStart(2, '0') }}</b></h2>
        <NuxtLink v-if="canEdit && verified && reliefOk" :to="`/orgs/${id}/events/new`" class="c-btn primary">{{ $t('org.console.newEvent') }}</NuxtLink>
        <p v-else-if="canEdit && verified" class="c-mute">{{ $t('org.console.noPermitRelief') }}</p>
        <p v-if="!events.length" class="c-mute">{{ $t('org.console.noEvents') }}</p>
        <ul class="c-list oh-list">
          <li v-for="e in events" :key="e.id">
            <strong>{{ e.name }}</strong>
            <span v-if="e.moderation_status === 'hidden'" class="c-badge hidden">{{ $t('org.console.eventHidden') }}</span>
            <span class="c-mute">{{ e.occurred_on }}　{{ (e.counties ?? []).join('、') }}</span>
            <span v-if="e.moderation_status === 'hidden' && e.moderation_reason" class="c-mute">{{ $t('org.console.eventHiddenReason', { reason: e.moderation_reason }) }}</span>
            <span v-if="canEdit && e.created_by_org === id && e.moderation_status !== 'hidden'" class="oh-acts">
              <NuxtLink :to="`/orgs/${id}/events/${e.id}/edit`">{{ $t('org.console.edit') }}</NuxtLink>
            </span>
          </li>
        </ul>
      </section>

      <section class="c-card oh-sec">
        <h2 class="c-h2">{{ $t(charityOn || hasGeneral ? 'org.console.sitesAndLists' : 'org.console.sites') }}<b class="oh-count" aria-hidden="true">{{ String(sites.length).padStart(2, '0') }}</b></h2>
        <div v-if="canEdit && verified && (reliefOk || charityOn)" class="oh-btns">
          <NuxtLink v-if="reliefOk" :to="`/orgs/${id}/sites/new`" class="c-btn primary">{{ $t('org.console.newSite') }}</NuxtLink>
          <NuxtLink v-if="charityOn" :to="newList" :class="['c-btn', { primary: !reliefOk }]">{{ $t('org.console.newList') }}</NuxtLink>
        </div>
        <p v-if="!sites.length" class="c-mute">{{ $t(charityOn || hasGeneral ? 'org.console.noSitesOrLists' : 'org.console.noSites') }}</p>
        <ul class="c-list oh-list">
          <li v-for="s in sites" :key="s.id">
            <strong>{{ s.title }}</strong>
            <span class="oh-tags"><span v-if="!s.event_id" class="c-badge oh-kind">{{ $t('org.console.kindList') }}</span><CreatorStatusBadge v-if="s.site_status" :v="s.site_status" :label="$t(`org.relief.siteStatus.${s.site_status}`)" /></span>
            <span class="c-mute">{{ s.site_address }}</span>
            <span v-if="!s.items_total" class="c-mute oh-stat"><NuxtLink v-if="canEdit" :to="`/lists/${s.id}/edit`">{{ $t('org.console.noItems') }}</NuxtLink><template v-else>{{ $t('org.console.noItems') }}</template></span>
            <span v-else class="c-mute oh-stat">{{ $t('org.console.siteStat', { open: s.items_open, recv: s.received_total }) }}</span>
            <span v-if="s.paused_reason" class="c-mute oh-why">{{ $t(`org.console.pausedReason.${s.paused_reason}`) }}</span>
            <span class="oh-acts">
              <NuxtLink v-if="canEdit" :to="`/lists/${s.id}/edit`">{{ $t('org.console.edit') }}</NuxtLink>
              <NuxtLink :to="`/orgs/${id}/sites/${s.id}/receipts`">{{ $t('org.console.receipts') }}</NuxtLink>
              <NuxtLink :to="`/s/${s.slug}`">{{ $t('org.console.publicPage') }}</NuxtLink>
            </span>
          </li>
        </ul>
      </section>

      <section id="permits" class="c-card oh-sec">
        <h2 class="c-h2">{{ $t('org.console.permits') }}<b class="oh-count" aria-hidden="true">{{ String(permits.length).padStart(2, '0') }}</b></h2>
        <p v-if="!hasValid" class="c-mute">{{ $t('org.console.permitsNone') }}</p>
        <ul class="c-list oh-list">
          <li v-for="p in permits" :key="p.id">
            <strong>{{ p.permit_no }}</strong>
            <span><span :class="['c-badge', p.status]">{{ $t(`org.console.permitSt.${p.status}`) }}</span> <span v-if="p.status === 'approved' && expired(p)" class="c-badge">{{ $t('org.console.permitExpired') }}</span> <span v-if="soon(p) !== null" class="c-badge">{{ soon(p) === 0 ? $t('org.console.permitToday') : $t('org.console.permitDaysLeft', { n: soon(p) }, soon(p)!) }}</span></span>
            <span class="c-mute">{{ p.valid_from }} ~ {{ p.valid_to }}</span>
            <span v-if="p.review_note" class="c-mute">{{ $t('org.console.permitNote', { note: p.review_note }) }}</span>
            <button v-if="canEdit && usable(p) && stale.length" type="button" class="c-btn oh-apply" :disabled="busy" @click="applyPermit(p.id)">{{ $t('org.console.permitApply', { n: stale.length }) }}</button>
          </li>
        </ul>
        <p v-if="msg" class="c-ok oh-msg" role="status">{{ msg }}</p>
        <form v-if="role === 'owner' && org.verification_status === 'verified'" class="oh-form" @submit.prevent="addPermit">
          <label class="c-field"><span>{{ $t('org.apply.permitNo') }}</span><input v-model="permit.permit_no" name="permit_no" required></label>
          <label class="c-field"><span>{{ $t('org.apply.validFrom') }}</span><input v-model="permit.valid_from" name="valid_from" type="date" required></label>
          <label class="c-field"><span>{{ $t('org.apply.validTo') }}</span><input v-model="permit.valid_to" name="valid_to" type="date" required></label>
          <label class="c-field"><span>{{ $t('org.apply.permitDoc') }}</span><span class="oh-file" :class="{ off: busy }"><input type="file" name="permit_file" accept="application/pdf,image/jpeg,image/png" :disabled="busy" @change="permitFile = ($event.target as HTMLInputElement).files?.[0] ?? null"><span class="oh-file-btn" aria-hidden="true">{{ $t('org.apply.chooseFile') }}</span><span class="oh-file-name" :class="{ on: permitFile }" aria-hidden="true">{{ permitFile?.name || $t('org.apply.noFile') }}</span></span></label>
          <button class="c-btn primary" :disabled="busy || !permit.permit_no || !permit.valid_from || !permit.valid_to || !permitFile">{{ $t('org.apply.addPermit') }}</button>
        </form>
      </section>

      <section v-if="role === 'owner' && verified" class="c-card oh-sec">
        <h2 class="c-h2">{{ $t('org.console.profile') }}</h2>
        <p class="c-mute">{{ $t('org.console.profileHint') }}</p>
        <CreatorImageUploader :key="logoReset" purpose="cover" :label="$t('org.apply.logo')" :current-url="org.logo_url" @update:model-value="setLogo" />
        <button v-if="org.logo_url" type="button" class="c-btn" @click="setLogo(null)">{{ $t('org.apply.logoRemove') }}</button>
        <p v-if="logoErr" class="c-err" role="alert">{{ logoErr }} <button v-if="logoRetry" type="button" class="c-btn" @click="setLogo(logoRetry)">{{ $t('lists.common.retry') }}</button></p>
        <form class="oh-prof" @submit.prevent="saveProfile">
          <label v-for="f in PROFILE" :key="f" class="c-field" :class="{ 'oh-wide': f === 'intro' }">
            <span>{{ $t(`org.apply.f.${f}`) }}</span>
            <textarea v-if="f === 'intro'" v-model="profile[f]" :name="f" rows="4" maxlength="2000" />
            <input v-else v-model="profile[f]" :name="f" :type="f === 'public_email' ? 'email' : f.endsWith('phone') ? 'tel' : 'text'" autocomplete="off">
          </label>
          <p v-if="profileErr" class="c-err oh-wide" role="alert">{{ profileErr }}</p>
          <p v-if="profileMsg" class="c-ok oh-wide" role="status">{{ profileMsg }}</p>
          <button class="c-btn primary" :disabled="busy">{{ $t('org.console.profileSave') }}</button>
        </form>
      </section>
    </template>
  </main>
</template>

<style scoped>
.oh-form{display:grid;gap:0 20px;margin-top:8px;margin-bottom:18px;padding-top:20px;border-top:1px dashed var(--ink-line)}
@media (min-width:900px){
  .oh-form{grid-template-columns:repeat(3,minmax(0,1fr))}
  .oh-form>.c-field:nth-child(4),.oh-form>.c-btn,.oh-form>p,.oh-form>.c-err{grid-column:1/-1}
  .oh-form>.c-btn{justify-self:start}
}
.oh-file{margin-bottom:0;letter-spacing:0;position:relative;display:flex;align-items:center;gap:14px;box-sizing:border-box;width:100%;min-height:64px;padding:12px 16px;border:1px dashed var(--ink-line);background:var(--hatch),var(--bg-alt);color:var(--mute);font:500 12px var(--mono);cursor:pointer}
.oh-file input{position:absolute;inset:0;width:100%;height:100%;min-height:0;opacity:0;cursor:pointer;padding:0;border:0}
.oh-file:focus-within{outline:2px solid var(--red);outline-offset:2px}
.oh-file.off{opacity:.5;cursor:progress}
.oh-file-btn{flex:none;display:inline-flex;align-items:center;min-height:40px;padding:0 16px;border:1px solid var(--ink-line);background:var(--card);color:var(--fg);font:700 13px var(--font);letter-spacing:.06em}
.oh-file-name{min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.oh-file-name.on{color:var(--fg)}
.oh-form>.c-btn{min-height:48px}
.oh-prof{display:grid;gap:0 20px;margin-top:16px}
.oh-prof>.c-btn{justify-self:start;min-height:48px}
@media (min-width:900px){.oh-prof{grid-template-columns:repeat(2,minmax(0,1fr))}.oh-prof>.oh-wide,.oh-prof>.c-btn{grid-column:1/-1}}
.oh-list .c-badge.approved{color:var(--ok);border-color:currentColor}
.oh-list .c-badge.pending{color:var(--red-text);border-color:currentColor}
.oh-stat{font-family:var(--mono)}
.oh-stat a{padding:0;min-height:0}
.oe-load{padding:28px 0;font:600 12px var(--mono);letter-spacing:.14em}

.oh-list li>.oh-apply{grid-column:1/-1;justify-self:start}
.oh-msg{margin-top:12px}
/* 與 .oh-list li（含 768px 以上的三欄規則）同為 .oh-list 下，加 .oh-list 提高權重，否則勾與文字會被排到不同列 */
.oh-list.oh-next li{grid-template-columns:auto 1fr;min-height:44px}
.oh-list.oh-next li>strong,.oh-list.oh-next li>.oh-go{grid-column:2}
.oh-list.oh-next li:not(.done)>.oh-go{grid-column:1/-1}
.oh-list.oh-next li>strong{font-size:15px}
.oh-next li.done>strong{color:var(--mute);text-decoration:line-through;text-decoration-thickness:1px}
.oh-tick{color:var(--ok)}
.oh-go{display:inline-flex;align-items:center;gap:6px;min-height:44px;font-size:14px;font-weight:700;text-decoration:underline;text-decoration-color:var(--red);text-underline-offset:4px}
.oh-nav{margin-bottom:8px}
.oh-nav .c-btn{min-height:44px}
/* 區塊：墨線＋小標＋右側計數，不用卡中卡 */
.oh-sec{border:0;border-top:1px solid var(--ink-line);background:transparent;padding:0;margin:0 0 36px}
.oh-sec>.c-h2{margin:0;padding:14px 0 12px;border-bottom:1px solid var(--line);font-size:16px;font-weight:800}
.oh-count{margin-left:auto;font:700 12px var(--mono);letter-spacing:.08em;font-variant-numeric:tabular-nums;color:var(--mute);border:1px solid var(--line);padding:2px 8px}
.oh-sec>.c-btn{margin-top:16px}
.oh-sec>.c-mute{margin:14px 0 4px;font-size:13px}
.oh-list{list-style:none;padding:0;margin:0;display:block}
.oh-list li{display:grid;grid-template-columns:auto 1fr;gap:4px 12px;align-items:center;padding:12px 0;border-top:1px solid var(--line);animation:none}
.oh-list li:first-child{border-top:0}
.oh-list li>strong{font-size:16px;grid-column:1}
.oh-list li>.c-mute{grid-column:1/-1;font:500 12px/1.5 var(--mono);letter-spacing:.03em}
.oh-list li>.c-badge{grid-column:2;justify-self:start}
.oh-tags{grid-column:2;justify-self:start;display:inline-flex;flex-wrap:wrap;align-items:center;gap:6px 8px}
.oh-btns{display:flex;flex-wrap:wrap;gap:12px;margin-top:16px}
.oh-btns .c-btn{margin-top:0}
.oh-list li>.oh-why{color:var(--red-text)}
.oh-acts{grid-column:1/-1;display:flex;flex-wrap:wrap;margin-top:2px}
.oh-acts a{display:inline-flex;align-items:center;min-height:44px;padding:0 12px 0 0;margin-right:12px;border-right:1px solid var(--line);font-size:14px;font-weight:700;text-decoration:underline;text-decoration-color:var(--red);text-underline-offset:4px}
.oh-acts a:last-child{border-right:0}
@media (min-width:768px){
  .oh-list li{grid-template-columns:auto auto 1fr}
  .oh-list li>.c-badge,.oh-tags{grid-column:2}
  .oh-acts{grid-column:3;grid-row:1/3;justify-self:end;margin:0;flex-wrap:nowrap;white-space:nowrap}
  .oh-list li>.c-mute{grid-column:1/3}
}
</style>
