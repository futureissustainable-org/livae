import test from 'node:test'
import assert from 'node:assert/strict'
import { load } from './fake.mjs'

test('an error from Livae keeps the sites and quotes it gave before', async () => {
  const quotes = [{ text: 'Rest.', author: '' }]
  const { fake, ask } = await load({ sites: [{ id: 'news', label: 'News', domains: ['news.example'], seconds: 7, step: 2 }], quotes })
  fake.reply = { error: 'the settings file has an error', quotes: [{ text: 'Another.', author: '' }] }
  await fake.listeners.alarm[0]({ name: 'livae:refresh' })
  assert.deepEqual(fake.rulesNow().map(r => r.condition.requestDomains[0]), ['news.example'])
  assert.deepEqual(await ask({ type: 'gate:quotes' }), quotes)
})
