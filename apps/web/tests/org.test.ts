import { describe, expect, it } from 'vitest'
import { permitDaysLeft, editable, nextSteps, staleSites, receiptPrefill, receiptQrUrl, permitStepError, stepOf, taxIdOk } from '../app/utils/org'

const base = { legal_name: 'a', display_name: 'a', org_type: 'association', tax_id: '04595257', registration_no: 'x', authority: 'y',
  rep_name: 'r', contact_name: 'c', contact_phone: '0912', public_email: 'a@b.c' }

describe('org utils', () => {
  it('taxIdOk', () => {
    expect(taxIdOk('04595257')).toBe(true)
    expect(taxIdOk('04595258')).toBe(false)
    expect(taxIdOk('0459525')).toBe(false)
    expect(taxIdOk('abcdefgh')).toBe(false)
  })
  it('editable: needs_changes 只開放被點名欄位', () => {
    const o = { verification_status: 'needs_changes', flagged_fields: ['tax_id'] }
    expect(editable(o, 'tax_id')).toBe(true)
    expect(editable(o, 'intro')).toBe(false)
    expect(editable({ verification_status: 'draft' }, 'intro')).toBe(true)
    expect(editable({ verification_status: 'pending' }, 'intro')).toBe(false)
  })
  it('stepOf', () => {
    expect(stepOf({ ...base, tax_id: '' })).toBe(1)
    expect(stepOf({ ...base, rep_name: '' })).toBe(2)
    expect(stepOf(base)).toBe(3)
    const documents = [{ kind: 'registration' }, { kind: 'permit' }]
    expect(stepOf({ ...base, documents })).toBe(3)
    expect(stepOf({ ...base, documents }, [{ id: 'p' }])).toBe(4)
  })
})

describe('申請第 3 步與接下來', () => {
  const doc = { documents: [{ kind: 'registration' }] }
  it('permitStepError', () => {
    expect(permitStepError(doc, [{}], false)).toBeNull()
    expect(permitStepError(doc, [], false)).toBe('org.apply.docsRequired')
    expect(permitStepError({ documents: [{ kind: 'permit' }] }, [{}], false)).toBe('org.apply.docsRequired')
    expect(permitStepError(null, [], false)).toBe('org.apply.docsRequired')
    expect(permitStepError(doc, [{}], true)).toBe('org.apply.permitPending')
    // 開關關閉：partial 不影響舊行為
    expect(permitStepError(doc, [], false, false, true)).toBe('org.apply.docsRequired')
  })
  it('公益清單開啟：許可選填', () => {
    expect(permitStepError(doc, [], false, true)).toBeNull()
    expect(permitStepError(null, [], false, true)).toBe('org.apply.regRequired') // 登記證照舊必填，訊息不再提許可
    expect(permitStepError({ documents: [{ kind: 'permit' }] }, [{}], false, true)).toBe('org.apply.regRequired')
    expect(permitStepError(doc, [], true, true)).toBe('org.apply.permitPending')
    expect(permitStepError(doc, [], false, true, true)).toBe('org.apply.permitPartial') // 填一半仍擋
    expect(permitStepError(doc, [{}], false, true, true)).toBe('org.apply.permitPartial')
    expect(stepOf({ ...base, documents: [{ kind: 'registration' }] }, [], true)).toBe(4)
    expect(stepOf({ ...base, documents: [{ kind: 'registration' }] }, [], false)).toBe(3)
    expect(stepOf(base, [], true)).toBe(3)
  })
  it('nextSteps', () => {
    const done = (e: unknown[], s: any[]) => nextSteps(e, s).map(x => x.done)
    expect(done([], [])).toEqual([false, false, false])
    expect(done([{}], [{ status: 'draft', site_status: 'active' }])).toEqual([true, true, false])
    expect(done([{}], [{ status: 'active', site_status: 'paused' }])).toEqual([true, true, false])
    expect(done([{}], [{ status: 'active', site_status: 'active' }])).toEqual([true, true, true])
  })

  it('nextSteps：只有據點（掛在他組織事件下）也算已選定事件', () => {
    expect(nextSteps([], [{ status: 'draft', site_status: 'active' }])[0]!.done).toBe(true)
    expect(nextSteps([], [])[0]!.done).toBe(false)
  })

  it('nextSteps：沒有有效許可略過事件與據點，開關開啟才引導建立公益清單', () => {
    const keys = (s: any[], charity: boolean) => nextSteps([], s, { hasPermit: false, charity }).map(x => `${x.key}:${x.done}`)
    expect(keys([], true)).toEqual(['list:false', 'liveList:false'])
    expect(keys([{ status: 'draft', site_status: 'active' }], true)).toEqual(['list:true', 'liveList:false'])
    expect(keys([{ status: 'active', site_status: 'active' }], true)).toEqual(['list:true', 'liveList:true'])
    expect(keys([], false)).toEqual([])
    expect(nextSteps([], [], { hasPermit: true, charity: true }).map(x => x.key)).toEqual(['event', 'site', 'live'])
  })

  it('staleSites：只算綁著失效許可的據點，公益清單（permit_id 為 null）與已關閉者不算', () => {
    const permits = [{ id: 'ok' }, { id: 'bad' }]
    const usable = (p: { id?: string }) => p.id === 'ok'
    const sites = [
      { status: 'active', permit_id: 'ok' },
      { status: 'active', permit_id: 'bad' },
      { status: 'draft', permit_id: 'gone' },
      { status: 'closed', permit_id: 'bad' },
      { status: 'active', permit_id: null },
      { status: 'active' },
    ]
    expect(staleSites(sites, permits, usable)).toEqual([sites[1], sites[2]])
  })

  const C = '0b8f6c2e-1a2b-4c3d-8e4f-5a6b7c8d9e0f', I = '1c9a7d3f-2b3c-4d4e-9f50-6b7c8d9e0f1a'
  it('receiptQrUrl 與 receiptPrefill 可往返', () => {
    const u = new URL(receiptQrUrl('https://wishly.tw', 'abc1234567', C, I, 3))
    expect(u.origin + u.pathname).toBe('https://wishly.tw/receive')
    expect(u.searchParams.get('list')).toBe('abc1234567')
    expect(receiptPrefill(Object.fromEntries(u.searchParams))).toEqual({ claim: C, item: I, qty: 3 })
  })
  it('receiptPrefill：無參數 null、格式錯 invalid', () => {
    expect(receiptPrefill({})).toBeNull()
    expect(receiptPrefill({ claim: 'x', item: I, qty: '1' })).toBe('invalid')
    expect(receiptPrefill({ claim: C, item: I, qty: '0' })).toBe('invalid')
    expect(receiptPrefill({ claim: C, item: I })).toBe('invalid')
    expect(receiptPrefill({ claim: [C], item: I, qty: '1' })).toBe('invalid')
  })
})

describe('permitDaysLeft', () => {
  it('當天 0、跨月、第 30 天顯示、第 31 天與已過期不顯示', () => {
    expect(permitDaysLeft('2026-11-29', '2026-11-29')).toBe(0)
    expect(permitDaysLeft('2026-12-03', '2026-11-29')).toBe(4)
    expect(permitDaysLeft('2026-12-29', '2026-11-29')).toBe(30)
    expect(permitDaysLeft('2026-12-30', '2026-11-29')).toBeNull()
    expect(permitDaysLeft('2026-11-28', '2026-11-29')).toBeNull()
  })
})
