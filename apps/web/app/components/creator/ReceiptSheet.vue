<script setup lang="ts">
// 登記實收對話框（據點實收頁與據點編輯頁共用）：送出請求、錯誤、Idempotency-Key、超收確認、作廢都在這裡；
// 成功後 emit saved，由頁面自己關閉並重新載入。item 為 null 時關閉
// item：{ id, title, funding_mode, qty_needed, total, entries? }，兩頁各自把後端資料整理成這個形狀
import { maybeApplied } from '~/utils/errors'
const props = defineProps<{
  org: string
  item: any | null
  prefill?: { claimId?: string; qty?: number }
  voidable?: boolean // 明細可作廢（只有實收頁；編輯頁不給）
}>()
const emit = defineEmits<{ close: []; saved: [] }>()
const { t } = useI18n()
const { api } = useApi()
const key = ref(''), f = reactive({ qty: 1, note: '', claimId: '' }), busy = ref(false), err = ref(''), overAsk = ref(false)
// 以品項 id 為準：背景重載換了 item 物件不重設表單；預填值只在開啟當下套用
watch(() => props.item?.id, (id) => {
  if (!id) return
  key.value = crypto.randomUUID()
  Object.assign(f, { qty: props.prefill?.qty ?? 1, note: '', claimId: props.prefill?.claimId ?? '' })
  err.value = ''
}, { immediate: true })
// 超收只提示：累計 + 本次 > 需求時先確認，後端不擋（眾籌品項沒有數量需求，不確認）
function submit() {
  if (f.claimId.trim() && !/^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i.test(f.claimId.trim())) { err.value = t('org.relief.receiptClaimInvalid'); return }
  if (props.item.funding_mode === 'quantity' && (props.item.total ?? 0) + Number(f.qty) > props.item.qty_needed) overAsk.value = true
  else save()
}
async function save() {
  overAsk.value = false; busy.value = true; err.value = ''
  try {
    await api(`/orgs/${props.org}/receipts`, { method: 'POST', headers: { 'Idempotency-Key': key.value }, noRedirect: true, body: { item_id: props.item.id, qty: Number(f.qty), note: f.note || undefined, claim_id: f.claimId.trim() || undefined } })
    emit('saved')
  } catch (e: any) { err.value = errMsg(e); if (!maybeApplied(e)) key.value = crypto.randomUUID() } finally { busy.value = false }
}
const voiding = ref<any>(null), voidReason = ref(''), voidBusy = ref(false), voidErr = ref('')
function openVoid(e: any) { voiding.value = e; voidReason.value = ''; voidErr.value = '' }
async function doVoid() {
  voidBusy.value = true; voidErr.value = ''
  try {
    await api(`/orgs/${props.org}/receipts/${voiding.value.id}/void`, { method: 'POST', noRedirect: true, body: { reason: voidReason.value.trim() } })
    voiding.value = null; emit('saved')
  } catch (e) { voidErr.value = errMsg(e) } finally { voidBusy.value = false }
}
</script>

<template>
  <CreatorSheet :open="!!item" :title="$t('org.relief.receiptTitle')" :busy="busy" @close="emit('close')">
    <form v-if="item" @submit.prevent="submit">
      <p class="rc-head"><strong>{{ item.title }}</strong><span class="c-mute">　{{ $t('org.relief.receiptTotal', { n: item.total ?? 0 }) }}</span></p>
      <ul class="c-mute rc-hist">
        <li v-for="e in item.entries ?? []" :key="e.id">
          <div class="rc-txt">
            <span :class="{ 'rc-void': e.voided_at }">+{{ e.qty }} {{ e.note }} {{ $t('org.relief.receiptBy', { name: e.recorded_by_name, time: fmtTime(e.created_at) }) }}</span>
            <span v-if="e.voided_at">　{{ $t('org.relief.receiptVoided', { reason: e.void_reason }) }}</span>
          </div>
          <button v-if="voidable && e.can_void" type="button" class="c-btn small"@click="openVoid(e)">{{ $t('org.relief.receiptVoid') }}</button>
        </li>
      </ul>
      <label class="c-field"><span>{{ $t('org.relief.receiptQty') }}</span><input v-model="f.qty" name="qty" type="number" inputmode="numeric" min="1" required></label>
      <label v-if="item.funding_mode === 'quantity'" class="c-field"><span>{{ $t('org.relief.receiptClaim') }}</span><input v-model.trim="f.claimId" name="claim_id" autocapitalize="none" :spellcheck="false" maxlength="36"><small>{{ $t('org.relief.receiptClaimHint') }}</small></label>
      <label class="c-field"><span>{{ $t('org.relief.receiptNote') }}</span><input v-model="f.note" name="note" maxlength="200"></label>
      <p v-if="err" class="c-err c-errbox" role="alert">{{ err }}</p>
      <button class="c-btn primary block" :disabled="busy">{{ $t('org.relief.receiptSave') }}</button>
    </form>
  </CreatorSheet>
  <CreatorConfirm :open="overAsk" :title="$t('org.relief.receiptOverTitle')" :text="$t('org.relief.receiptOverText', { n: item?.qty_needed })" :ok="$t('org.relief.receiptSave')" @close="overAsk = false" @ok="save" />
  <CreatorConfirm v-if="voidable" :open="!!voiding" :title="$t('org.relief.receiptVoidTitle')" :ok="$t('org.relief.receiptVoid')" danger :busy="voidBusy" :disabled="!voidReason.trim()" :error="voidErr" @close="voiding = null" @ok="doVoid">
    <label class="c-field"><span>{{ $t('org.relief.receiptVoidReason') }}</span><input v-model="voidReason" name="reason" maxlength="200" required></label>
  </CreatorConfirm>
</template>

<style scoped>
.rc-head{display:flex;flex-wrap:wrap;align-items:baseline;gap:4px 12px;margin:0 0 12px;padding-bottom:10px;border-bottom:1px solid var(--ink-line)}
.rc-hist{list-style:none;padding:0;margin:0 0 18px;font:500 12px/1.5 var(--mono)}
.rc-hist li{display:flex;align-items:center;gap:12px;padding:8px 0;border-bottom:1px dotted var(--line);overflow-wrap:anywhere}
.rc-hist li:last-child{border-bottom:0}
.rc-txt{flex:1;min-width:0}
.rc-hist .c-btn{flex:none}
.rc-void{text-decoration:line-through}
</style>
