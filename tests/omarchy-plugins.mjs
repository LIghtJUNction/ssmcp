import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { runInNewContext } from 'node:vm'

const source = readFileSync('packaging/omarchy/Backend.js', 'utf8').replace(/^\.pragma library\s*/, '')
const { backend, config } = runInNewContext(source + '\n({ backend, config })')
const arr = a => Array.from(a)

const userBackend = arr(backend('user', ['status', '--json']))
assert.equal(userBackend[0], 'sh')
assert.equal(userBackend[1], '-c')
assert.match(userBackend[2], /systemctl --user show -p ExecStart --value ssmcp\.service/)
assert.equal(userBackend[3], 'ssmcp-omarchy')
assert.deepEqual(userBackend.slice(4), ['status', '--json'])

const systemBackend = arr(backend('system', ['config', '--json', 'show']))
assert.match(systemBackend[2], /systemctl --system show -p ExecStart --value ssmcp\.service/)
assert.deepEqual(systemBackend.slice(4), ['config', '--json', 'show'])

const userCfg = arr(config('user', 'show'))
assert.deepEqual(userCfg.slice(4), ['config', '--json', 'show'])

const systemCfg = arr(config('system', 'tree'))
assert.deepEqual(systemCfg.slice(4), ['config', '--json', 'tree', '--system'])

console.log('Omarchy backend and config argument tests passed')
