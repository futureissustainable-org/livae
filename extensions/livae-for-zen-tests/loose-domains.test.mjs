import test from 'node:test'
import assert from 'node:assert/strict'
import { fakeBrowser } from './fake.mjs'

// The browser's rules take domains only in canonical form (lower case, no scheme, path or spaces) and refuse the
// whole update otherwise. This fake refuses the same way.
const canonical = d => typeof d === 'string' && /^[a-z0-9-]+(\.[a-z0-9-]+)*\.?$/.test(d)

test('domains typed loosely in Livae still gate their sites', async () => {
  const fake = fakeBrowser({
    pass_minutes: 30,
    sites: [
      { id: 'reddit', label: 'Reddit', domains: ['Reddit.com', ' https://old.reddit.com/r/all '], seconds: 7, step: 0 },
      { id: 'junk', label: 'Junk', domains: ['not a domain', ''], seconds: 5, step: 0 },
      { id: 'news', label: 'News', domains: ['news.example', 'bad domain'], seconds: 5, step: 0 }
    ],
    quotes: []
  })
  const update = fake.api.declarativeNetRequest.updateDynamicRules
  fake.api.declarativeNetRequest.updateDynamicRules = async change => {
    for (const rule of change.addRules) {
      for (const d of rule.condition.requestDomains) if (!canonical(d)) throw new Error('Invalid domain ' + d)
    }
    return update(change)
  }
  globalThis.browser = fake.api
  await import('../livae-for-zen/background.js')
  await fake.listeners.installed[0]()
  const ask = message => new Promise(resolve => fake.listeners.message[0](message, {}, resolve))

  assert.deepEqual(fake.rulesNow().map(r => r.condition.requestDomains), [['reddit.com', 'reddit.com.', 'old.reddit.com', 'old.reddit.com.'], ['news.example', 'news.example.']])
  assert.equal((await ask({ type: 'gate:info', url: 'https://www.reddit.com/r/rust' })).seconds, 7)
  assert.equal(await ask({ type: 'gate:info', url: 'https://junk.example/' }), null)
  assert.deepEqual(await ask({ type: 'gate:pass', siteId: 'reddit' }), { ok: true })
  assert.deepEqual(fake.passesNow(), ['reddit.com'], 'a pass lies over the gate')
})

test('a domain typed with www. covers the bare domain too', async () => {
  const { canonicalDomains } = await import('../livae-for-zen/config.js')
  assert.deepEqual(canonicalDomains(['www.reddit.com', 'Reddit.com', 'https://WWW.old.reddit.com/x', 'www.example']), ['reddit.com', 'old.reddit.com', 'www.example'])
})
