<script setup lang="ts">
// 成員與邀請（owner 管理；其他角色只能看成員，任何成員都可自行離開）
definePageMeta({ middleware: 'auth' })
const { t } = useI18n()
useHead({ title: () => t('org.members.title') })
const { api } = useApi()
const { user, fetchMe } = useAuth()
const id = useRoute().params.id as string
const { orgs, current, adopt } = useOrgMode()
const isOwner = computed(() => orgs.value.find(o => o.id === id)?.role === 'owner')
const ROLES = ['owner', 'coordinator', 'volunteer']
const members = ref<any[]>([]), invites = ref<any[]>([])
const err = ref(''), busy = ref(false), copied = ref(false)
const form = reactive({ email: '', role: 'volunteer', handle: '' })
const link = ref('')
const off = ref<any>(null), leaving = ref(false)
if (current.value !== id) adopt(id)

// 樂觀更新：進行中的值要蓋在重抓結果上；ver 讓寫入期間發出的舊回應作廢
const pending: Record<string, { n: number; v: any; base: any }> = {}
const chain: Record<string, Promise<unknown>> = {}
const gone = new Set<string>()
const rowErr = reactive<Record<string, string>>({})
const selfRole = ref<string | null>(null)
let ver = 0
async function load(): Promise<void> {
  const at = ver
  const list = await api<any[]>(`/orgs/${id}/members`)
  const inv = isOwner.value ? await api<any[]>(`/orgs/${id}/invites`) : null
  if (at !== ver) return load()
  for (const m of list) for (const f of ['role', 'disabled_at']) { const p = pending[`${m.user_id}:${f}`]; if (p) m[f] = p.v }
  members.value = list
  if (inv) invites.value = inv.filter(i => !i.accepted_at && !i.cancelled_at && !gone.has(i.id))
}
async function run(fn: () => Promise<void>) {
  busy.value = true; err.value = ''
  try { await fn() } catch (e) { err.value = errMsg(e) } finally { busy.value = false }
}
onMounted(() => run(load))
const invite = () => run(async () => {
  const r = await api(`/orgs/${id}/invites`, { method: 'POST', body: { email: form.email, role: form.role, ...(form.handle ? { handle: form.handle } : {}) } })
  link.value = r.url; copied.value = false; form.email = ''; form.handle = ''
  await load()
})
async function cancel(i: any, e: Event) {
  const row = (e.currentTarget as HTMLElement).closest('li')!
  const near = (row.nextElementSibling ?? row.previousElementSibling)?.querySelector('button') ?? document.querySelector<HTMLElement>('.m-form input')
  const at = invites.value.findIndex(x => x.id === i.id)
  delete rowErr[i.id]; gone.add(i.id); invites.value.splice(at, 1)
  nextTick(() => near?.focus())
  try { await api(`/orgs/${id}/invites/${i.id}`, { method: 'DELETE' }) } catch (e) {
    gone.delete(i.id); rowErr[i.id] = errMsg(e)
    if (!invites.value.some(x => x.id === i.id)) invites.value.splice(at, 0, i)
  } finally { ver++ }
}
const find = (uid: string) => members.value.find(m => m.user_id === uid)
// 同一人的寫入依序送出，避免停用 / 啟用 / 改角色亂序
function queue(uid: string, body: any) {
  const p = (chain[uid] ?? Promise.resolve()).then(() => api(`/orgs/${id}/members/${uid}`, { method: 'PATCH', body })).finally(() => { ver++ })
  chain[uid] = p.catch(() => {})
  return p
}
async function change(uid: string, field: 'role' | 'disabled_at', v: any, body: any) {
  const key = `${uid}:${field}`
  const p = pending[key] ??= { n: 0, v, base: find(uid)[field] }
  const mine = ++p.n
  p.v = find(uid)[field] = v
  delete rowErr[uid]
  try { await queue(uid, body); p.base = v } catch (e) {
    if (mine !== p.n) return
    find(uid)[field] = p.base; rowErr[uid] = errMsg(e)
  } finally { if (mine === p.n) delete pending[key] }
}
async function setRole(m: any, role: string) {
  const uid = m.user_id
  if (uid !== user.value?.id) return change(uid, 'role', role, { role })
  // 改自己的角色會失去權限，等伺服器確認
  selfRole.value = role; delete rowErr[uid]
  try {
    await queue(uid, { role })
    find(uid).role = role
    await fetchMe(true)
  } catch (e) { rowErr[uid] = errMsg(e) } finally { selfRole.value = null }
}
function disable() {
  const uid = off.value.user_id
  off.value = null
  change(uid, 'disabled_at', new Date().toISOString(), { disabled: true })
  // 原本的「停用」鈕隨即消失，焦點移到同一列的「啟用」
  nextTick(() => document.querySelector<HTMLElement>(`[data-testid="member-${uid}"] button`)?.focus())
}
// 離開組織：停用自己；最後一位 owner 會被 LAST_OWNER 擋下（錯誤訊息提示先轉讓）
const leave = () => { leaving.value = false; run(async () => {
  await api(`/orgs/${id}/members/${user.value!.id}`, { method: 'PATCH', body: { disabled: true } })
  adopt(null); await fetchMe(true); await navigateTo('/dashboard')
}) }
async function copy() { try { await navigator.clipboard.writeText(link.value); copied.value = true } catch {} }
</script>

<template>
  <main class="c-page m-page">
    <CreatorHeader :title="$t('org.members.title')" :back="`/orgs/${id}`" />
    <p v-if="err" class="c-err c-errbox" role="alert">{{ err }}</p>

    <section class="c-card f-sec">
      <h2 class="c-h2">{{ $t('org.members.list') }}</h2>
      <ul class="m-list">
        <li v-for="m in members" :key="m.user_id" :data-testid="`member-${m.user_id}`">
          <strong>{{ m.display_name }}</strong><span v-if="m.handle" class="c-mute">@{{ m.handle }}</span>
          <span v-if="m.disabled_at" class="c-mute">{{ $t('org.members.disabled') }}</span>
          <select v-if="isOwner && !m.disabled_at" :value="(m.user_id === user?.id && selfRole) || m.role" :aria-label="$t('org.members.role')" :disabled="m.user_id === user?.id && !!selfRole" @change="setRole(m, ($event.target as HTMLSelectElement).value)">
            <option v-for="r in ROLES" :key="r" :value="r">{{ $t(`org.members.r.${r}`) }}</option>
          </select>
          <span v-else>{{ $t(`org.members.r.${m.role}`) }}</span>
          <button v-if="isOwner && !m.disabled_at && m.user_id !== user?.id" type="button" class="c-btn danger" @click="off = m">{{ $t('org.members.disable') }}</button>
          <button v-if="!m.disabled_at && m.user_id === user?.id" type="button" class="c-btn danger" :disabled="busy" @click="leaving = true">{{ $t('org.members.leave') }}</button>
          <button v-if="isOwner && m.disabled_at" type="button" class="c-btn" @click="change(m.user_id, 'disabled_at', null, { disabled: false })">{{ $t('org.members.enable') }}</button>
          <p v-if="rowErr[m.user_id]" class="c-err m-rowerr" role="alert">{{ rowErr[m.user_id] }}</p>
        </li>
      </ul>
    </section>

    <template v-if="isOwner">
      <section class="c-card f-sec">
        <h2 class="c-h2">{{ $t('org.members.inviteTitle') }}</h2>
        <form class="m-form" @submit.prevent="invite">
          <label class="c-field"><span>Email</span><input v-model="form.email" type="email" required autocomplete="off"></label>
          <label class="c-field"><span>{{ $t('org.members.role') }}</span>
            <select v-model="form.role"><option v-for="r in ROLES" :key="r" :value="r">{{ $t(`org.members.r.${r}`) }}</option></select>
          </label>
          <label class="c-field"><span>{{ $t('org.members.handle') }}</span><input v-model="form.handle" maxlength="30" autocomplete="off"></label>
          <button class="c-btn primary" :disabled="busy || !form.email">{{ $t('org.members.send') }}</button>
        </form>
        <div v-if="link" role="status" class="m-link">
          <p>{{ $t('org.members.linkHint') }}</p>
          <input :value="link" readonly :aria-label="$t('org.members.link')" @focus="($event.target as HTMLInputElement).select()">
          <button type="button" class="c-btn" @click="copy">{{ copied ? $t('org.members.copied') : $t('org.members.copy') }}</button>
          <CreatorQr :text="link" />
        </div>
      </section>

      <section class="c-card f-sec">
        <h2 class="c-h2">{{ $t('org.members.pending') }}</h2>
        <p v-if="!invites.length" class="c-mute">{{ $t('org.members.noPending') }}</p>
        <ul class="m-list">
          <li v-for="i in invites" :key="i.id">
            <strong>{{ i.email }}</strong><span>{{ $t(`org.members.r.${i.role}`) }}</span>
            <button type="button" class="c-btn" @click="cancel(i, $event)">{{ $t('org.members.cancel') }}</button>
            <p v-if="rowErr[i.id]" class="c-err m-rowerr" role="alert">{{ rowErr[i.id] }}</p>
          </li>
        </ul>
      </section>
    </template>

    <CreatorConfirm :open="!!off" :title="$t('org.members.disableTitle')" :text="$t('org.members.disableText', { name: off?.display_name })" danger @close="off = null" @ok="disable" />
    <CreatorConfirm :open="leaving" :title="$t('org.members.leave')" :text="$t('org.members.leaveText')" danger :busy="busy" @close="leaving = false" @ok="leave" />
  </main>
</template>

<style scoped>
.f-sec{border:0;border-top:1px solid var(--ink-line);background:transparent;padding:0;margin:0 0 32px}
.f-sec>.c-h2{margin:0;padding:14px 0 12px;border-bottom:1px solid var(--line);font-size:16px;font-weight:800}
.f-sec>.c-mute{margin:14px 0 0}
.m-list{list-style:none;padding:0;margin:0;display:block}
.m-list select{appearance:none;padding-right:34px!important;background-image:linear-gradient(45deg,transparent 50%,var(--fg) 50%),linear-gradient(135deg,var(--fg) 50%,transparent 50%);background-position:calc(100% - 17px) 50%,calc(100% - 12px) 50%;background-size:5px 5px;background-repeat:no-repeat;min-height:44px;box-sizing:border-box;font:inherit;font-size:14px;padding:0 10px;border:1px solid var(--ink-line);background-color:var(--card);color:var(--fg)}
.m-list li{display:flex;flex-wrap:wrap;gap:6px 12px;align-items:center;padding:12px 0;border-bottom:1px solid var(--line);min-height:56px}
.m-list li:last-child{border-bottom:0}
.m-rowerr{flex-basis:100%;margin:0}
.m-list li>strong{font-size:16px}
.m-list li>.c-mute{font:500 12px var(--mono)}
.m-list li>select{min-width:130px;margin-left:auto}
.m-list li>select~.c-btn,.m-list li>span:not(.c-mute)~.c-btn,.m-list li>.c-btn{margin-left:auto}
.m-list li>select+.c-btn{margin-left:0}
.m-list li>span:not(.c-mute){font:600 11px/22px var(--mono);letter-spacing:.1em;text-transform:uppercase;padding:0 8px;border:1px solid var(--ink-line);margin-left:0}
.m-list li>strong{overflow-wrap:anywhere;min-width:0}
.m-list li>.c-btn{min-height:44px}
.m-list li>strong+span:not(.c-mute)+.c-btn{margin-left:auto}
.m-form{display:grid;grid-template-columns:1fr;gap:0 20px;margin:16px 0 0}
.m-form>.c-btn{justify-self:start}
@media (min-width:900px){.m-form{grid-template-columns:2fr 1fr 1fr;align-items:end}.m-form>.c-btn{grid-column:1/-1}}
.m-link{margin-top:20px;padding:16px;border:1px dashed var(--ink-line);background:var(--hatch),var(--bg-alt)}
.m-link input{width:100%;box-sizing:border-box;min-height:48px;margin:8px 0 12px;padding:0 12px;border:1px solid var(--line);background:var(--card);color:var(--fg);font:500 13px var(--mono)}
</style>
