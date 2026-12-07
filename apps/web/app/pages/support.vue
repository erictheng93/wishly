<script setup lang="ts">
import '~/assets/creator-pages.css'
const { t } = useI18n()
useSeoMeta({ title: () => t('me.support.title'), robots: 'noindex' })
const { api } = useApi()
const { user, fetchMe } = useAuth()
const route = useRoute()
const CATEGORIES = ['account', 'wishlist', 'payment', 'wallet', 'other'] as const
const q = (k: string) => (typeof route.query[k] === 'string' ? route.query[k] as string : '')

const ready = ref(false), loading = ref(false), listErr = ref('')
const rows = ref<any[]>([])
const category = ref<string>((CATEGORIES as readonly string[]).includes(q('category')) ? q('category') : 'other')
const wishlistId = ref(/^[0-9a-f-]{36}$/i.test(q('wishlist')) ? q('wishlist') : '')
const body = ref(''), email = ref(''), tsToken = ref(''), capKey = ref(0)
const siteKey = useRuntimeConfig().public.turnstileSiteKey as string
const busy = ref(false), err = ref(''), sent = ref('')

const lookupId = ref(''), lookupEmail = ref(''), lookupCaptcha = ref(''), lookupKey = ref(0)
const lookupBusy = ref(false), lookupError = ref(''), lookupSent = ref(false)
const guestToken = ref(''), verifiedId = ref(''), guestTicket = ref<any>(null)
const sessionKey = 'wishly-support-ticket'
const ticketPattern = '[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}'

async function requestLink() {
  if (lookupBusy.value) return
  lookupError.value = ''
  lookupSent.value = false
  if (siteKey && !lookupCaptcha.value) { lookupError.value = t('errors.CAPTCHA_REQUIRED'); return }
  lookupBusy.value = true
  try {
    await api('/public/support-requests/access', { method: 'POST', noRedirect: true, body: {
      id: lookupId.value.trim(), email: lookupEmail.value.trim(), turnstile_token: lookupCaptcha.value || undefined,
    } })
    lookupSent.value = true
  } catch (e) { lookupError.value = errMsg(e) } finally {
    lookupCaptcha.value = ''; lookupKey.value++; lookupBusy.value = false
  }
}

function leaveGuestTicket() {
  guestTicket.value = null
  guestToken.value = ''
  try { sessionStorage.removeItem(sessionKey) } catch { /* storage may be disabled */ }
}

async function loadGuestTicket() {
  lookupError.value = ''
  lookupBusy.value = true
  try {
    guestTicket.value = await api(`/public/support-requests/${verifiedId.value}`, { noRedirect: true, headers: { 'x-support-token': guestToken.value } })
  } catch (e: any) {
    if (e.status === 404) leaveGuestTicket()
    lookupError.value = errMsg(e)
  } finally { lookupBusy.value = false }
}

async function openGuestTicket() {
  const hash = new URLSearchParams(window.location.hash.slice(1))
  if (!hash.has('support_proof')) {
    try {
      const saved = JSON.parse(sessionStorage.getItem(sessionKey) ?? 'null')
      if (!saved || !new RegExp('^' + ticketPattern + '$').test(saved.id) || typeof saved.token !== 'string') return
      verifiedId.value = saved.id
      lookupId.value = saved.id
      guestToken.value = saved.token
    } catch { return }
    await loadGuestTicket()
    return
  }
  window.history.replaceState(window.history.state, '', window.location.pathname + window.location.search)
  leaveGuestTicket()
  const id = hash.get('support_id') ?? ''
  const proof = hash.get('support_proof')
  if (!new RegExp('^' + ticketPattern + '$').test(id) || !proof) {
    lookupError.value = t('me.support.invalidLink')
    return
  }
  lookupId.value = id
  try {
    const { token } = await api('/public/support-requests/access/exchange', { method: 'POST', noRedirect: true, body: { id, proof } })
    guestToken.value = token
    verifiedId.value = id
    try { sessionStorage.setItem(sessionKey, JSON.stringify({ id, token })) } catch { /* keep using the in-memory token */ }
    await loadGuestTicket()
  } catch (e) { lookupError.value = errMsg(e) }
}

async function load() {
  loading.value = true; listErr.value = ''
  try { rows.value = (await api('/me/support-requests')).data ?? [] } catch (e) { listErr.value = errMsg(e) } finally { loading.value = false }
}
function onHashChange() {
  if (new URLSearchParams(window.location.hash.slice(1)).has('support_proof')) openGuestTicket()
}
onBeforeUnmount(() => window.removeEventListener('hashchange', onHashChange))
onMounted(async () => {
  window.addEventListener('hashchange', onHashChange)
  const guest = openGuestTicket()
  if (!user.value && useAuthHint().value) await fetchMe()
  await guest
  ready.value = true
  if (user.value) await load()
})

async function submit() {
  if (busy.value) return
  err.value = ''; sent.value = ''
  if (!body.value.trim()) { err.value = t('me.support.bodyRequired'); return }
  if (!user.value && !email.value.trim()) { err.value = t('me.support.emailRequired'); return }
  // 沒 token 必定被後端拒絕，卻會先扣每 IP 每小時 30 次的限流；本機未設 site key 時不要求
  if (!user.value && siteKey && !tsToken.value) { err.value = t('errors.CAPTCHA_REQUIRED'); return }
  busy.value = true
  try {
    if (user.value) {
      const r = await api('/me/support-requests', { method: 'POST', body: { category: category.value, body: body.value, ...(wishlistId.value && category.value === 'wishlist' ? { wishlist_id: wishlistId.value } : {}) } })
      rows.value = [r, ...rows.value]
      sent.value = t('me.support.sent')
    } else {
      const r = await api('/public/support-requests', { method: 'POST', noRedirect: true, body: { email: email.value.trim(), category: category.value, body: body.value, turnstile_token: tsToken.value || undefined } })
      lookupId.value = r.id
      lookupEmail.value = email.value.trim()
      lookupSent.value = false
      lookupError.value = ''
      sent.value = t('me.support.sentGuest', { id: r.id })
    }
    body.value = ''; wishlistId.value = ''
  } catch (e: any) {
    err.value = errMsg(e)
  } finally {
    if (!user.value) { tsToken.value = ''; capKey.value++ }
    busy.value = false
  }
}
</script>
<template>
  <main class="c-page">
    <CreatorHeader :title="$t('me.support.title')" />
    <p v-if="!guestTicket" class="c-mute">{{ $t('me.support.intro') }}</p>
    <p v-if="!ready" class="c-mute" role="status">{{ $t('me.loading') }}</p>
    <template v-else>
      <div aria-live="polite"><p v-if="sent && !guestTicket" class="c-ok" role="status" data-testid="sent">{{ sent }}</p></div>
      <form v-if="!guestTicket" class="c-card sp-form" novalidate data-testid="support-form" @submit.prevent="submit">
        <label v-if="!user" class="c-field"><span>{{ $t('me.support.email') }}</span><input v-model="email" type="email" autocomplete="email" maxlength="254" placeholder="name@example.com" required data-testid="email"></label>
        <p v-if="!user" class="c-mute c-small">{{ $t('me.support.emailHint') }}</p>
        <label class="c-field"><span>{{ $t('me.support.category') }}</span>
          <select v-model="category" data-testid="category"><option v-for="c in CATEGORIES" :key="c" :value="c">{{ $t(`me.support.categories.${c}`) }}</option></select>
        </label>
        <p v-if="user && wishlistId && category === 'wishlist'" class="c-mute c-small" data-testid="wishlist-ref">{{ $t('me.support.wishlistRef') }}</p>
        <label class="c-field"><span>{{ $t('me.support.body') }}</span><textarea v-model="body" rows="6" maxlength="2000" :placeholder="$t('me.support.placeholder')" required data-testid="body" /></label>
        <Turnstile v-if="!user" :key="capKey" v-model="tsToken" />
        <p v-if="err" class="c-err" role="alert" data-testid="err">{{ err }}</p>
        <button class="c-btn primary block" type="submit" :disabled="busy">{{ busy ? $t('me.support.submitting') : $t('me.support.submit') }}</button>
      </form>
      <p v-if="!guestTicket" class="c-mute c-small">{{ $t('me.support.emailAlt') }}<SupportLink :form="false" /></p>

      <form v-if="!guestTicket && (!user || lookupId || lookupError)" class="c-card sp-form" data-testid="lookup" @submit.prevent="requestLink">
        <h2 class="c-h2">{{ $t('me.support.lookup') }}</h2>
        <label class="c-field"><span>{{ $t('me.support.ticketId') }}</span><input v-model.trim="lookupId" required :pattern="ticketPattern" maxlength="36" autocapitalize="none"></label>
        <label class="c-field"><span>{{ $t('me.support.email') }}</span><input v-model.trim="lookupEmail" type="email" required maxlength="254" autocomplete="email"></label>
        <Turnstile :key="lookupKey" v-model="lookupCaptcha" />
        <button class="c-btn" :disabled="lookupBusy">{{ $t('me.support.sendLink') }}</button>
        <p v-if="lookupSent" role="status" class="c-ok">{{ $t('me.support.linkSent') }}</p>
        <p v-if="lookupError" role="alert" class="c-err">{{ lookupError }}
          <button v-if="guestToken" class="c-btn small" type="button" :disabled="lookupBusy" @click="loadGuestTicket">{{ $t('me.retry') }}</button>
        </p>
      </form>

      <template v-if="user || guestTicket">
        <h2 class="c-h2 x-h">{{ $t(guestTicket ? 'me.support.lookup' : 'me.support.mine') }}</h2>
        <p v-if="loading" class="c-mute" role="status">{{ $t('me.loading') }}</p>
        <p v-if="listErr" class="c-err" role="alert">{{ listErr }} <button class="c-btn" @click="load">{{ $t('me.retry') }}</button></p>
        <p v-if="!loading && !rows.length && !guestTicket && !listErr" class="x-empty" data-testid="empty">{{ $t('me.support.empty') }}</p>
        <article v-for="r in guestTicket ? [guestTicket] : rows" :key="r.id" class="c-card" :data-status="r.status">
          <div class="c-row wrap">
            <strong class="c-grow">{{ $t(`me.support.categories.${r.category}`) }}</strong>
            <span class="c-badge">{{ $t(`me.support.status.${r.status}`) }}</span>
          </div>
          <div class="c-mute c-small">{{ $t('me.support.createdAt', { time: fmtTime(r.created_at) }) }}</div>
          <p v-if="guestTicket" class="c-mute c-small">{{ $t('me.support.ticketId') }} · {{ r.id }}</p>
          <p class="sp-text">{{ r.body }}</p>
          <SupportThread :endpoint="`/${guestTicket ? 'public' : 'me'}/support-requests/${r.id}/messages`" :writable="r.status === 'open'" :token="guestTicket ? guestToken : undefined" />
          <div v-if="r.reply" class="sp-reply">
            <div class="c-lbl">{{ $t('me.support.reply') }}<span v-if="r.handled_at" class="c-mute c-small">・{{ fmtTime(r.handled_at) }}</span></div>
            <p class="sp-text c-m0">{{ r.reply }}</p>
          </div>
        </article>
        <button v-if="guestTicket" class="c-btn" @click="leaveGuestTicket">{{ $t('me.support.leaveTicket') }}</button>
      </template>
    </template>
  </main>
</template>
<style scoped>
.sp-form{margin:16px 0;padding:20px}
.sp-text{white-space:pre-wrap;overflow-wrap:anywhere}
.sp-reply{margin-top:12px;padding-top:12px;border-top:1px solid var(--line)}
</style>
