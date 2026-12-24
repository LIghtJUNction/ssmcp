import assert from 'node:assert/strict'
import { mkdtempSync, readFileSync, writeFileSync, rmSync, mkdirSync, symlinkSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { spawnSync } from 'node:child_process'
import { runInNewContext } from 'node:vm'

const source = readFileSync('packaging/omarchy/Backend.js', 'utf8').replace(/^\.pragma library\s*/, '')
const { plugin, pluginRows, config, runtimeAvailability, reviewedManifest, pluginConfiguration } = runInNewContext(source + '\n({ plugin, pluginRows, config, runtimeAvailability, reviewedManifest, pluginConfiguration })')
const arr = a => Array.from(a)
assert.deepEqual(arr(config('system', 'tree')), ['/usr/bin/pkexec', '/usr/bin/ssmcp', 'config', 'tree', '--system'])
assert.deepEqual(arr(plugin('system', 'runtimes')), ['/usr/bin/ssmcp', 'plugin', 'runtimes', '--json', '--system'])
assert.deepEqual(arr(plugin('user', 'runtimes')).slice(-3), ['plugin','runtimes','--json'])
assert.equal(runtimeAvailability({supported:false,platform:'linux',runtimes:[]}).count,0)
assert.throws(() => runtimeAvailability({supported:true,platform:'<img src=x>',runtimes:[]}))
assert.throws(() => pluginRows([], [{id:'p2mcp',version:'<img src=x>'}]))
assert.throws(() => pluginRows([], [{id:'p2mcp',version:'1'},{id:'p2mcp',version:'1'}]))
assert.throws(() => reviewedManifest({manifest:{...{schema_version:1,id:'p2mcp',version:'1',name:'x',description:'x',homepage:'https://example.test',config:'x'}},fingerprint:'bad'},'p2mcp'))
assert.deepEqual(arr(plugin('system', 'inspect', 'p2mcp', true)), ['/usr/bin/pkexec', '/usr/bin/ssmcp', 'plugin', 'inspect', 'p2mcp', '--registry', '--fingerprint', '--json', '--system'])
const manifest = {schema_version:1,id:'p2mcp',config:'config',fingerprint:'a'.repeat(64)}
assert.deepEqual(arr(plugin('system', 'install', 'p2mcp', false, manifest)),
  ['/usr/bin/pkexec', '/usr/bin/ssmcp', 'plugin', 'install-reviewed', 'p2mcp', manifest.fingerprint, '--json', '--system'])
assert.throws(() => plugin('user','install','p2mcp'))
assert.deepEqual(arr(plugin('user','inspect','p2mcp','update')).slice(-6), ['plugin','inspect','p2mcp','--update','--fingerprint','--json'])
for (const bad of ['../p2mcp', 'p2mcp; id', '--yes', 'a-', '', 'a\n']) {
  assert.throws(() => plugin('user', 'enable', bad))
}
assert.throws(() => plugin('user', 'unknown'))
assert.deepEqual(arr(plugin('user', 'enable', 'p2mcp', false, manifest)).slice(-6),
  ['plugin', 'enable-exact', 'p2mcp', manifest.fingerprint, '--yes', '--json'])
assert.throws(() => plugin('user','configure','p2mcp',false,{key:'port;id',old:7330,value:7399}))
assert.deepEqual(arr(plugin('user','configure','p2mcp',false,{key:'port',old:7330,value:7399})).slice(-7),
 ['plugin','configure','p2mcp','port','7330','7399','--json'])
assert.deepEqual(arr(plugin('user', 'disable', 'p2mcp')).slice(-4), ['plugin','disable','p2mcp','--json'])
assert.equal(pluginRows([{id:'local', enabled:false, version:'1.0'}], [])[0].available, false)
assert.equal(pluginRows([{id:'p2mcp', enabled:true,version:'1.0'}],[{id:'p2mcp',version:'2.0'}])[0].registryVersion,'2.0')

// Exercise the same shell launcher + argument construction as the panel,
// with -F injected solely to isolate every mutation from actual publishers.
const dir = mkdtempSync(join(tmpdir(), 'ssmcp-omarchy-plugin-fixture-'))
const file = join(dir, 'config.toml')
const env = {...process.env, HOME:dir}
if (process.argv[2]) {
  mkdirSync(join(dir, '.local/bin'), {recursive:true})
  symlinkSync(process.argv[2], join(dir, '.local/bin/ssmcp'))
}
writeFileSync(file, '', { mode:0o600 })
try {
  function run(action, id, preview, reviewed) {
    const args = arr(plugin('user', action, id, preview, reviewed))
    args.splice(4, 0, '-F', file)
    const proc = spawnSync(args[0], args.slice(1), {encoding:'utf8',env})
    assert.equal(proc.status, 0, proc.stderr)
    const result = JSON.parse(proc.stdout)
    return action === "inspect" ? {...result.manifest, fingerprint: result.fingerprint} : result
  }
  assert.deepEqual(run('list').plugins, [])
  const runtime = runtimeAvailability(run('runtimes'))
  assert.equal(runtime.supported, false)
  assert.equal(runtime.platform, 'linux')
  const registry = run('search').plugins
  assert(registry.some(item => item.id === 'p2mcp'))
  assert.match(run('inspect', 'p2mcp', true).config, /127\.0\.0\.1:7330/)
  const initial = run('inspect','p2mcp',true)
  run('install', 'p2mcp', false, initial)
  assert.equal(run('list').plugins[0].enabled, false)
  assert.equal(run('inspect', 'p2mcp').id, 'p2mcp')
  const settings = run('config','p2mcp')
  assert.equal(settings.fields[0].value,7330)
  run('configure','p2mcp',false,{key:'port',old:7330,value:7399})
  const fragment = join(dir,'config.d','plugin-p2mcp.toml.disabled')
  const beforeFailed = readFileSync(fragment)
  function rejected(action, reviewed) {
    const args = arr(plugin('user',action,'p2mcp',false,reviewed))
    args.splice(4,0,'-F',file)
    const proc = spawnSync(args[0],args.slice(1),{encoding:'utf8',env})
    assert.notEqual(proc.status,0)
    assert.deepEqual(readFileSync(fragment),beforeFailed)
    assert.equal(run('list').plugins[0].enabled,false)
  }
  rejected('configure',{key:'port',old:7330,value:7400})
  rejected('enable',initial)
  assert.equal(pluginConfiguration(run('config','p2mcp'),'p2mcp').fields[0].value,7399)
  const custom = run('inspect','p2mcp')
  assert.match(custom.config,/127\.0\.0\.1:7399/)
  run('enable', 'p2mcp',false,custom)
  assert.equal(run('list').plugins[0].enabled, true)
  const planned = run('inspect','p2mcp','update')
  run('update', 'p2mcp',false,planned)
  assert.equal(run('config','p2mcp').fields[0].value,7399)
  assert.equal(run('list').plugins[0].enabled, true)
  run('disable', 'p2mcp')
  assert.equal(run('list').plugins[0].enabled, false)
  run('remove', 'p2mcp')
  assert.deepEqual(run('list').plugins, [])
} finally { rmSync(dir, {recursive: true, force: true}) }
console.log('Omarchy plugin manager argument and real isolated CLI lifecycle passed')
