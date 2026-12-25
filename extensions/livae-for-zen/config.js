// Livae for Zen: the only file you need to edit to tune behaviour.

// Each entry is one gate. `domains` covers the domain and all its subdomains
// (www.reddit.com, old.reddit.com, m.youtube.com all match).
//
// `seconds` is the first wait of the day. `step` is what each pass adds to it
// for the rest of the day; 0 means the wait never grows. Resets at local
// midnight, and there is no ceiling where step > 0. An optional `pass_minutes`
// gives that site its own pass length instead of PASS_MINUTES.
export const SITES = [
  { id: 'x', label: 'X', domains: ['twitter.com', 'x.com'], seconds: 20, step: 5 },
  { id: 'reddit', label: 'Reddit', domains: ['reddit.com'], seconds: 20, step: 5 },
  { id: 'youtube', label: 'YouTube', domains: ['youtube.com'], seconds: 5, step: 0 },
  { id: 'instagram', label: 'Instagram', domains: ['instagram.com'], seconds: 5, step: 0 }
]

// Once through, how long the site stays open before the gate returns.
export const PASS_MINUTES = 15

// A domain as the browser's rules take it: lower case, without a scheme, path, port or spaces ("Reddit.com" and
// " https://old.reddit.com/r/all " both work). Null when it is not a domain. One domain the browser refuses would
// stop every rule from updating.
export function canonicalDomain (text) {
  if (typeof text !== 'string') return null
  const typed = text.trim()
  try {
    // A rule on reddit.com also covers www.reddit.com, not the other way round: a leading www. is dropped (11.11.2026).
    const host = new URL(/^[a-z][a-z0-9+.-]*:\/\//i.test(typed) ? typed : 'http://' + typed).hostname.replace(/^\.+|\.+$/g, '')
      .replace(/^www\.(?=[^.]+\.)/, '')
    return /^[a-z0-9-]+(\.[a-z0-9-]+)+$/.test(host) ? host : null
  } catch {
    return null
  }
}

// The domains of a site or a block in canonical form, without the unusable ones.
export const canonicalDomains = domains => [...new Set(domains.map(canonicalDomain).filter(Boolean))]

// "reddit.com." is reddit.com to the network, but another name to the browser's rules.
export const withDot = domains => domains.flatMap(d => [d, d + '.'])

export function siteForUrl (url, sites = SITES) {
  let host
  try {
    const parsed = new URL(url)
    if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return null
    host = parsed.hostname.replace(/\.$/, '')
  } catch {
    return null
  }
  return sites.find(site =>
    site.domains.some(domain => host === domain || host.endsWith('.' + domain))
  ) || null
}
