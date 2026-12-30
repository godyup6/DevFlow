'use strict'

// The Chinese source phrase is the message ID. Only call tr on application
// copy, never on a rendered subtree, user content, or a stored protocol value.
const languageKey = 'devflow.language'
const languageOptions = ['system', 'zh-CN', 'en-US']
const englishMessages = window.__DEVFLOW_EN__ || {}
const labelTables = []
let appLanguage = 'system'
let appLocale

function tr(source, ...values) {
  const message = appLocale === 'en-US' && Object.hasOwn(englishMessages, source)
    ? englishMessages[source] : source
  return values.length ? message.replace(/\{(\d+)\}/g, (_, i) => values[i]) : message
}

function localizedLabels(source) {
  const labels = Array.isArray(source) ? [] : {}
  const update = () => {
    for (const [key, value] of Object.entries(source)) labels[key] = tr(value)
  }
  labelTables.push(update)
  update()
  return labels
}

function checkName(name) {
  return checkLabels.includes(name) ? tr(name) : name
}

// Keep editable names tied to the original check, even when a custom name
// matches the translation of a built-in check. New text stays user-authored.
function editableChecks(checks) {
  const originals = new Map()
  for (const name of checks) {
    const label = checkName(name)
    originals.set(label !== name && checks.includes(label) ? name : label, name)
  }
  return originals
}

function statusText(message) {
  if (!message || appLocale !== 'en-US') return message
  // These are runner-generated prefixes. Paths, IDs and diagnostic details
  // after the prefix belong to the caller.
  for (const prefix of statusPrefixes) {
    if (message.startsWith(prefix)) return tr(prefix) + message.slice(prefix.length)
  }
  return tr(message)
}

const statusPrefixes = [
  'CLI 缺少参数 ', '匹配到空闲监听器 ', '独立 Agent 不可用，', '自定义规则 · ',
  '无法读取 Git 仓库', '无法读取', '本次使用独立缓存 · ', '环境检查未通过 · ',
  '权限协助未完成 · ', '正在启动 Codex CLI · '
]

function agentName(name) {
  return name === '本机开发者' ? tr(name) : name
}

// Capture only static index.html copy before the project and composer load.
const staticLabels = []
for (const el of document.querySelectorAll('title, main, main *')) {
  for (const attr of ['title', 'aria-label']) {
    const source = el.getAttribute(attr)
    if (source && Object.hasOwn(englishMessages, source)) {
      staticLabels.push(() => el.setAttribute(attr, tr(source)))
    }
  }
  for (const node of el.childNodes) {
    if (node.nodeType !== Node.TEXT_NODE) continue
    const source = node.data.trim()
    if (source && Object.hasOwn(englishMessages, source)) {
      staticLabels.push(() => { node.data = tr(source) })
    }
  }
}

function applyLanguage(preference) {
  appLanguage = languageOptions.includes(preference) ? preference : 'system'
  const system = /^zh\b/i.test(navigator.language) ? 'zh-CN' : 'en-US'
  appLocale = appLanguage === 'system' ? system : appLanguage
  document.documentElement.lang = appLocale
  for (const update of labelTables) update()
  for (const update of staticLabels) update()
  document.dispatchEvent(new Event('devflow-language'))
}

function setLanguage(preference) {
  if (!languageOptions.includes(preference)) return
  try {
    localStorage.setItem(languageKey, preference)
    sessionStorage.removeItem(languageKey)
  } catch {
    try { sessionStorage.setItem(languageKey, preference) } catch {}
  }
  applyLanguage(preference)
}

try {
  appLanguage = sessionStorage.getItem(languageKey) || localStorage.getItem(languageKey)
} catch {}
applyLanguage(appLanguage)
window.addEventListener('languagechange', () => {
  if (appLanguage === 'system') applyLanguage('system')
})
window.addEventListener('storage', event => {
  if (event.key === languageKey) applyLanguage(event.newValue)
})
