# Livae for Zen

A pause before X/Twitter, Reddit, YouTube and Instagram: a short wait with a quote, then a 15-minute pass. With Livae installed it reads its sites, waits and quotes from Livae (native messaging); without it, `config.js` and `quotes.json` apply.

X and Reddit start at 20 seconds and add five seconds per pass that day. YouTube and Instagram remain at five seconds. A pass lasts 15 minutes; a site with its own `pass_minutes` keeps that length instead. Several tabs of one site that wait at once pay for one pass.

To change the sites and waits, or to gate another site:

- With Livae: in its `settings.toml`, `[gate]` has `pass_minutes` and each `[[gate.sites]]` has `id`, `label`, `domains`, `seconds` and `step`. `sites = []` under `[gate]` means no gates. The add-on asks when the browser starts and every hour. While the file has an error it keeps what it had.
- Without Livae: in `config.js`.

A local build can change single sites on top of Livae's settings or `config.js` with `sites.json` next to `livae.js` (git ignores it): `{ "sites": { "youtube": { "seconds": 5, "step": 5, "pass_minutes": 30 } } }`. Only `seconds`, `step` and `pass_minutes` are read, as whole numbers.

The gate automatically continues when the wait ends. “Not now” or Escape leaves. Reduced-motion settings are respected.

For Zen Browser, install the packaged XPI through **Add-ons → Install Add-on From File**. The extension is unsigned and requires a browser configuration that permits this custom extension. Its ID is `livae-for-zen@livae`. Firefox and Zen keep add-ons out of private windows, so nothing is gated there until you allow **Run in Private Windows** for it.

For Chromium development, load this directory unpacked through the browser's extension developer mode.

To package after an edit, create a ZIP of this directory's contents with `manifest.json` at its root and give it an `.xpi` extension. Increment the manifest version for an update.

## Hard blocks (1.6.0)

A block has no wait and no way through, and it works on any domain because it cancels the page instead of
redirecting it. The public build has none. For a local build, add `blocks.json` next to `blocks.js` (git
ignores it): `{ "blocks": [ { "id": "news", "label": "News", "domains": ["example.com"] } ] }`. An entry with
`"paths": ["/some/path"]` blocks only that part of the site; on X the path is also watched while the page
changes without a reload.
