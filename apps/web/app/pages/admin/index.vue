<script setup lang="ts">
import '~/assets/console.css' // 後台台帳／KPI 樣式（.c-admin、.k-）
definePageMeta({ middleware: 'staff' })
const { t, locale } = useI18n()
useHead({ title: () => t('admin.index.title') })
const dl = computed(() => intlLocale())
const { api } = useApi()
const { user: me } = useAuth()
const isAdmin = computed(() => hasStaffRole(me.value, 'admin'))
const canFinance = computed(() => hasStaffRole(me.value, 'finance'))
const canMod = computed(() => hasStaffRole(me.value, 'moderator'))
const tab = ref<'lists' | 'users' | 'flags'>('lists')
const err = ref(''), msg = ref('')

const stats = ref<any>(null), statsErr = ref(''), statsBusy = ref(false)
const STAT = computed<Record<string, string>>(() => ({ users: t('admin.index.stat.users'), wishlists: t('admin.index.stat.wishlists'), active_wishlists: t('admin.index.stat.activeWishlists'), hidden_wishlists: t('admin.index.stat.hiddenWishlists'), open_reports: t('admin.index.stat.openReports') }))
async function loadStats() {
  statsBusy.value = true; statsErr.value = ''
  try { stats.value = await api('/admin/stats') }
  catch (e) { statsErr.value = errMsg(e) } finally { statsBusy.value = false }
}
// 下架 / 恢復
const mod = ref<{ id: string; title: string; hidden: boolean } | null>(null)
const reason = ref(''), modBusy = ref(false), modErr = ref('')
function openMod(w: any) { mod.value = { id: w.id, title: w.title, hidden: w.moderation_status === 'hidden' }; reason.value = ''; modErr.value = '' }
async function doMod() {
  modBusy.value = true; modErr.value = ''
  try {
    const hide = !mod.value!.hidden, id = mod.value!.id
    await api(`/admin/wishlists/${id}/moderation`, { method: 'PATCH', body: hide ? { moderation_status: 'hidden', reason: reason.value.trim() } : { moderation_status: 'ok' } })
    mod.value = null; msg.value = hide ? t('admin.index.mod.hidden') : t('admin.index.mod.restored')
    // 只改該列：重抓會回到第一頁，還會套用尚未按搜尋的輸入
    const w = lists.value.find(x => x.id === id)
    if (w) w.moderation_status = hide ? 'hidden' : 'ok'
    await loadStats()
  } catch (e) { modErr.value = errMsg(e) } finally { modBusy.value = false }
}

// 清單搜尋與分頁
const lq = ref(''), lists = ref<any[]>([]), lDone = ref(false), lCursor = ref<string | null>(null), lBusy = ref(false)
const lStatus = ref(''), lMod = ref('')
async function searchLists(more = false) {
  if (lBusy.value) return
  lBusy.value = true; err.value = ''
  try {
    const r = await api('/admin/wishlists', { query: { q: lq.value.trim() || undefined, status: lStatus.value || undefined, moderation_status: lMod.value || undefined, cursor: more ? lCursor.value : undefined } })
    lists.value = more ? [...lists.value, ...r.data] : r.data; lCursor.value = r.next_cursor; lDone.value = true
  } catch (e) { err.value = errMsg(e) } finally { lBusy.value = false }
}
watch([lq, lStatus, lMod], () => { lCursor.value = null })
// 使用者查詢與操作
const uq = ref(''), users = ref<any[]>([]), shown = ref<Record<string, boolean>>({}), uDone = ref(false), uCursor = ref<string | null>(null), uBusy = ref(false)
const uStatus = ref(''), uProvider = ref('')
const PROVIDER: Record<string, string> = { email: 'Email', line: 'LINE', google: 'Google' }
async function searchUsers(more = false) {
  if (uBusy.value) return
  uBusy.value = true; err.value = ''
  try {
    const r = await api('/admin/users', { query: { q: uq.value.trim() || undefined, status: uStatus.value || undefined, provider: uProvider.value || undefined, cursor: more ? uCursor.value : undefined } })
    users.value = more ? [...users.value, ...r.data] : r.data; uCursor.value = r.next_cursor; uDone.value = true; shown.value = {}
  } catch (e) { err.value = errMsg(e) } finally { uBusy.value = false }
}
watch([uq, uStatus, uProvider], () => { uCursor.value = null })
const userAct = ref<{ user: any; kind: string; title: string; provider?: string } | null>(null)
const userRoles = ref<string[]>([])
const userReason = ref(''), userBusy = ref(false), userErr = ref('')
function askUser(user: any, kind: string, title: string, provider?: string) {
  userAct.value = { user, kind, title, provider }; userRoles.value = [...(user.staff_roles || [])]; userReason.value = ''; userErr.value = ''
}
async function doUser() {
  if (userBusy.value || !userAct.value) return
  userBusy.value = true; userErr.value = ''
  const { user, kind, provider, title } = userAct.value
  try {
    const path = `/admin/users/${user.id}`
    const body: any = { reason: userReason.value.trim() }
    if (kind === 'blocked') body.blocked = !user.blocked
    if (kind === 'staff') body.staff_roles = STAFF_ROLES.filter(x => userRoles.value.includes(x))
    await api(kind === 'unlink' ? `${path}/identities/${provider}` : kind === 'recovery' ? `${path}/recovery` : kind === 'mfa' ? `${path}/mfa` : path,
      { method: kind === 'unlink' || kind === 'mfa' ? 'DELETE' : kind === 'recovery' ? 'POST' : 'PATCH', body })
    userAct.value = null; msg.value = kind === 'recovery' ? t('admin.index.userAct.recoverySent') : t('admin.index.userAct.done', { title })
    const u = users.value.find(x => x.id === user.id)
    if (u) {
      if (kind === 'blocked') u.blocked = body.blocked
      if (kind === 'staff') u.staff_roles = body.staff_roles
      if (kind === 'unlink') u.identities = u.identities.filter((i: any) => i.provider !== provider)
      if (kind === 'mfa') u.mfa_enabled = false
    }
    await loadStats()
  } catch (e) { userErr.value = errMsg(e) } finally { userBusy.value = false }
}
// 系統旗標
type FlagKey = 'read_only' | 'staff_mfa_required'
const flags = reactive<Record<FlagKey, boolean | null>>({ read_only: null, staff_mfa_required: null })
const flagAsk = ref<FlagKey | null>(null), flagBusy = ref(false)
const flagState = (k: FlagKey) => t(`admin.index.flags.${flags[k] === null ? 'unknown' : flags[k] ? 'on' : 'off'}`)
const flagConfirm = computed(() => flagAsk.value === 'staff_mfa_required'
  ? t(flags.staff_mfa_required ? 'admin.index.flags.confirmMfaOff' : 'admin.index.flags.confirmMfaOn')
  : t(flags.read_only ? 'admin.index.flags.confirmOff' : 'admin.index.flags.confirmOn'))
async function setFlag() {
  const k = flagAsk.value
  if (!k) return
  flagBusy.value = true; err.value = ''
  try { const r = await api(`/admin/system-flags/${k}`, { method: 'PUT', body: { value: !flags[k] } }); flags[k] = r.value; flagAsk.value = null; if (k === 'staff_mfa_required') await useAuth().fetchMe(true) }
  catch (e) { err.value = errMsg(e); flagAsk.value = null } finally { flagBusy.value = false }
}
async function loadFlags() {
  err.value = ''
  try {
    const data = (await api('/admin/system-flags')).data
    for (const k of ['read_only', 'staff_mfa_required'] as FlagKey[]) flags[k] = !!data.find((f: any) => f.key === k)?.value
  } catch (e) { flags.read_only = flags.staff_mfa_required = null; err.value = errMsg(e) }
}
// 系統公告（#96）：與旗標同分頁，僅 admin
type AdminNotice = { id: string, title: string, level: string, locale: string | null, starts_at: string, ends_at: string | null, disabled_at: string | null }
const notices = ref<AdminNotice[]>([])
const nf = reactive({ title: '', body: '', level: 'info', locale: '', starts: '', ends: '' })
const noticeAsk = ref<AdminNotice | null>(null), noticeBusy = ref(false)
const noticeState = (n: AdminNotice) => {
  const now = Date.now()
  return n.disabled_at ? 'disabled' : new Date(n.starts_at).getTime() > now ? 'scheduled' : n.ends_at && new Date(n.ends_at).getTime() <= now ? 'ended' : 'active'
}
const fmtTime = (iso: string | null) => iso ? new Date(iso).toLocaleString(dl.value, { dateStyle: 'short', timeStyle: 'short' }) : '∞'
async function loadNotices() {
  try { notices.value = (await api('/admin/notices')).data } catch (e) { err.value = errMsg(e) }
}
async function createNotice() {
  noticeBusy.value = true; err.value = ''
  try {
    await api('/admin/notices', { method: 'POST', body: { title: nf.title, body: nf.body || undefined, level: nf.level, locale: nf.locale || null, starts_at: fromLocalInput(nf.starts) || undefined, ends_at: fromLocalInput(nf.ends) } })
    Object.assign(nf, { title: '', body: '', level: 'info', locale: '', starts: '', ends: '' })
    await loadNotices()
  } catch (e) { err.value = errMsg(e) } finally { noticeBusy.value = false }
}
async function disableNotice() {
  const n = noticeAsk.value
  if (!n) return
  noticeBusy.value = true; err.value = ''
  try { await api(`/admin/notices/${n.id}/disable`, { method: 'POST' }); noticeAsk.value = null; await loadNotices() }
  catch (e) { err.value = errMsg(e); noticeAsk.value = null } finally { noticeBusy.value = false }
}
watch(tab, t => { if (t === 'flags') { loadFlags(); loadNotices() } })
const rqBusy = ref(false), rqMsg = ref('')
async function requeue() {
  rqBusy.value = true; rqMsg.value = statsErr.value = ''
  try { rqMsg.value = t('admin.index.requeued', { n: (await api('/admin/notifications/requeue', { method: 'POST' })).requeued }); await loadStats() }
  catch (e) { statsErr.value = errMsg(e) } finally { rqBusy.value = false }
}
onMounted(loadStats)
</script>
<template>
  <main class="c-page c-admin">
    <CreatorHeader :title="$t('admin.index.title')" back="/dashboard"><span class="c-badge admin-staff c-head-row">STAFF</span></CreatorHeader>
    <p v-if="me && !me.mfa_enabled" class="c-card" role="status">{{ $t('admin.index.mfaHint') }}<NuxtLink to="/admin/mfa">{{ $t('admin.index.mfaSetup') }}</NuxtLink></p>
    <p v-if="stats && Number(stats.staff_mfa) < 2" class="c-card c-err" role="status" data-testid="staff-mfa-low">{{ $t('admin.index.staffMfaLow') }}</p>
    <section class="c-card" :aria-label="$t('admin.index.statsLabel')">
      <div class="c-row c-mb"><h2 class="c-h2 c-grow c-m0">{{ $t('admin.index.overview') }}</h2><button class="c-btn small" :disabled="statsBusy" @click="loadStats">{{ statsBusy ? $t('admin.index.refreshing') : $t('admin.index.refreshStats') }}</button></div>
      <p v-if="statsErr" class="c-err" role="alert">{{ statsErr }}</p>
      <dl class="admin-stats k-kpis">
        <div v-for="(name, key) in STAT" :key="key"><dt>{{ name }}</dt><dd :data-testid="`stat-${key}`" :class="{ hot: key === 'open_reports' && Number(stats?.[key]) > 0, 'is-zero': !Number(stats?.[key]) }"><NuxtLink v-if="key === 'open_reports' && canMod" to="/admin/reports">{{ stats?.[key] ?? '–' }}</NuxtLink><template v-else>{{ stats?.[key] ?? '–' }}</template></dd></div>
      </dl>
      <details v-if="stats"><summary>{{ $t('admin.index.detailsSummary') }}</summary>
        <div v-for="(name, key) in { claims_by_status: $t('admin.index.claimsByStatus'), notifications_by_status: $t('admin.index.notificationsByStatus'), audit_last_7d: $t('admin.index.auditLast7d') }" :key="key" class="c-mt">
          <strong>{{ name }}</strong><ul><li v-for="(count, status) in stats[key]" :key="status">{{ $t('admin.index.statusCount', { status, count }) }}</li></ul>
          <p v-if="!Object.keys(stats[key] || {}).length" class="c-mute">{{ $t('admin.index.noRecords') }}</p>
          <button v-if="isAdmin && key === 'notifications_by_status' && Number(stats[key]?.failed) > 0" class="c-btn small" :disabled="rqBusy" @click="requeue">{{ $t('admin.index.requeue') }}</button>
          <span v-if="key === 'notifications_by_status' && rqMsg" class="c-mute" role="status"> {{ rqMsg }}</span>
        </div>
      </details>
    </section>
    <nav class="k-nav" aria-label="Admin">
      <NuxtLink v-if="canFinance" to="/admin/orders" class="c-btn c-grow"><span class="k-nav-content">{{ $t('admin.index.nav.orders') }} <span class="c-badge" data-testid="todo-pending_orders">{{ $t('admin.index.todo.pending_orders', { n: stats?.pending_orders ?? '–' }) }}</span></span></NuxtLink>
      <NuxtLink v-if="canFinance" to="/admin/wallets" class="c-btn c-grow"><span class="k-nav-content">{{ $t('admin.index.nav.wallets') }}</span></NuxtLink>
      <NuxtLink v-if="canFinance" to="/admin/cash-refunds" class="c-btn c-grow"><span class="k-nav-content">{{ $t('admin.index.nav.cashRefunds') }} <span class="c-badge" data-testid="todo-requested_refunds">{{ $t('admin.index.todo.requested_refunds', { n: stats?.requested_refunds ?? '–' }) }}</span></span></NuxtLink>
      <NuxtLink v-if="canFinance" to="/admin/wallet-debts" class="c-btn c-grow"><span class="k-nav-content">{{ $t('admin.index.nav.walletDebts') }} <span class="c-badge" data-testid="todo-open_debts">{{ $t('admin.index.todo.open_debts', { n: stats?.open_debts ?? '–' }) }}</span></span></NuxtLink>
      <NuxtLink v-if="canMod" to="/admin/catalog" class="c-btn c-grow"><span class="k-nav-content">{{ $t('admin.index.nav.catalog') }}</span></NuxtLink>
      <NuxtLink v-if="canMod" :to="stats?.pending_orgs > 0 || !(stats?.pending_permits > 0) ? '/admin/orgs' : '/admin/orgs?status=pending_permits'" class="c-btn c-grow"><span class="k-nav-content">{{ $t('admin.index.nav.orgs') }} <span class="c-badge" data-testid="todo-pending_orgs">{{ $t('admin.index.todo.pending_orgs', { n: stats?.pending_orgs ?? '–' }) }}</span> <span class="c-badge" data-testid="todo-pending_permits">{{ $t('admin.index.todo.pending_permits', { n: stats?.pending_permits ?? '–' }) }}</span></span></NuxtLink>
      <NuxtLink v-if="canMod" to="/admin/relief-events" class="c-btn c-grow"><span class="k-nav-content">{{ $t('admin.index.nav.events') }}</span></NuxtLink>
      <NuxtLink to="/admin/audit" class="c-btn c-grow"><span class="k-nav-content">{{ $t('admin.index.nav.audit') }}</span></NuxtLink>
      <NuxtLink v-if="canFinance" :to="stats?.disputed_topups > 0 ? '/admin/finance?tab=transactions&status=disputed' : '/admin/finance'" class="c-btn c-grow"><span class="k-nav-content">{{ $t('admin.index.nav.finance') }} <span class="c-badge" data-testid="todo-disputed_topups">{{ $t('admin.index.todo.disputed_topups', { n: stats?.disputed_topups ?? '–' }) }}</span></span></NuxtLink>
      <NuxtLink v-if="canMod" to="/admin/reports" class="c-btn c-grow"><span class="k-nav-content">{{ $t('admin.index.nav.reports') }} <span class="c-badge" data-testid="todo-open_reports">{{ $t('admin.index.todo.open_reports', { n: stats?.open_reports ?? '–' }) }}</span></span></NuxtLink>
      <NuxtLink to="/admin/support" class="c-btn c-grow"><span class="k-nav-content">{{ $t('admin.index.nav.support') }} <span class="c-badge" data-testid="todo-open_support_requests">{{ $t('admin.index.todo.open_support_requests', { n: stats?.open_support_requests ?? '–' }) }}</span></span></NuxtLink>
      <NuxtLink to="/admin/analytics" class="c-btn c-grow"><span class="k-nav-content">{{ $t('admin.index.nav.analytics') }}</span></NuxtLink>
    </nav>
    <nav class="c-tabs" :aria-label="$t('admin.index.tabsLabel')">
      <button v-for="t in [['lists', $t('admin.index.tabs.lists')], ['users', $t('admin.index.tabs.users')], ...(isAdmin ? [['flags', $t('admin.index.tabs.flags')]] : [])]" :key="t[0]" class="c-btn" :class="{ on: tab === t[0] }" @click="tab = t[0] as any">{{ t[1] }}</button>
    </nav>
    <p v-if="err" class="c-err" role="alert">{{ err }}</p>
    <p v-if="msg" class="c-ok" role="status">{{ msg }}</p>

    <section v-if="tab === 'lists'">
      <form class="c-row" @submit.prevent="searchLists()"><input v-model="lq" class="c-grow c-input" :placeholder="$t('admin.index.lists.placeholder')" :aria-label="$t('admin.index.lists.searchLabel')" :disabled="lBusy"><button class="c-btn primary" :disabled="lBusy">{{ lBusy ? $t('admin.index.searching') : $t('admin.index.search') }}</button></form>
      <div class="admin-filters c-mt">
        <label class="c-field"><span>{{ $t('admin.index.lists.status') }}</span><select v-model="lStatus" :disabled="lBusy"><option value="">{{ $t('admin.index.all') }}</option><option value="draft">{{ $t('admin.index.lists.draft') }}</option><option value="active">{{ $t('admin.index.lists.active') }}</option><option value="closed">{{ $t('admin.index.lists.closed') }}</option><option value="archived">{{ $t('admin.index.lists.archived') }}</option></select></label>
        <label class="c-field"><span>{{ $t('admin.index.lists.modStatus') }}</span><select v-model="lMod" :disabled="lBusy"><option value="">{{ $t('admin.index.all') }}</option><option value="ok">{{ $t('admin.index.normal') }}</option><option value="hidden">{{ $t('admin.index.hidden') }}</option></select></label>
      </div>
      <p v-if="lDone && !lists.length" class="c-center c-mute">{{ $t('admin.index.lists.empty') }}</p>
      <article v-for="w in lists" :key="w.id" class="c-card c-mt12">
        <div class="c-row"><strong class="c-grow">{{ w.title }}</strong><span v-if="w.deleted_at" class="c-badge">{{ $t('admin.index.lists.deleted') }}</span><CreatorStatusBadge :v="w.moderation_status === 'hidden' ? 'hidden' : w.status" /></div>
        <div class="c-mute">{{ $t('admin.index.lists.meta', { slug: w.slug, email: maskEmail(w.owner.email || ''), count: w.report_count }) }}</div>
        <div class="c-row c-mt">
          <a :href="`/s/${w.slug}`" target="_blank" rel="noopener" class="c-btn">{{ $t('admin.index.lists.publicPage') }}</a>
          <button class="c-btn c-grow" :class="{ danger: w.moderation_status !== 'hidden' }" @click="openMod(w)">{{ w.moderation_status === 'hidden' ? $t('admin.index.restore') : $t('admin.index.hide') }}</button>
        </div>
      </article>
      <button v-if="lCursor" class="c-btn block" :disabled="lBusy" @click="searchLists(true)">{{ $t('admin.index.lists.loadMore') }}</button>
    </section>

    <section v-if="tab === 'users'">
      <form class="c-row" @submit.prevent="searchUsers()"><input v-model="uq" class="c-grow c-input" :placeholder="$t('admin.index.users.placeholder')" :aria-label="$t('admin.index.users.searchLabel')" :disabled="uBusy"><button class="c-btn primary" :disabled="uBusy">{{ uBusy ? $t('admin.index.searching') : $t('admin.index.search') }}</button></form>
      <div class="admin-filters c-mt">
        <label class="c-field"><span>{{ $t('admin.index.users.accountStatus') }}</span><select v-model="uStatus" :disabled="uBusy"><option value="">{{ $t('admin.index.all') }}</option><option value="active">{{ $t('admin.index.normal') }}</option><option value="blocked">{{ $t('admin.index.users.blocked') }}</option><option value="deleted">{{ $t('admin.index.deleted') }}</option><option value="staff">{{ $t('admin.index.users.staffActive') }}</option></select></label>
        <label class="c-field"><span>{{ $t('admin.index.users.provider') }}</span><select v-model="uProvider" :disabled="uBusy"><option value="">{{ $t('admin.index.all') }}</option><option v-for="(name, key) in PROVIDER" :key="key" :value="key">{{ name }}</option></select></label>
      </div>
      <p v-if="uDone && !users.length" class="c-center c-mute">{{ $t('admin.index.users.empty') }}</p>
      <article v-for="u in users" :key="u.id" class="c-card c-mt12">
        <strong>{{ u.display_name }}</strong> <span v-for="x in (u.staff_roles || [])" :key="x" class="c-badge">{{ $t(`admin.index.roles.${x}`) }}</span> <span v-if="u.blocked" class="c-badge hidden">{{ $t('admin.index.users.badgeBlocked') }}</span> <span v-if="u.deleted" class="c-badge">{{ $t('admin.index.deleted') }}</span>
        <div class="c-mute">{{ shown[u.id] ? u.email : maskEmail(u.email || '') }} <button v-if="u.email" class="c-btn small" @click="shown[u.id] = !shown[u.id]">{{ shown[u.id] ? $t('admin.index.users.hideEmail') : $t('admin.index.users.show') }}</button></div>
        <div class="c-mute admin-id">{{ u.id }}<span v-if="u.handle">・@{{ u.handle }}</span></div>
        <div class="c-mute">{{ $t('admin.index.users.loginMethods') }}{{ u.identities.map((i: any) => PROVIDER[i.provider]).join($t('admin.index.users.sep')) || $t('admin.index.users.none') }}</div>
        <div class="c-row wrap c-mt c-mb" v-if="!u.deleted">
          <button v-if="isAdmin || canMod" class="c-btn" :class="{ danger: !u.blocked }" @click="askUser(u, 'blocked', u.blocked ? $t('admin.index.users.unblock') : $t('admin.index.users.block'))">{{ u.blocked ? $t('admin.index.users.unblock') : $t('admin.index.users.block') }}</button>
          <button v-if="isAdmin" class="c-btn" @click="askUser(u, 'staff', $t('admin.index.users.editRoles'))">{{ $t('admin.index.users.editRoles') }}</button>
          <button v-for="i in (isAdmin ? u.identities : []).filter((i: any) => i.provider !== 'email')" :key="i.provider" class="c-btn" :disabled="u.identities.length <= 1" @click="askUser(u, 'unlink', $t('admin.index.users.unlink', { provider: PROVIDER[i.provider] }), i.provider)">{{ $t('admin.index.users.unlink', { provider: PROVIDER[i.provider] }) }}</button>
          <button v-if="isAdmin" class="c-btn" :disabled="!u.email || u.blocked" @click="askUser(u, 'recovery', $t('admin.index.users.recovery'))">{{ $t('admin.index.users.recovery') }}</button>
          <button v-if="isAdmin && u.mfa_enabled" class="c-btn" @click="askUser(u, 'mfa', $t('admin.index.users.resetMfa'))">{{ $t('admin.index.users.resetMfa') }}</button>
        </div>
        <p v-if="!u.email && !u.deleted" class="c-mute">{{ $t('admin.index.users.noEmail') }}</p>
        <div class="c-mute">{{ $t('admin.index.users.meta', { count: u.wishlist_count, date: new Date(u.created_at).toLocaleDateString(dl) }) }}</div>
      </article>
      <button v-if="uCursor" class="c-btn block" :disabled="uBusy" @click="searchUsers(true)">{{ $t('admin.index.users.loadMore') }}</button>
    </section>

    <section v-if="isAdmin && tab === 'flags'" class="c-card">
      <label class="c-switch"><input type="checkbox" name="read_only" :checked="!!flags.read_only" :disabled="flags.read_only === null || flagBusy" @click.prevent="flagAsk = 'read_only'"><span>{{ $t('admin.index.flags.readOnly') }}<br><small class="c-mute">{{ $t('admin.index.flags.hint', { state: flagState('read_only') }) }}</small></span></label>
      <label class="c-switch"><input type="checkbox" name="staff_mfa_required" :checked="!!flags.staff_mfa_required" :disabled="flags.staff_mfa_required === null || flagBusy" @click.prevent="flagAsk = 'staff_mfa_required'"><span>{{ $t('admin.index.flags.mfa') }}<br><small class="c-mute">{{ $t('admin.index.flags.mfaHint', { state: flagState('staff_mfa_required') }) }}</small></span></label>
      <p class="c-mute">{{ $t('admin.index.flags.auditNote') }}</p>
    </section>

    <section v-if="isAdmin && tab === 'flags'" class="c-card">
      <h2>{{ $t('admin.index.notices.title') }}</h2>
      <p v-if="!notices.length" class="c-mute">{{ $t('admin.index.notices.empty') }}</p>
      <ul v-else class="c-list">
        <li v-for="n in notices" :key="n.id">
          <strong>{{ n.title }}</strong>
          <small class="c-mute"> {{ $t(`admin.index.notices.levels.${n.level}`) }}・{{ n.locale ?? $t('admin.index.notices.allLocales') }}・{{ fmtTime(n.starts_at) }} – {{ fmtTime(n.ends_at) }}・{{ $t(`admin.index.notices.states.${noticeState(n)}`) }}</small>
          <button v-if="noticeState(n) !== 'disabled'" class="c-btn" :disabled="noticeBusy" @click="noticeAsk = n">{{ $t('admin.index.notices.disable') }}</button>
        </li>
      </ul>
      <form @submit.prevent="createNotice">
        <label class="c-field"><span>{{ $t('admin.index.notices.fTitle') }}</span><input v-model="nf.title" maxlength="80" required :disabled="noticeBusy"></label>
        <label class="c-field"><span>{{ $t('admin.index.notices.fBody') }}</span><textarea v-model="nf.body" maxlength="500" rows="3" :disabled="noticeBusy" /></label>
        <label class="c-field"><span>{{ $t('admin.index.notices.fLevel') }}</span>
          <select v-model="nf.level" :disabled="noticeBusy"><option v-for="l in ['info', 'warning', 'critical']" :key="l" :value="l">{{ $t(`admin.index.notices.levels.${l}`) }}</option></select>
        </label>
        <label class="c-field"><span>{{ $t('admin.index.notices.fLocale') }}</span>
          <select v-model="nf.locale" :disabled="noticeBusy"><option value="">{{ $t('admin.index.notices.allLocales') }}</option><option v-for="l in ['zh-Hant', 'zh-Hans', 'en', 'vi', 'id']" :key="l" :value="l">{{ l }}</option></select>
        </label>
        <label class="c-field"><span>{{ $t('admin.index.notices.fStarts') }}</span><input v-model="nf.starts" type="datetime-local" :disabled="noticeBusy"></label>
        <label class="c-field"><span>{{ $t('admin.index.notices.fEnds') }}</span><input v-model="nf.ends" type="datetime-local" :disabled="noticeBusy"></label>
        <button class="c-btn on" :disabled="noticeBusy || !nf.title.trim()">{{ $t('admin.index.notices.create') }}</button>
      </form>
    </section>

    <CreatorConfirm :open="!!mod" :title="mod?.hidden ? $t('admin.index.restore') : $t('admin.index.mod.hideTitle')" :text="$t('admin.index.mod.text', { title: mod?.title })" :ok="mod?.hidden ? $t('admin.index.restore') : $t('admin.index.mod.hideOk')" :danger="!mod?.hidden" :busy="modBusy" :disabled="!mod?.hidden && !reason.trim()" :error="modErr" @close="mod = null" @ok="doMod">
      <label v-if="mod && !mod.hidden" class="c-field"><span>{{ $t('admin.index.mod.reason') }}</span><input v-model="reason" maxlength="200"></label>
    </CreatorConfirm>
    <CreatorConfirm :open="!!userAct" :title="userAct?.title || ''" :text="$t('admin.index.userAct.text', { name: userAct?.user.display_name })" :ok="$t('admin.index.userAct.ok')" danger :busy="userBusy" :disabled="!userReason.trim()" :error="userErr" @close="!userBusy && (userAct = null)" @ok="doUser">
      <fieldset v-if="userAct?.kind === 'staff'" class="c-field"><legend>{{ $t('admin.index.roles.label') }}</legend>
        <label v-for="x in STAFF_ROLES" :key="x"><input v-model="userRoles" type="checkbox" :value="x" :disabled="userBusy"> {{ $t(`admin.index.roles.${x}`) }}</label>
      </fieldset>
      <label class="c-field"><span>{{ $t('admin.index.userAct.reason') }}</span><input v-model="userReason" maxlength="200" :disabled="userBusy" required></label>
    </CreatorConfirm>
    <CreatorConfirm :open="!!noticeAsk" :title="$t('admin.index.notices.disable')" :text="$t('admin.index.notices.confirmDisable', { title: noticeAsk?.title })" :busy="noticeBusy" danger @close="noticeAsk = null" @ok="disableNotice" />
    <CreatorConfirm :open="!!flagAsk" :title="$t('admin.index.flags.confirmTitle')" :text="flagConfirm" :busy="flagBusy" danger @close="flagAsk = null" @ok="setFlag" />
  </main>
</template>

<style scoped>
.admin-stats{margin:0 0 20px}
.admin-filters{display:grid;grid-template-columns:repeat(auto-fit,minmax(140px,1fr));gap:12px}
.admin-id{overflow-wrap:anywhere;font:500 12px var(--mono)}
/* 功能索引：2 欄、奇數最後一格跨整列；箭頭用 CSS 畫的細 chevron，紅色只在 hover */
.k-nav{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:0;margin:0 0 24px;border-top:1px solid var(--ink-line);border-left:1px solid var(--line)}
.k-nav .c-btn:last-child:nth-child(odd){grid-column:1/-1}
.k-nav .c-btn{justify-content:flex-start;border:0;border-right:1px solid var(--line);border-bottom:1px solid var(--line);min-height:56px;padding:12px 14px;gap:8px;font-size:14px;font-weight:600;letter-spacing:.03em;white-space:normal;text-align:left;background:var(--card);position:relative}
.k-nav-content{flex:1;min-width:0;overflow-wrap:anywhere}
.k-nav-content .c-badge{display:table;max-width:100%;margin-top:6px;white-space:normal;font-size:11px}
.k-nav .c-btn::after{content:"";flex:none;width:7px;height:7px;margin-left:auto;border:solid var(--mute);border-width:1.5px 1.5px 0 0;transform:rotate(45deg)}
@media (hover:hover) and (pointer:fine){.k-nav .c-btn:hover{background:var(--bg-alt)}.k-nav .c-btn:hover::after{border-color:var(--red)}}
/* STAFF 身分：窄手機放到頁首下方細列（同組織身分做法），不擠帳號鈕 */
@media (max-width:479px){.admin-staff{order:99;flex-basis:100%;border:0;border-top:1px solid var(--line);background:transparent;padding:0;margin:0 -20px;padding:0 20px;line-height:28px}}
</style>
