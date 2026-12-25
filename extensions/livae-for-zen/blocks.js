// Livae for Zen: hard blocks (06.11.2026). A block has no wait and no way through. `domains` match like a
// gate's (the domain and its subdomains); optional `paths` limit a block to addresses whose path is one of
// them or starts with one of them plus "/", for one part of a site (X's /i/grok, not the rest of X).
// The public build has no blocks. A local build adds blocks.json next to this file (kept out of git):
// { "blocks": [ { "id": "adult", "label": "Adult", "domains": ["example.com"], "paths": ["/optional"] } ] }

import { canonicalDomains } from './config.js'

const api = globalThis.browser ?? globalThis.chrome

const valid = b => b && typeof b.id === 'string' && typeof b.label === 'string' &&
  Array.isArray(b.domains) && b.domains.length > 0 && b.domains.every(d => typeof d === 'string' && d !== '') &&
  (b.paths === undefined || (Array.isArray(b.paths) && b.paths.every(p => typeof p === 'string' && p.startsWith('/'))))

let cached = null

export async function currentBlocks () {
  if (cached) return cached
  try {
    const reply = await fetch(api.runtime.getURL('blocks.json'))
    cached = reply.ok
      ? ((await reply.json()).blocks || []).filter(valid).map(b => ({ ...b, domains: canonicalDomains(b.domains) })).filter(b => b.domains.length > 0)
      : []
  } catch {
    cached = [] // no blocks.json in this build
  }
  return cached
}

export const pathBlocked = (block, path) => !block.paths?.length ||
  block.paths.some(p => path === p || path.startsWith(p.replace(/\/$/, '') + '/'))

export function hostMatches (block, host) {
  host = host.toLowerCase().replace(/\.$/, '')
  return block.domains.some(d => host === d || host.endsWith('.' + d))
}

export function blockForUrl (url, blocks) {
  let parsed
  try {
    parsed = new URL(url)
  } catch {
    return null
  }
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return null
  return blocks.find(b => hostMatches(b, parsed.hostname) && pathBlocked(b, parsed.pathname)) || null
}
