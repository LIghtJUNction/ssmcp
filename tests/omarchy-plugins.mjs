import assert from 'node:assert/strict'
import { mkdtempSync, readFileSync, writeFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { spawnSync } from 'node:child_process'
import { runInNewContext } from 'node:vm'

const source = readFileSync('packaging/omarchy/Backend.js', 'utf8').replace(/^\.pragma library\s*/, '')
const { plugin, pluginRows, config } = runInNewContext(source + '\n({ plugin, pluginRows, config })')
const arr = a => Array.from(a)
assert.deepEqual(arr(config('system', 'tree')), ['/usr/bin/pkexec', '/usr/bin/ssmcp', 'config', 'tree', '--system'])
assert.deepEqual(arr(plugin('system', 'inspect', 'p2mcp', true)), ['/usr/bin/pkexec', '/usr/bin/ssmcp', 'plugin', 'inspect', 'p2mcp', '--registry', '--json', '--system'])
assert.deepEqual(arr(plugin('system', 'install', 'p2mcp')), ['/usr/bin/pkexec', '/usr/bin/ssmcp', 'plugin', 'install', 'p2mcp', '--json', '--system'])
for (const bad of ['../p2mcp', 'p2mcp; id', '--yes', 'a-', '', 'a\n']) {
  assert.throws(() => plugin('user', 'enable', bad))
}
assert.throws(() => plugin('user', 'unknown'))
assert.deepEqual(arr(plugin('user', 'enable', 'p2mcp')).slice(-5), ['plugin', 'enable', 'p2mcp', '--yes', '--json'])
assert.deepEqual(arr(plugin('user', 'disable', 'p2mcp')).slice(-4), ['plugin','disable','p2mcp','--json'])
assert.equal(pluginRows([{id:'local', enabled:false, version:'1.0'}], [])[0].available, false)
assert.equal(pluginRows([{id:'p2mcp', enabled:true,version:'1.0'}],[{id:'p2mcp',version:'2.0'}])[0].registryVersion,'2.0')

// Exercise the same shell launcher + argument construction as the panel,
// with -F injected solely to isolate every mutation from actual publishers.
const dir = mkdtempSync(join(tmpdir(), 'ssmcp-omarchy-plugin-fixture-'))
const file = join(dir, 'config.toml')
writeFileSync(file, '', { mode:0o600 })
try {
  function run(action, id, registryOnly) {
    const args = arr(plugin('user', action, id, registryOnly))
    args.splice(4, 0, '-F', file)
    const proc = spawnSync(args[0], args.slice(1), {encoding:'utf8'})
    assert.equal(proc.status, 0, proc.stderr)
    return JSON.parse(proc.stdout)
  }
  assert.deepEqual(run('list').plugins, [])
  const registry = run('search').plugins
  assert(registry.some(item => item.id === 'p2mcp'))
  assert.match(run('inspect', 'p2mcp', true).config, /127\.0\.0\.1:7330/)
  run('install', 'p2mcp')
  assert.equal(run('list').plugins[0].enabled, false)
  assert.equal(run('inspect', 'p2mcp').id, 'p2mcp')
  run('enable', 'p2mcp')
  assert.equal(run('list').plugins[0].enabled, true)
  run('update', 'p2mcp')
  assert.equal(run('list').plugins[0].enabled, true)
  run('disable', 'p2mcp')
  assert.equal(run('list').plugins[0].enabled, false)
  run('remove', 'p2mcp')
  assert.deepEqual(run('list').plugins, [])
} finally { rmSync(dir, {recursive: true, force: true}) }
console.log('Omarchy plugin manager argument and real isolated CLI lifecycle passed')
