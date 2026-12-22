import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { runInNewContext } from 'node:vm'

const file = process.argv[2] ?? 'packaging/omarchy/ConfigSyntax.js'
const source = readFileSync(file, 'utf8').replace(/^\.pragma library\s*/, '')
const complete = runInNewContext(source + '\ncomplete')
for (const section of ['[mounts]', '[hosts."alice@host".mounts]']) {
  function suggestions(prefix) {
    const input = section + '\n' + prefix
    return Array.from(complete(input, input.length), item => item.value)
  }
  assert(suggestions('"/project').includes('"/project/skills/" = "~/.agents/skills"'))
  assert(suggestions('"/project/skills/" = ').includes('"~/.agents/skills"'))
  assert(!suggestions('').some(item => item.includes('$')))
}
