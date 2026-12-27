import test from 'node:test'
import assert from 'node:assert/strict'
import { load } from './fake.mjs'

test('passes', async t => {
  const { fake, ask } = await load(new Error('No such native application'))
  const pass = siteId => ask({ type: 'gate:pass', siteId })
  const opens = async () => (await ask({ type: 'gate:status' })).map(s => s.opens)

  await t.test('granted at once are all kept, and one site pays once', async () => {
    await Promise.all(['youtube', 'x', 'x', 'instagram'].map(pass))
    assert.deepEqual(fake.passesNow().sort(), ['instagram.com', 'twitter.com', 'youtube.com'])
    assert.deepEqual(await opens(), [1, 0, 1, 1])
  })

  await t.test('a tab restored while the pass runs goes straight through', async () => {
    fake.closeBrowser()
    assert.equal(fake.rulesNow().length, 4, 'every gate is there without the add-on doing anything')
    assert.equal((await ask({ type: 'gate:info', url: 'https://x.com/home' })).seconds, 0)
    await pass('x')
    assert.ok(fake.passesNow().includes('twitter.com'))
    assert.deepEqual(await opens(), [1, 0, 1, 1])
  })
})
