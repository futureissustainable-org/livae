// Livae for Zen reads its sites, waits and quotes from Livae when Livae is installed (native messaging host
// com.mateus.livae). Without Livae, or when it does not answer, the built-in config.js and quotes.json stay in use.
// A local build can tune single sites on top of either with sites.json next to this file (kept out of git):
// { "sites": { "youtube": { "seconds": 5, "step": 5, "pass_minutes": 30 } } }

import { SITES, PASS_MINUTES, canonicalDomains } from './config.js'

const api = globalThis.browser ?? globalThis.chrome
const HOST = 'com.mateus.livae'

const validSite = s => s && typeof s.id === 'string' && typeof s.label === 'string' &&
  Array.isArray(s.domains) && s.domains.length > 0 && s.domains.every(d => typeof d === 'string') &&
  Number.isFinite(s.seconds) && Number.isFinite(s.step)

const validQuote = q => q && typeof q.text === 'string' && q.text.trim() !== ''

// The fields sites.json may set, each a whole number of seconds or minutes; a pass needs at least one minute.
const TUNABLE = { seconds: 0, step: 0, pass_minutes: 1 }
let local = null

async function localTuning () {
  if (local) return local
  try {
    const reply = await fetch(api.runtime.getURL('sites.json'))
    const sites = reply.ok ? (await reply.json()).sites || {} : {}
    local = Object.fromEntries(Object.entries(sites).map(([id, tune]) => [id, Object.fromEntries(
      Object.entries(TUNABLE).filter(([k, min]) => Number.isInteger(tune?.[k]) && tune[k] >= min).map(([k]) => [k, tune[k]]))]))
  } catch {
    local = {} // no sites.json in this build
  }
  return local
}

// Ask Livae once; keep what it says in storage so the gate works the same while Livae is not running.
export async function refreshFromLivae () {
  try {
    const reply = await api.runtime.sendNativeMessage(HOST, { get: 'gate' })
    // Its settings file has an error: the last copy stays, not the defaults.
    if (reply?.error) return false
    // Domains as typed in Livae's settings, made canonical; a site left without one is skipped.
    const sites = (reply?.sites || []).filter(validSite)
      .map(s => ({ ...s, domains: canonicalDomains(s.domains) })).filter(s => s.domains.length > 0)
    const quotes = (reply?.quotes || []).filter(validQuote)
    // An empty list is a choice (no sites); a list with nothing usable in it is not.
    const none = Array.isArray(reply?.sites) && reply.sites.length === 0
    if (!sites.length && !quotes.length && !none) return false
    await api.storage.local.set({
      livae: {
        sites: sites.length || none ? sites : null,
        passMinutes: Number.isFinite(reply.pass_minutes) && reply.pass_minutes > 0 ? reply.pass_minutes : null,
        quotes: quotes.length ? quotes.map(q => ({ text: q.text, author: q.author || '' })) : null,
        at: Date.now()
      }
    })
    return true
  } catch {
    return false // Livae not installed or not answering: keep the last copy or the built-in defaults
  }
}

export async function currentSites () {
  const { livae } = await api.storage.local.get('livae')
  const tuning = await localTuning()
  return (livae?.sites || SITES).map(site => tuning[site.id] ? { ...site, ...tuning[site.id] } : site)
}

// How long a pass lasts: the site's own pass_minutes when it has one, else the pass length for every site.
export async function passMinutes (site) {
  if (Number.isFinite(site?.pass_minutes) && site.pass_minutes > 0) return site.pass_minutes
  const { livae } = await api.storage.local.get('livae')
  return livae?.passMinutes || PASS_MINUTES
}

export async function currentQuotes () {
  const { livae } = await api.storage.local.get('livae')
  if (livae?.quotes?.length) return livae.quotes
  return (await fetch(api.runtime.getURL('quotes.json'))).json()
}
