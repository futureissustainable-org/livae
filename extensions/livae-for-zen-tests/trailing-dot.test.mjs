import test from 'node:test'
import assert from 'node:assert/strict'
import { load } from './fake.mjs'

test('a trailing dot is the same site, for gates and hard blocks', async () => {
  const { fake, ask } = await load(new Error('No such native application'))
  const { blockForUrl } = await import('../livae-for-zen/blocks.js')
  assert.equal((await ask({ type: 'gate:info', url: 'https://www.reddit.com./r/all' })).siteId, 'reddit')
  assert.deepEqual(fake.rulesNow()[1].condition.requestDomains, ['reddit.com', 'reddit.com.'])
  assert.equal(blockForUrl('https://www.news.example./a', [{ id: 'news', domains: ['news.example'] }])?.id, 'news')
})
