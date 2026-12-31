import { expect, it } from 'vitest'
import { maybeApplied } from '../app/utils/errors'

it('斷線、5xx、401、408、429 視為結果不明', () => {
  for (const e of [{ code: 'NETWORK' }, { status: 0 }, { status: 500 }, { status: 503 }, { status: 401 }, { status: 408 }, { status: 429 }]) expect(maybeApplied(e)).toBe(true)
  for (const e of [{ status: 400 }, { status: 409, code: 'IDEMPOTENCY_CONFLICT' }, { status: 403 }, { code: 'BAD' }]) expect(maybeApplied(e)).toBe(false)
})
