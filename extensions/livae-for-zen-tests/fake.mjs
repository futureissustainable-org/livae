// Runs Livae for Zen's background script against a fake browser API: with Livae answering, and without it.

export function fakeBrowser (nativeReply) {
  const store = {}
  let rules = []
  let passes = []
  const listeners = { installed: [], startup: [], alarm: [], message: [] }
  const fake = {
    // What Livae answers; an Error when it is not installed.
    reply: nativeReply,
    rulesNow: () => rules,
    passesNow: () => passes.map(r => r.condition.requestDomains[0]),
    // The browser was closed: the session's rules are gone, storage and the other rules stay.
    closeBrowser: () => { passes = [] },
    listeners,
    api: {
      storage: { local: { get: async k => structuredClone({ [k]: store[k] }), set: async o => Object.assign(store, structuredClone(o)) } },
      declarativeNetRequest: {
        getDynamicRules: async () => rules,
        updateDynamicRules: async ({ removeRuleIds, addRules }) => {
          rules = rules.filter(r => !removeRuleIds.includes(r.id)).concat(addRules)
        },
        getSessionRules: async () => passes,
        updateSessionRules: async ({ removeRuleIds, addRules }) => {
          passes = passes.filter(r => !removeRuleIds.includes(r.id)).concat(addRules)
        }
      },
      alarms: { create: () => {}, onAlarm: { addListener: f => listeners.alarm.push(f) } },
      runtime: {
        getURL: p => 'moz-extension://x/' + p,
        sendNativeMessage: async () => { if (fake.reply instanceof Error) throw fake.reply; return fake.reply },
        onInstalled: { addListener: f => listeners.installed.push(f) },
        onStartup: { addListener: f => listeners.startup.push(f) },
        onMessage: { addListener: f => listeners.message.push(f) }
      },
      tabs: { remove: () => {} }
    }
  }
  return fake
}

export async function load (nativeReply) {
  const fake = fakeBrowser(nativeReply)
  globalThis.browser = fake.api
  await import('../livae-for-zen/background.js')
  await fake.listeners.installed[0]()
  const ask = message => new Promise(resolve => fake.listeners.message[0](message, {}, resolve))
  return { fake, ask }
}
