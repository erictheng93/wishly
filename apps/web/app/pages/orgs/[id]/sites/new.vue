<script setup lang="ts">
// 建立據點：選事件與有效的勸募許可，成功後進入清單編輯頁加品項
// ?general=1＝公益清單模式（組織的常態清單，不選事件與許可）；開關關閉時直接導回主控台（後端本來就會 422，不如不給表單）
definePageMeta({ middleware: 'auth' })
const { t } = useI18n()
const id = useRoute().params.id as string
const charityOn = await useCharityEnabled()
const general = useRoute().query.general === '1'
if (general && !charityOn.value) await navigateTo(`/orgs/${id}`, { replace: true })
useHead({ title: () => t(general ? 'org.relief.gNewTitle' : 'org.relief.stNewTitle') })
const { api } = useApi()
const f = reactive({ title: '', description: '', event_id: (useRoute().query.event as string) || '', permit_id: '', site_address: '', recipient_name: '', recipient_phone: '', claim_ttl_hours: 48 as number | null })
const loc = ref<GeoPoint | null>(null)
const events = ref<any[]>([]), permits = ref<any[]>([])
const busy = ref(false), err = ref('')
onMounted(async () => {
  if (general) return
  try {
    const [ev, pm] = await Promise.all([api(`/orgs/${id}/events`), api(`/orgs/${id}/permits`)])
    const list = ev.filter((e: any) => e.moderation_status !== 'hidden' && !e.merged_into) // 下架 / 已合併的事件後端會 422
    // 查重帶來的事件可能是別的組織建立的，不在本組織清單；用公開端點補進選項（不存在 / 下架 / 已合併時不預選）
    // 選項與預選等補齊後才一次出現（使用者補齊前沒有可選項）；清預選只在使用者尚未改選時
    const want = f.event_id
    if (want && !list.some((e: any) => e.id === want)) {
      const slug = useRoute().query.event_slug as string | undefined
      const pub = slug ? await api(`/public/relief-events/${encodeURIComponent(slug)}`).catch(() => null) : null
      if (pub?.event?.id === want) list.push(pub.event)
      else if (f.event_id === want) f.event_id = ''
    }
    const today = taipeiToday()
    const ok = pm.filter((p: any) => p.status === 'approved' && p.valid_from <= today && p.valid_to >= today)
    if (ok.length === 1) f.permit_id = ok[0].id
    events.value = list; permits.value = ok
  } catch (e) { err.value = errMsg(e) }
})
async function submit() {
  err.value = ''; busy.value = true
  try {
    const r = await api(`/orgs/${id}/sites`, { method: 'POST', body: { ...f, ...(general ? { event_id: undefined, permit_id: undefined } : {}), title: f.title.trim(), description: f.description || undefined, claim_ttl_hours: f.claim_ttl_hours ?? undefined, ...(loc.value ? { location: loc.value } : {}) } })
    await navigateTo(`/lists/${r.id}/edit`)
  } catch (e: any) {
    err.value = e.code === 'ORG_NOT_VERIFIED' ? t('org.relief.notVerified') : errMsg(e)
  } finally { busy.value = false }
}
</script>

<template>
  <main class="c-page">
    <CreatorHeader :title="$t(general ? 'org.relief.gNewTitle' : 'org.relief.stNewTitle')" :back="`/orgs/${id}`" />
    <form class="c-card fm" @submit.prevent="submit">
      <p v-if="general" class="c-mute">{{ $t('org.relief.gIntro') }}</p>
      <div class="fm-grid">
      <label v-if="!general" class="c-field"><span>{{ $t('org.relief.stEvent') }}</span>
        <select v-model="f.event_id" name="event_id" required><option value="" disabled>{{ $t('org.relief.stEventPick') }}</option><option v-for="e in events" :key="e.id" :value="e.id">{{ e.name }} · {{ e.occurred_on }}</option></select>
        <NuxtLink :to="`/orgs/${id}/events/new`">{{ $t('org.relief.stNewEvent') }}</NuxtLink>
      </label>
      <label v-if="!general" class="c-field"><span>{{ $t('org.relief.stPermit') }}</span>
        <select v-model="f.permit_id" name="permit_id" required><option value="" disabled>{{ $t('org.relief.stPermitPick') }}</option><option v-for="p in permits" :key="p.id" :value="p.id">{{ p.permit_no }} · {{ p.valid_from }} - {{ p.valid_to }}</option></select>
        <small v-if="!permits.length" class="c-err">{{ $t('org.relief.stNoPermit') }} <NuxtLink :to="`/orgs/${id}#permits`">{{ $t('org.relief.stNoPermitLink') }}</NuxtLink></small>
      </label>
      <label class="c-field"><span>{{ $t(general ? 'org.relief.gTitleLabel' : 'org.relief.stTitle') }}</span><input v-model="f.title" name="title" maxlength="100" required></label>
      <label class="c-field"><span>{{ $t('org.relief.stDesc') }}</span><textarea v-model="f.description" rows="2" /></label>
      <label class="c-field"><span>{{ $t('org.relief.stAddr') }}</span><input v-model="f.site_address" name="site_address" maxlength="200" required></label>
      <CreatorSiteLocationPicker v-if="!general" v-model="loc" />
      <label class="c-field"><span>{{ $t('org.relief.stRecipient') }}</span><input v-model="f.recipient_name" name="recipient_name" maxlength="50" required></label>
      <label class="c-field"><span>{{ $t('org.relief.stPhone') }}</span><input v-model="f.recipient_phone" name="recipient_phone" type="tel" maxlength="30" required></label>
      <label class="c-field"><span>{{ $t('org.relief.stTtl') }}</span><input v-model.number="f.claim_ttl_hours" type="number" inputmode="numeric" min="1" max="720"></label>
      </div>
      <p v-if="err" class="c-err c-errbox" role="alert">{{ err }}</p>
      <button class="c-btn primary block" :disabled="busy">{{ $t(general ? 'org.relief.gSubmit' : 'org.relief.stSubmit') }}</button>
    </form>
  </main>
</template>

<style scoped>
.fm{padding:20px;border-top:2px solid var(--ink-line);margin-bottom:20px}
.fm .c-btn.primary{width:fit-content;min-width:160px}
.fm-grid{display:grid;grid-template-columns:1fr;gap:0 24px}
.fm-grid>.c-field:has(textarea),.fm-grid>fieldset,.fm-grid>.fm-wide{grid-column:1/-1}
@media (min-width:768px){.fm-grid{grid-template-columns:1fr 1fr}}
.fm textarea{resize:vertical;min-height:96px}
.fm fieldset{border:1px solid var(--line);padding:12px 16px 4px;margin:0 0 18px;min-width:0}
.fm fieldset legend{font:600 11px var(--mono);letter-spacing:.12em;text-transform:uppercase;color:var(--mute);padding:0 6px}
.fm fieldset .c-switch{display:inline-flex;width:calc(50% - 6px);min-width:120px;margin:0}
.fm .c-field>a{display:inline-flex;margin-top:6px;font-size:14px;font-weight:700;text-decoration:underline;text-decoration-color:var(--red);text-underline-offset:4px}
.fm>.c-btn.block{margin:6px 0 12px}
.fm-sim{padding:0;border-top:2px solid var(--ink-line);margin-bottom:20px}
.fm-sim>*{margin-left:18px;margin-right:18px}
.fm-sim>.c-h2{margin:0 0 14px;padding:14px 18px;background:var(--bg-alt);border-bottom:1px solid var(--line)}
.fm-sim>.c-btn{margin-bottom:18px;width:calc(100% - 36px)}
.fm-sim article.c-card{margin-bottom:12px}
</style>
