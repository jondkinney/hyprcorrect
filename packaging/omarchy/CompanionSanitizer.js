.pragma library

function cleanText(value, limit) {
  return String(value || "")
    .replace(/[\u0000-\u001f\u007f-\u009f\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/g, "")
    .substring(0, limit)
}

function cleanProvider(value) {
  var provider = cleanText(value, 24)
  return provider === "spellbook" || provider === "languagetool" || provider === "llm"
    ? provider
    : "spellbook"
}

function shortcutTokens(value) {
  // Match kanso's Preferences keycaps, bounding external text before work.
  return cleanText(String(value || "").substring(0, 96), 96).split("+")
    .map(function(token) { return token.trim().toUpperCase() })
    .filter(function(token) { return token !== "" })
}

function isSuperToken(token) {
  return ["SUPER", "META", "CMD", "COMMAND", "WIN", "WINDOWS", "MOD4"].indexOf(token) !== -1
}

function shortcutGlyph(token, omarchyAvailable) {
  if (isSuperToken(token)) return omarchyAvailable ? "\ue900" : "⌘"
  var glyphs = {
    "CTRL": "⌃", "CONTROL": "⌃", "SHIFT": "⇧",
    "ALT": "⌥", "OPTION": "⌥", "MOD1": "⌥",
    "RETURN": "↵", "ENTER": "↵", "TAB": "⇥", "ESC": "⎋", "ESCAPE": "⎋",
    "BACKSPACE": "⌫", "DELETE": "⌦", "DEL": "⌦", "SPACE": "␣",
    "UP": "↑", "DOWN": "↓", "LEFT": "←", "RIGHT": "→",
    "PRIOR": "PgUp", "PAGEUP": "PgUp", "NEXT": "PgDn", "PAGEDOWN": "PgDn",
    "PLUS": "+", "MINUS": "-", "EQUAL": "=", "UNDERSCORE": "_"
  }
  return Object.prototype.hasOwnProperty.call(glyphs, token) ? glyphs[token] : token
}

function parseSnapshot(rawLine) {
  var line = String(rawLine || "")
  if (line.length === 0 || line.length > 8192)
    return { ok: false, error: "Hyprcorrect returned an invalid status frame" }

  var status
  try {
    status = JSON.parse(line)
  } catch (error) {
    return { ok: false, error: "Hyprcorrect returned unreadable status" }
  }
  if (status === null || typeof status !== "object" || Array.isArray(status))
    return { ok: false, error: "Hyprcorrect returned an invalid status object" }
  if (Number(status.schema_version) !== 1)
    return { ok: false, error: "Update Hyprcorrect for this companion version" }

  var hotkeys = status.hotkeys !== null
      && typeof status.hotkeys === "object"
      && !Array.isArray(status.hotkeys)
    ? status.hotkeys
    : ({})
  return {
    ok: true,
    paused: status.paused === true,
    reviewStartsInVim: status.review_starts_in_vim === true,
    languagetoolEnabled: status.languagetool_enabled === true,
    llmConfigured: status.llm_configured === true,
    defaultProvider: cleanProvider(status.default_provider),
    smartProvider: cleanProvider(status.smart_provider),
    fixWord: cleanText(hotkeys.fix_word, 96),
    fixSentence: cleanText(hotkeys.fix_sentence, 96),
    review: cleanText(hotkeys.review, 96),
    reviewLlm: cleanText(hotkeys.review_llm, 96),
    error: cleanText(status.error, 180)
  }
}
