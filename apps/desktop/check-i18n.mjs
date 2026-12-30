import assert from 'node:assert/strict'
import { readFileSync, readdirSync } from 'node:fs'
import { createContext, runInContext, Script } from 'node:vm'

const read = path => readFileSync(new URL(path, import.meta.url), 'utf8')
const catalog = name => JSON.parse(read('../../locales/en-US/' + name + '.json'))
const desktop = catalog('desktop')
const native = catalog('native')
const agent = catalog('agent')
const han = /\p{Script=Han}/u

function checkMessage(messages, source, file) {
  if (han.test(source)) assert.ok(Object.hasOwn(messages, source), file + ' missing ' + source)
}

for (const name of ['desktop', 'native', 'cli', 'errors']) {
  for (const [source, translated] of Object.entries(catalog(name))) {
    const placeholders = text => text.match(/\{[^{}]*\}|%d/g) ?? []
    assert.deepEqual(placeholders(source), placeholders(translated), source)
    assert.equal(han.test(translated), false, source)
  }
}

for (const file of readdirSync(new URL('src/', import.meta.url)).filter(file => file.endsWith('.js'))) {
  const js = read('src/' + file)
  new Script(js, {filename: file})
  for (const [, key] of js.matchAll(/\btr\('([^']*)'/g)) checkMessage(desktop, key, file)
  for (const [, block] of js.matchAll(/(?:localizedLabels\(|(?:checkLabels|roleOptions|appearances|statusPrefixes)\s*=\s*)(\[[^\]]*\]|\{[^}]*\})/g)) {
    for (const [, key] of block.matchAll(/'([^']+)'/g)) checkMessage(desktop, key, file)
  }
}

const html = read('src/index.html')
for (const [, label, body] of html.matchAll(/(?:title|aria-label)="([^"]+)"|>([^<>]+)</g)) {
  checkMessage(desktop, label ?? body.trim(), 'index.html')
}

for (const [, key] of read('src-tauri/src/main.rs').matchAll(/\btr\("([^"]+)"\)/g)) {
  checkMessage(native, key, 'main.rs')
}
for (const [literal] of read('src-tauri/src/StatusPanel.swift').matchAll(/"[^"\n]*"/g)) {
  if (han.test(literal)) checkMessage(native, JSON.parse(literal), 'StatusPanel.swift')
}

const worker = read('../../crates/devflow-runner/src/worker.rs')
for (const [, raw, simple] of worker.matchAll(/\btext\(\s*(?:r#"(.*?)"#|"([^"]+)")/g)) {
  checkMessage(agent, raw ?? simple, 'worker.rs')
}
const handoff = read('../../crates/devflow-core/src/runs/session.rs')
const prompt = handoff.slice(handoff.indexOf('fn session_prompt('), handoff.indexOf('pub fn run_context('))
for (const [, key] of prompt.matchAll(/"([^"\n]+)"/g)) {
  if (!key.includes('{')) checkMessage(agent, key, 'session.rs')
}
const coordination = read('../../crates/devflow-runner/src/coordination.rs')
const protocol = coordination.match(/const PROTOCOL: &str = r#"([^]*?)"#;/)[1]
checkMessage(agent, protocol, 'coordination.rs')

// Exercise the actual preference and label code, including a user check
// whose name collides with an English translation.
const listeners = new Map()
const saved = new Map()
const context = createContext({
  window: {
    __DEVFLOW_EN__: desktop,
    addEventListener: (key, handler) => listeners.set(key, handler)
  },
  navigator: {language: 'zh-Hans'},
  document: {documentElement: {}, querySelectorAll: () => [], dispatchEvent() {}},
  localStorage: {getItem: key => saved.get(key), setItem: (key, value) => saved.set(key, value)},
  sessionStorage: {getItem() {}, removeItem() {}},
  Event,
  checkLabels: ['编译检查', '单元测试', '人工确认']
})
const evaluate = js => runInContext(js, context)
evaluate(read('src/i18n.js'))
evaluate("const labels = localizedLabels({review:'待验收'})")
assert.equal(evaluate('appLocale'), 'zh-CN')
context.navigator.language = 'en-GB'
listeners.get('languagechange')()
assert.equal(evaluate('labels.review'), desktop['待验收'])
assert.equal(evaluate("tr('{0} 项验收', 3)"), desktop['{0} 项验收'].replace('{0}', '3'))
assert.equal(evaluate("tr('Missing {0}', '原文 $&')"), 'Missing 原文 $&')
assert.equal(evaluate("checkName('待验收')"), '待验收')
assert.equal(evaluate("editableChecks(['Unit tests']).get('Unit tests')"), 'Unit tests')
assert.equal(evaluate("editableChecks(['单元测试']).get('Unit tests')"), '单元测试')
assert.equal(evaluate("editableChecks(['单元测试','Unit tests']).size"), 2)
assert.equal(evaluate("statusText('匹配到空闲监听器 开发')"), 'Available listener: 开发')
evaluate("setLanguage('zh-CN')")
assert.equal(saved.get('devflow.language'), 'zh-CN')
listeners.get('languagechange')()
assert.equal(evaluate('labels.review'), '待验收')
listeners.get('storage')({key:'devflow.language', newValue:'en-US'})
assert.equal(context.document.documentElement.lang, 'en-US')
assert.equal(evaluate("checkName('单元测试')"), 'Unit tests')
console.log('Passed desktop, native, CLI, diagnostic and agent language checks.')
