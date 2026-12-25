import test from 'node:test'
import assert from 'node:assert/strict'
import { load } from './fake.mjs'

test('no sites in Livae means no gates', async () => {
  const { fake } = await load({ sites: [], quotes: [{ text: 'Rest.', author: '' }] })
  assert.equal(fake.rulesNow().length, 0)
})
