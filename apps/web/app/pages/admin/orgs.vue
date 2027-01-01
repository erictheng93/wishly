<script setup lang="ts">
import '~/assets/console.css' // 後台台帳／KPI 樣式（.c-admin、.k-）
// 公益組織與勸募許可審核：組織 pending → 核准 / 補件 / 退件；已通過者退件即撤銷（據點下架，二次確認）；許可可核准 / 退件，已核准者退件即撤銷（據點暫停）
definePageMeta({ middleware: 'staff', staffRole: 'moderator' })
const { t, te } = useI18n()
useHead({ title: () => t('admin.orgs.title') })
const { api } = useApi()
const charityOn = ref(false) // 不 await：頁面不必等 /public/status 才出現，提示晚一點出來即可
useCharityEnabled().then((c) => { charityOn.value = c.value })
const STATUSES = ['pending', 'pending_permits', 'needs_changes', 'verified', 'rejected']
// 可標記補件的欄位（後端 FLAGGABLE）；標籤沿用申請表 org.apply.f.*，其餘三項用 admin.orgs.flag.*
const FLAGS = ['legal_name', 'display_name', 'org_type', 'tax_id', 'registration_no', 'authority', 'website', 'intro', 'logo_key', 'rep_name', 'contact_name', 'contact_title', 'contact_phone', 'public_email', 'public_phone', 'documents', 'permits']
const show = (f: string, v: any) => v == null || v === '' ? '—' : f === 'org_type' ? t(`org.apply.type.${v}`, String(v)) : v
const flagLabel = (f: string) => t(['logo_key', 'documents', 'permits'].includes(f) ? `admin.orgs.flag.${f}` : `org.apply.f.${f}`)
const qs = useRoute().query.status
const status = ref(typeof qs === 'string' && STATUSES.includes(qs) ? qs : 'pending')
const today = new Date().toISOString().slice(0, 10)
// 沒有任何有效（已核准且未過期）許可：通過後只能開公益清單
const noValidPermit = (permits: any[]) => !permits.some(p => p.status === 'approved' && p.valid_to >= today)
const now = Date.now()// 等待天數以載入頁面當下計
const rows = ref<any[]>([]), cursor = ref<string | null>(null), loading = ref(false)
const err = ref(''), msg = ref(''), dErr = ref('') // dErr：展開的詳情內的錯誤（下載、載入詳情），顯示在卡片內而非頁首

let seq = 0, lastMore = false // 較慢回來的舊請求不可蓋掉新列表
async function load(more = false) {
  const my = ++seq
  lastMore = more
  loading.value = true; err.value = ''
  try {
    const r = await api('/admin/orgs', { query: { status: status.value || undefined, limit: 20, cursor: more ? cursor.value : undefined } })
    if (my !== seq) return
    rows.value = more ? [...rows.value, ...r.data] : r.data; cursor.value = r.next_cursor ?? null
  } catch (e) { if (my === seq) err.value = errMsg(e) } finally { if (my === seq) loading.value = false }
}
watch(status, () => { openId.value = null; load() })
onMounted(async () => { await load(); if (typeof qOpen === 'string') await openById(qOpen) })
// 從檢舉後台連過來（?open=組織 id）：展開該組織；不在目前頁就以詳情補一列
const qOpen = useRoute().query.open
async function openById(id: string) {
  let o = rows.value.find(r => r.id === id)
  if (!o) {
    try { o = (await api(`/admin/orgs/${id}`)).org; rows.value = [o, ...rows.value] } catch (e) { err.value = errMsg(e); return }
  }
  await toggle(o)
  nextTick(() => document.querySelector(`[data-org="${id}"]`)?.scrollIntoView({ block: 'start' }))
}

// 詳情
const openId = ref<string | null>(null), detail = ref<any>(null), dLoading = ref(false)
async function toggle(o: any) {
  if (openId.value === o.id) { openId.value = null; return }
  openId.value = o.id; detail.value = null; dErr.value = ''; await reloadDetail()
}
async function reloadDetail() {
  dLoading.value = true; dErr.value = ''
  try { detail.value = await api(`/admin/orgs/${openId.value}`) }
  catch (e) { dErr.value = errMsg(e) } finally { dLoading.value = false }
}
async function download(orgId: string, d: any) {
  dErr.value = ''
  try {
    const blob = await api<Blob>(`/orgs/${orgId}/documents/${d.id}`, { responseType: 'blob' })
    const a = document.createElement('a')
    a.href = URL.createObjectURL(blob)
    a.download = `${d.kind}-${d.id}.${d.content_type === 'application/pdf' ? 'pdf' : d.content_type === 'image/png' ? 'png' : 'jpg'}`
    document.body.appendChild(a); a.click(); a.remove()
    setTimeout(() => URL.revokeObjectURL(a.href), 0)
  } catch (e) { dErr.value = errMsg(e) }
}

// 審核 / 恢復成功後只更新該組織：先套確定的欄位，再以詳情回應補齊（重抓清單會丟掉已載入的分頁與捲動）
async function refreshOrg(orgId: string | null, patch: Record<string, any>) {
  const row = () => rows.value.find(r => r.id === orgId)
  Object.assign(row() ?? {}, patch)
  if (openId.value === orgId) {
    if (detail.value?.org.id === orgId) Object.assign(detail.value.org, patch)
    await reloadDetail()
    const d = detail.value
    if (d?.org.id === orgId) Object.assign(row() ?? {}, d.org, { pending_permits: d.permits.filter((p: any) => p.status === 'pending').length })
  }
  if (loading.value) load(lastMore)
}

// 審核動作：kind=org 或 permit；revoke 為已通過 / 已核准者的退件
type Act = { kind: 'org' | 'permit', id: string, expectedStatus: string, decision: 'approve' | 'needs_changes' | 'reject', revoke: boolean, name: string, step: 1 | 2 }
const act = ref<Act | null>(null)
const note = ref(''), flagged = ref<string[]>([]), busy = ref(false), aerr = ref('')
function open(kind: Act['kind'], target: any, decision: Act['decision']) {
  const expectedStatus = kind === 'org' ? target.verification_status : target.status
  const revoke = decision === 'reject' && (expectedStatus === 'verified' || expectedStatus === 'approved')
  act.value = { kind, id: target.id, expectedStatus, decision, revoke, name: kind === 'org' ? target.display_name : target.permit_no, step: 1 }
  note.value = ''; flagged.value = []; aerr.value = ''
}
const actKey = computed(() => (act.value?.revoke ? 'revoke' : act.value?.decision) ?? '')
const title = computed(() => act.value ? t(`admin.orgs.${act.value.kind}Action.${actKey.value}`) : '')
const text = computed(() => {
  const a = act.value; if (!a) return ''
  if (a.kind === 'permit') return t(`admin.orgs.confirm.permit${a.decision === 'approve' ? 'Approve' : a.revoke ? 'Revoke' : 'Reject'}`, { no: a.name })
  return t(`admin.orgs.confirm.${a.revoke && a.step === 2 ? 'revoke2' : actKey.value}`, { name: a.name, n: detail.value?.org.live_sites ?? 0 })
})
const reasonTooShort = computed(() => act.value?.decision === 'reject' && Array.from(note.value.trim()).length < 5)
async function submit() {
  const a = act.value!
  if (reasonTooShort.value) { aerr.value = t('admin.orgs.noteRequired'); return }
  if (a.revoke && a.kind === 'org' && a.step === 1) { a.step = 2; aerr.value = ''; return } // 撤銷組織：二次確認
  if (a.decision === 'needs_changes' && !flagged.value.length) { aerr.value = t('admin.orgs.flagRequired'); return }
  busy.value = true; aerr.value = ''
  try {
    const body: any = { decision: a.decision, expected_status: a.expectedStatus, note: note.value.trim() || undefined }
    if (a.decision === 'needs_changes') body.flagged_fields = flagged.value
    const orgId = a.kind === 'org' ? a.id : openId.value
    const res = await api(a.kind === 'org' ? `/admin/orgs/${a.id}/review` : `/admin/permits/${a.id}/review`, { method: 'POST', body })
    act.value = null; msg.value = t('admin.orgs.done')
    const p = a.kind === 'permit' && detail.value?.permits.find((x: any) => x.id === a.id)
    if (p && res?.status) p.status = res.status
    await refreshOrg(orgId, a.kind === 'org' && res?.verification_status ? { verification_status: res.verification_status } : {})
  } catch (e: any) {
    if (e.code === 'VALIDATION_FAILED' && e.errors?.[0]?.pointer === '/note') { a.step = 1; aerr.value = errMsg(e) } // 後端格式檢查比前端嚴：退回有輸入框的第一步
    else if (e.code === 'INVALID_STATE') { act.value = null; await load(); err.value = t('admin.orgs.stale'); if (openId.value) await reloadDetail() }
    else aerr.value = errMsg(e)
  } finally { busy.value = false }
}

// 恢復認證：撤銷後 7 天內（restorable_until 未到）可恢復；理由必填
const restoring = ref(false), rNote = ref(''), rBusy = ref(false), rErr = ref('')
const restoreRes = ref<{ restored: number, skipped: { slug: string, reason: string }[] } | null>(null)
const canRestore = (o: any) => !!o.restorable_until && new Date(o.restorable_until).getTime() > Date.now()
const skipReason = (r: string) => te(`admin.orgs.restore.skip.${r}`) ? t(`admin.orgs.restore.skip.${r}`) : r
function openRestore() { rNote.value = ''; rErr.value = ''; restoring.value = true }
async function submitRestore() {
  if (!rNote.value.trim()) { rErr.value = t('admin.orgs.restore.reasonRequired'); return }
  rBusy.value = true; rErr.value = ''
  try {
    const orgId = openId.value
    const r = await api(`/admin/orgs/${orgId}/restore`, { method: 'POST', body: { reason: rNote.value.trim() } })
    restoring.value = false; restoreRes.value = { restored: r.restored?.length ?? 0, skipped: r.skipped ?? [] }; msg.value = ''
    await refreshOrg(orgId, { verification_status: 'verified', restorable_until: null, revoked_at: null })
  } catch (e) { rErr.value = errMsg(e) } finally { rBusy.value = false } // 409（逾期或未撤銷）顯示伺服器訊息
}
</script>
<template>
  <main class="c-page c-admin">
    <CreatorHeader :title="$t('admin.orgs.title')" back="/admin" />
    <label class="c-field c-narrow"><span>{{ $t('admin.orgs.statusLabel') }}</span>
      <select v-model="status" :disabled="loading">
        <option value="">{{ $t('admin.orgs.all') }}</option>
        <option v-for="s in STATUSES" :key="s" :value="s">{{ $t(`admin.orgs.status.${s}`) }}</option>
      </select>
    </label>
    <p v-if="err" class="c-err" role="alert">{{ err }} <button class="c-btn" @click="load()">{{ $t('admin.orgs.retry') }}</button></p>
    <p v-if="msg" class="c-ok" role="status">{{ msg }}</p>
    <div v-if="restoreRes" class="c-ok" role="status">
      <p>{{ $t('admin.orgs.restore.done', { n: restoreRes.restored }) }}</p>
      <ul v-if="restoreRes.skipped.length"><li v-for="s in restoreRes.skipped" :key="s.slug">{{ s.slug }}：{{ skipReason(s.reason) }}</li></ul>
    </div>
    <p v-if="loading && !rows.length" class="c-mute" role="status">{{ $t('admin.orgs.loading') }}</p>
    <p v-else-if="!rows.length && !err" class="c-center c-mute">{{ $t('admin.orgs.empty') }}</p>
    <article v-for="o in rows" :key="o.id" class="c-card" :data-org="o.id">
      <div class="c-row"><strong class="c-grow">{{ o.display_name }}</strong><span v-if="o.pending_permits" class="c-badge pending">{{ $t('admin.orgs.pendingPermits', { n: o.pending_permits }) }}</span><span v-if="o.verification_status === 'pending' && o.submitted_at" class="c-badge" :class="isReviewOverdue(o.submitted_at, now) ? 'overdue' : 'pending'">{{ $t(isReviewOverdue(o.submitted_at, now) ? 'admin.orgs.overdue' : 'admin.orgs.waited', { n: workdaysWaited(o.submitted_at, now) }) }}</span><span class="c-badge" :class="o.verification_status">{{ $t(`admin.orgs.status.${o.verification_status}`, o.verification_status) }}</span></div>
      <div class="c-mute">{{ o.legal_name }} · {{ $t('admin.orgs.submittedAt') }} {{ fmtTime(o.submitted_at) }}</div>
      <button class="c-btn c-mt" @click="toggle(o)">{{ openId === o.id ? $t('admin.orgs.close') : $t('admin.orgs.view') }}</button>

      <div v-if="openId === o.id" class="c-mt">
        <p v-if="dLoading && detail?.org.id !== o.id" class="c-mute" role="status">{{ $t('admin.orgs.detailLoading') }}</p>
        <p v-else-if="dErr && detail?.org.id !== o.id" class="c-err" role="alert">{{ dErr }} <button class="c-btn" @click="reloadDetail">{{ $t('admin.orgs.retry') }}</button></p>
        <template v-else-if="detail?.org.id === o.id">
          <p v-if="dErr" class="c-err" role="alert">{{ dErr }}</p>
          <dl class="c-dl ao-dl">
            <template v-for="f in FLAGS.filter(f => f !== 'documents' && f !== 'permits' && f !== 'logo_key')" :key="f">
              <dt>{{ flagLabel(f) }}</dt><dd>{{ show(f, detail.org[f]) }}</dd>
            </template>
            <dt>{{ flagLabel('logo_key') }}</dt><dd><img v-if="detail.org.logo_url" class="ao-logo" :src="detail.org.logo_url" alt=""><template v-else>—</template></dd>
            <template v-if="detail.org.review_note"><dt>{{ $t('admin.orgs.reviewNote') }}</dt><dd>{{ detail.org.review_note }}</dd></template>
          </dl>

          <h3>{{ $t('admin.orgs.docs') }}</h3>
          <p v-if="!detail.documents.length" class="c-mute">{{ $t('admin.orgs.noDocs') }}</p>
          <div v-for="d in detail.documents" :key="d.id" class="c-row">
            <span class="c-grow">{{ $t(`admin.orgs.docKind.${d.kind}`) }} · {{ fmtTime(d.created_at) }}</span>
            <button class="c-btn" @click="download(o.id, d)">{{ $t('admin.orgs.download') }}</button>
          </div>

          <h3>{{ $t('admin.orgs.permits') }}</h3>
          <p v-if="!detail.permits.length" class="c-mute">{{ $t('admin.orgs.noPermits') }}</p>
          <div v-for="p in detail.permits" :key="p.id" class="c-card" :data-permit="p.id" :data-status="p.status">
            <div class="c-row"><strong class="c-grow">{{ p.permit_no }}</strong><span class="c-badge" :class="p.status">{{ $t(`admin.orgs.permitStatus.${p.status}`, p.status) }}</span></div>
            <div class="c-mute">{{ $t('admin.orgs.validRange', { from: p.valid_from, to: p.valid_to }) }}</div>
            <button v-if="detail.documents.some((d: any) => d.id === p.document_id)" class="c-btn c-mt" @click="download(o.id, detail.documents.find((d: any) => d.id === p.document_id))">{{ $t('admin.orgs.download') }}</button>
            <div v-if="p.status !== 'rejected'" class="c-row wrap c-mt">
              <button v-if="p.status === 'pending'" class="c-btn c-grow primary" @click="open('permit', p, 'approve')">{{ $t('admin.orgs.permitAction.approve') }}</button>
              <button class="c-btn c-grow danger" @click="open('permit', p, 'reject')">{{ $t(`admin.orgs.permitAction.${p.status === 'approved' ? 'revoke' : 'reject'}`) }}</button>
            </div>
          </div>

          <h3>{{ $t('admin.orgs.members') }}</h3>
          <div v-for="m in detail.members" :key="m.user_id" class="c-mute">{{ m.display_name }} · {{ $t(`org.members.r.${m.role}`, m.role) }}</div>

          <div v-if="canRestore(detail.org)" class="c-card c-mt" data-restore>
            <p><strong>{{ $t('admin.orgs.restore.notice', { date: fmtTime(detail.org.restorable_until) }) }}</strong></p>
            <button class="c-btn primary block" @click="openRestore">{{ $t('admin.orgs.restore.button') }}</button>
          </div>
          <p v-else-if="detail.org.revoked_at" class="c-mute c-mt" data-restore-expired>{{ $t('admin.orgs.restore.expired') }}</p>

          <p v-if="charityOn && detail.org.verification_status === 'pending' && noValidPermit(detail.permits)" class="c-mute c-mt" data-testid="no-permit-hint">{{ $t('admin.orgs.noPermitHint') }}</p>
          <div v-if="['pending', 'verified'].includes(detail.org.verification_status)" class="c-row wrap c-mt">
            <template v-if="detail.org.verification_status === 'pending'">
              <button class="c-btn c-grow primary" @click="open('org', detail.org, 'approve')">{{ $t('admin.orgs.orgAction.approve') }}</button>
              <button class="c-btn c-grow" @click="open('org', detail.org, 'needs_changes')">{{ $t('admin.orgs.orgAction.needs_changes') }}</button>
            </template>
            <button class="c-btn c-grow danger" @click="open('org', detail.org, 'reject')">{{ $t(`admin.orgs.orgAction.${detail.org.verification_status === 'verified' ? 'revoke' : 'reject'}`) }}</button>
          </div>
        </template>
      </div>
    </article>
    <button v-if="cursor" class="c-btn block" :disabled="loading" @click="load(true)">{{ $t('admin.orgs.loadMore') }}</button>

    <CreatorConfirm :open="!!act" :title="title" :text="text" :ok="title" :danger="act?.decision === 'reject'" :busy="busy" :disabled="reasonTooShort" :error="aerr" @close="act = null" @ok="submit">
      <template v-if="act && !(act.revoke && act.kind === 'org' && act.step === 2)">
        <fieldset v-if="act.decision === 'needs_changes'" class="c-field ao-flags">
          <legend>{{ $t('admin.orgs.flagLabel') }}</legend>
          <label v-for="f in FLAGS" :key="f" class="c-row"><input v-model="flagged" type="checkbox" :value="f" :name="`flag-${f}`"><span>{{ flagLabel(f) }}</span></label>
        </fieldset>
        <label class="c-field"><span>{{ $t(act.decision === 'reject' ? 'admin.orgs.noteRequired' : 'admin.orgs.noteLabel') }}</span><textarea v-model="note" :required="act.decision === 'reject'" maxlength="500" rows="3" /></label>
      </template>
      <p v-else class="ao-note"><strong>{{ $t('admin.orgs.reviewNote') }}</strong><br>{{ note }}</p>
    </CreatorConfirm>
    <CreatorConfirm :open="restoring" :title="$t('admin.orgs.restore.button')" :text="$t('admin.orgs.restore.confirm', { n: detail?.org.revoke_paused_sites ?? 0 })" :ok="$t('admin.orgs.restore.button')" :busy="rBusy" :disabled="!rNote.trim()" :error="rErr" @close="restoring = false" @ok="submitRestore">
      <label class="c-field"><span>{{ $t('admin.orgs.restore.reason') }}</span><textarea v-model="rNote" required maxlength="500" rows="3" :placeholder="$t('admin.orgs.restore.noPii')" /></label>
    </CreatorConfirm>
  </main>
</template>
<style scoped>
.ao-note{white-space:pre-wrap;overflow-wrap:anywhere}
.ao-logo{width:72px;height:72px;object-fit:contain;border:1px solid var(--line);background:var(--card)}
/* 補件欄位：桌面兩欄 */
@media (min-width:768px){.ao-flags{display:grid;grid-template-columns:1fr 1fr;column-gap:16px}.ao-flags>legend{grid-column:1/-1}}
/* 手機：詳情標籤在上、值在下，網址與長名稱不被窄欄斷成一字一行 */
@media (max-width:767px){.ao-dl{grid-template-columns:1fr;gap:0}.ao-dl dt{padding-top:10px}.ao-dl dd{padding-bottom:10px;border-bottom:1px dotted var(--line)}}
</style>
