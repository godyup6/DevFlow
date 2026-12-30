import { execFileSync } from 'node:child_process'
import { readFileSync, realpathSync } from 'node:fs'
import { homedir } from 'node:os'
import { fileURLToPath } from 'node:url'

const root = realpathSync(fileURLToPath(new URL('../../', import.meta.url)))
const desktop = fileURLToPath(new URL('./', import.meta.url))
const cli = fileURLToPath(new URL('../../node_modules/@tauri-apps/cli/tauri.js', import.meta.url))
const bundle = { darwin: 'app', linux: 'deb', win32: 'nsis' }[process.platform]
if (!bundle) throw Error('当前系统尚未配置桌面安装包')

const config = JSON.parse(readFileSync(new URL('src-tauri/release.json', import.meta.url), 'utf8'))
if (process.platform === 'win32') {
  const resources = config.bundle.resources
  delete resources['../../../target/release/devflow']
  resources['../../../target/release/devflow.exe'] = 'devflow.exe'
}

// Keep absolute source paths out of Rust diagnostics embedded in both release binaries.
// Cargo's encoded form preserves spaces in the workspace and home directory names.
const flags = process.env.CARGO_ENCODED_RUSTFLAGS?.split('\x1f')
  ?? process.env.RUSTFLAGS?.split(/\s+/) ?? []
flags.push(`--remap-path-prefix=${homedir()}=~`)
if (process.env.CARGO_HOME) flags.push(`--remap-path-prefix=${process.env.CARGO_HOME}=cargo`)
flags.push(`--remap-path-prefix=${root}=.`)
const env = { ...process.env, CARGO_ENCODED_RUSTFLAGS: flags.filter(Boolean).join('\x1f') }

execFileSync('cargo', ['build', '--locked', '--release', '-p', 'devflow-cli'],
  { cwd: root, env, stdio: 'inherit' })
execFileSync(process.execPath, [cli, 'build', '--bundles', bundle, '--config', JSON.stringify(config)],
  { cwd: desktop, env, stdio: 'inherit' })
if (process.platform === 'darwin') {
  execFileSync('ditto', ['target/release/bundle/macos/DevFlow.app', 'DevFlow Desktop.app'],
    { cwd: root, stdio: 'inherit' })
}
