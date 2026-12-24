<script setup lang="ts">
// 近期驗證（403 REAUTH_REQUIRED）：密碼或寄到已綁 Email 的驗證碼開 10 分鐘窗口；只有 LINE / Google 者改重新登入
const props = defineProps<{ text?: string, redirect: string }>()
const emit = defineEmits<{ done: [], cancel: [] }>()
const { api } = useApi()
const { user, logout } = useAuth()
const hasEmail = computed(() => (user.value?.identities ?? []).some((i: any) => i.provider === 'email'))
const pw = ref(''), code = ref(''), sent = ref(false), busy = ref(false), err = ref('')
async function sendCode() {
  busy.value = true; err.value = ''
  try { await api('/me/reauth/code', { method: 'POST' }); sent.value = true } catch (e) { err.value = errMsg(e) } finally { busy.value = false }
}
async function submit() {
  busy.value = true; err.value = ''
  try {
    await api('/me/reauth', { method: 'POST', body: pw.value ? { password: pw.value } : { code: code.value } })
    emit('done')
  } catch (e) { err.value = errMsg(e) } finally { busy.value = false }
}
</script>
<template>
  <div class="c-card" role="group" :aria-label="$t('settings.login.reauth.title')">
    <p class="c-mute">{{ props.text ?? $t('settings.login.reauth.text') }}</p>
    <form v-if="user?.has_password" @submit.prevent="submit">
      <CreatorPasswordField v-model="pw" :label="$t('settings.login.reauth.password')" autocomplete="current-password" />
      <button class="c-btn primary block c-mb" :disabled="busy || !pw">{{ $t('settings.login.reauth.confirm') }}</button>
    </form>
    <form v-if="hasEmail" @submit.prevent="submit">
      <button v-if="!sent" type="button" class="c-btn c-mb" :disabled="busy" @click="sendCode">{{ $t('settings.login.reauth.sendCode') }}</button>
      <template v-else>
        <label class="c-field"><span>{{ $t('settings.login.reauth.code') }}</span><input v-model="code" inputmode="numeric" autocomplete="one-time-code" maxlength="6"></label>
        <button class="c-btn primary block c-mb" :disabled="busy || code.length !== 6">{{ $t('settings.login.reauth.confirm') }}</button>
      </template>
    </form>
    <p v-if="err" class="c-err" role="alert">{{ err }}</p>
    <button type="button" class="c-btn" @click="logout(props.redirect)">{{ $t('settings.login.reauth.relogin') }}</button>
    <button type="button" class="c-btn" @click="emit('cancel')">{{ $t('settings.login.reauth.cancel') }}</button>
  </div>
</template>
