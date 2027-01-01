<script setup lang="ts">
import '~/assets/creator-pages.css'
definePageMeta({ middleware: 'auth' })
const { t } = useI18n()
useHead({ title: () => t('lists.dashboard.title') })
const { api } = useApi()
const list = ref<any[]>([])
const cursor = ref<string | null>(null)
const loading = ref(true), err = ref('')
const del = ref<any>(null), delBusy = ref(false), delErr = ref('')
// 永久刪除（僅已封存清單）：需輸入清單名稱才可確認；被進行中的認領 / 採購擋下時在視窗內顯示原因
const purge = ref<any>(null), purgeWord = ref(''), purgeBusy = ref(false), purgeErr = ref('')
const archived = ref(false) // 切到已封存列表；一般列表由後端排除已封存，分頁才不會被佔位
const rowErr = reactive<Record<string, string>>({})
const unarchiving = new Set<string>()
// writes：每次寫入成功加一，讀取期間有寫入完成就重抓，避免較早的回應把已移走的列帶回來
let loadSeq = 0, writes = 0
async function load(more = false) {
  const seq = ++loadSeq
  loading.value = true; err.value = ''
  try {
    let r: any, at: number
    do {
      at = writes
      r = await api('/wishlists', { query: { limit: 20, cursor: more ? cursor.value : undefined, status: archived.value ? 'archived' : 'draft,active,closed' } })
      if (seq !== loadSeq) return
    } while (at !== writes)
    const rows = r.data.filter((w: any) => !(archived.value && unarchiving.has(w.id)))
    list.value = more ? [...list.value, ...rows] : rows
    cursor.value = r.next_cursor
  } catch (e) { if (seq === loadSeq) err.value = errMsg(e) } finally { if (seq === loadSeq) loading.value = false }
}
// 就地移除一列，焦點移到遞補上來的那張卡
function drop(id: string) {
  const k = list.value.findIndex(x => x.id === id)
  if (k < 0) return
  list.value = list.value.filter(x => x.id !== id)
  if (!list.value.length && cursor.value) load(true)
  nextTick(() => ((document.querySelectorAll('.dsh-title')[Math.min(k, list.value.length - 1)] ?? document.querySelector('.dsh-acts button')) as HTMLElement | null)?.focus({ preventScroll: true }))
}
async function archive() {
  delBusy.value = true; delErr.value = ''
  const id = del.value.id
  try { await api(`/wishlists/${id}`, { method: 'DELETE' }); writes++; del.value = null; drop(id) }
  catch (e) { delErr.value = errMsg(e) } finally { delBusy.value = false }
}
async function purgeList() {
  purgeBusy.value = true; purgeErr.value = ''
  const id = purge.value.id
  try { await api(`/wishlists/${id}`, { method: 'DELETE', query: { permanent: true } }); writes++; purge.value = null; drop(id) }
  catch (e: any) { purgeErr.value = (e.status === 409 && activeBlockMsg(e, t)) || errMsg(e) } finally { purgeBusy.value = false }
}
async function unarchive(w: any) {
  delete rowErr[w.id]
  unarchiving.add(w.id); drop(w.id)
  try {
    await api(`/wishlists/${w.id}`, { method: 'PATCH', body: { status: 'closed' } }); writes++
    if (!archived.value) load() // 等待中已切回一般列表，補上這一份
  } catch (e) {
    if (!archived.value) { err.value = errMsg(e); return }
    rowErr[w.id] = errMsg(e)
    if (list.value.some(x => x.id === w.id)) return
    const k = list.value.findIndex(x => x.id < w.id) // 後端依 id 由大到小排，插回原位
    list.value.splice(k < 0 ? list.value.length : k, 0, w)
  } finally { unarchiving.delete(w.id) }
}
function toggleArchived() { archived.value = !archived.value; list.value = []; load() }
const pctOf = (w: any) => Math.max(0, Math.min(100, Number(w.completion?.completion_pct ?? 0)))
// 新手導覽：剛註冊、什麼都還沒做時先帶去導覽頁（每個分頁工作階段一次，按返回不會一直被拉回去）
const tour = useOnboarding()
onMounted(async () => {
  load()
  const s = await tour.ensure()
  let welcomed = false
  try { welcomed = !!sessionStorage.getItem('ws_tour_welcomed') } catch {}
  if (tour.active.value && s && s.steps.every(x => !x.done) && !welcomed) navigateTo('/welcome')
})
</script>
<template>
  <main class="c-page">
    <CreatorHeader :title="archived ? $t('lists.dashboard.showArchived') : $t('lists.dashboard.title')">
      <!-- 標題列動作（桌面）；手機的新建仍是右下浮動鈕 -->
      <template #title-actions>
        <div class="dsh-acts">
          <button class="c-btn small" @click="toggleArchived"><UiIcon v-if="archived" name="back" :size="16" />{{ archived ? $t('lists.dashboard.backToLists') : $t('lists.dashboard.showArchived') }}</button>
          <NuxtLink v-if="list.length && !archived" to="/lists/new" class="c-btn primary dsh-new"><UiIcon name="plus" :size="16" />{{ $t('lists.dashboard.newFab') }}</NuxtLink>
        </div>
      </template>
    </CreatorHeader>
    <CreatorAccountNudge />
    <p v-if="err" class="c-err" role="alert">{{ err }} <button class="c-btn" @click="load()">{{ $t('lists.common.retry') }}</button></p>
    <template v-else-if="loading && !list.length">
      <p class="c-mute" role="status">{{ $t('lists.common.loading') }}</p>
      <div class="c-grid dsh-skel" aria-hidden="true"><div v-for="n in 3" :key="n" class="c-card"><i /><i /><i /></div></div>
    </template>
    <div v-else-if="!list.length && archived" class="x-empty"><span class="dsh-zero" aria-hidden="true">00</span><p class="c-m0">{{ $t('lists.dashboard.archivedEmpty') }}</p></div>
    <div v-else-if="!list.length" class="x-empty dsh-empty">
      <span class="dsh-zero" aria-hidden="true">00</span>
      <div class="dsh-ghost" aria-hidden="true"><i /><b /><b /><em /></div>
      <p class="c-m0">{{ $t('lists.dashboard.empty') }}</p>
      <NuxtLink to="/lists/new" class="c-btn primary c-mt12"><UiIcon name="plus" :size="16" />{{ $t('lists.dashboard.create') }}</NuxtLink>
    </div>
    <div class="c-grid dsh-grid">
    <article v-for="w in list" :key="w.id" class="c-card link dsh" :class="{ bad: w.moderation_status === 'hidden' }">
      <img class="c-thumb dsh-cover" :src="coverSrc(w)" alt="">
      <NuxtLink :to="`/lists/${w.id}/edit`" class="c-stretch dsh-title"><strong>{{ w.title }}</strong></NuxtLink>
      <div class="dsh-meta-row"><span class="c-mute dsh-kind">{{ $t('lists.common.personal') }}</span><CreatorStatusBadge :v="w.moderation_status === 'hidden' ? 'hidden' : w.status" /></div>
      <div v-if="w.completion?.item_count" class="dsh-gauge">
        <b class="dsh-pct" aria-hidden="true">{{ pctOf(w) }}<small>%</small></b>
        <div class="dsh-gc">
          <div class="c-bar dsh-prog" aria-hidden="true"><i :style="{ width: pctOf(w) + '%' }" /></div>
          <div class="c-mute dsh-meta">{{ $t('lists.dashboard.completion', { pct: w.completion?.completion_pct ?? 0, done: w.completion?.fulfilled_count ?? 0, total: w.completion?.item_count ?? 0 }) }}</div>
        </div>
      </div>
      <div v-if="w.moderation_status === 'hidden'" class="c-err" role="alert">
        {{ $t('lists.dashboard.hidden', { reason: w.moderation_reason ? $t('lists.common.reasonSuffix', { reason: w.moderation_reason }) : '' }) }}
        <SupportLink :topic="w.title" />
      </div>
      <p v-if="rowErr[w.id]" class="c-err" role="alert">{{ rowErr[w.id] }}</p>
      <div class="c-row dsh-act">
        <NuxtLink :to="`/lists/${w.id}/progress`" class="c-btn c-grow">{{ $t('lists.common.progress') }}</NuxtLink>
        <template v-if="w.status === 'archived'">
          <button class="c-btn" @click="unarchive(w)">{{ $t('lists.dashboard.unarchive') }}</button>
          <button class="c-btn danger" data-testid="purge-btn" @click="purge = w; purgeWord = ''; purgeErr = ''">{{ $t('lists.dashboard.purge') }}</button>
        </template>
        <button v-else-if="w.status === 'draft'" class="c-btn danger" data-testid="purge-btn" @click="purge = w; purgeWord = ''; purgeErr = ''">{{ $t('lists.dashboard.purge') }}</button>
        <button v-else class="c-btn danger" @click="del = w; delErr = ''">{{ $t('lists.dashboard.archive') }}</button>
      </div>
    </article>
    </div>
    <button v-if="cursor" class="c-btn block dsh-more" :disabled="loading" @click="load(true)">{{ $t('lists.dashboard.loadMore') }}</button>
    <NuxtLink v-if="list.length && !archived" to="/lists/new" class="c-btn primary c-fab dsh-fab"><UiIcon name="plus" :size="16" />{{ $t('lists.dashboard.newFab') }}</NuxtLink>
    <CreatorConfirm :open="!!del" :title="$t('lists.dashboard.archiveTitle')" :text="$t('lists.dashboard.archiveText', { title: del?.title })" :ok="$t('lists.dashboard.archiveOk')" danger :busy="delBusy" :error="delErr" @close="del = null" @ok="archive" />
    <CreatorConfirm :open="!!purge" :title="$t('lists.dashboard.purgeTitle')" :text="$t(purge?.status === 'draft' ? 'lists.dashboard.purgeDraftText' : 'lists.dashboard.purgeText', { title: purge?.title })" :ok="$t('lists.dashboard.purgeOk')" danger :busy="purgeBusy" :disabled="purge?.status !== 'draft' && purgeWord.trim() !== purge?.title?.trim()" :error="purgeErr" @close="!purgeBusy && (purge = null)" @ok="purgeList">
      <label v-if="purge?.status !== 'draft'" class="c-field"><span>{{ $t('lists.dashboard.purgePrompt', { title: purge?.title }) }}</span><input v-model="purgeWord" autocomplete="off"></label>
    </CreatorConfirm>
  </main>
</template>
<style scoped>
/* 標題列：h1 ｜ 已封存的清單 ｜ 新建（CreatorHeader 的 title-actions slot） */
.dsh-acts{display:flex;align-items:center;gap:8px;flex:none}
.dsh-acts .c-btn{font-size:13px}
.dsh-acts .c-btn:not(.primary){border-color:var(--line)}
.dsh-new{display:none!important}
@media (min-width:768px){.dsh-new{display:inline-flex!important}.dsh-fab{display:none!important}}
.dsh-grid{margin-bottom:16px}
/* 清單卡：封面｜標題＋（類型・狀態）；下方進度線、操作列 */
.dsh{display:grid;grid-template-columns:72px minmax(0,1fr);grid-template-rows:auto 1fr;column-gap:14px;align-content:start;padding:16px;overflow:hidden}
.dsh .dsh-cover{grid-column:1;grid-row:1/3;width:72px;height:72px;background:var(--bg-alt);outline:1px solid var(--line);outline-offset:-1px;object-fit:cover}
.dsh .dsh-cover[src$='.svg']{object-fit:contain}
.dsh-title{grid-column:2;grid-row:1;align-self:start;margin-bottom:4px;align-items:flex-start!important}
.dsh-title strong{font-size:17px;line-height:1.3;font-weight:800;letter-spacing:-.005em;display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical;overflow:hidden}
.dsh-meta-row{grid-column:2;grid-row:2;align-self:center;display:flex;flex-wrap:wrap;align-items:center;gap:6px 10px}
.dsh-kind{font:600 11px/1.4 var(--mono);letter-spacing:.1em;text-transform:uppercase}
.dsh-gauge{grid-column:1/-1;display:flex;align-items:center;gap:12px;margin:16px 0 0;padding-top:14px;border-top:1px dashed var(--line)}
.dsh-pct{flex:none;min-width:3.2ch;font-size:26px;line-height:1;font-weight:900;letter-spacing:-.03em;font-variant-numeric:tabular-nums;color:var(--fg)}
.dsh-pct small{font-size:13px;letter-spacing:0;margin-left:2px;color:var(--red-text)}
.dsh-gc{flex:1;min-width:0}
.dsh .dsh-prog{height:6px;margin:0 0 6px}
.dsh-meta{font:500 11px/1.4 var(--mono);letter-spacing:.04em}
.dsh .c-err{grid-column:1/-1;margin:12px 0 0}
.dsh-act{grid-column:1/-1;margin:14px 0 0;padding-top:12px;border-top:1px solid var(--line);gap:8px}
.dsh-act .c-btn.c-grow{flex:none}
.dsh-act .c-btn.danger{margin-left:auto;border-color:transparent;color:var(--mute);font-weight:600}
@media (hover:hover) and (pointer:fine){.dsh-act .c-btn.danger:not([disabled]):hover{background:var(--bad);color:#fff;border-color:var(--bad)}}
.dsh-more{margin:0 0 16px}
/* 空狀態：虛線斜線框、巨大 00、幽靈卡片 */
.dsh-empty{padding:44px 20px 40px;margin-top:4px}
.dsh-zero{font:900 clamp(96px,26vw,168px)/.8 var(--font);letter-spacing:-.06em;color:transparent;-webkit-text-stroke:2px var(--ink-line);font-variant-numeric:tabular-nums}
.dsh-ghost{display:grid;grid-template-columns:44px 1fr;grid-template-rows:12px 12px 8px;gap:8px 12px;width:min(260px,70%);margin:8px 0 12px;padding:12px;border:1px solid var(--line);background:var(--card);opacity:.9}
.dsh-ghost i{grid-row:1/3;background:var(--hatch),var(--bg-alt);outline:1px solid var(--line);outline-offset:-1px}
.dsh-ghost b{background:var(--line)}.dsh-ghost b+b{width:60%}
.dsh-ghost em{grid-column:1/3;background:var(--hatch),var(--bg-alt)}
.dsh-skel .c-card{min-height:210px;display:grid;align-content:start;gap:12px}
.dsh-skel i{display:block;height:14px;background:var(--hatch),var(--bg-alt)}
.dsh-skel i:first-child{height:40px}
</style>
