.pragma library

const guideMarker = "# SSMCP · MCP"
const harnessPresets = [
  ["Codex", "~/.codex/config.toml", "/codex"],
  ["Claude Code", "~/.claude.json", "/claude"],
  ["Pi", "~/.pi/agent/mcp.json", "/pi"],
  ["Pi MCP Adapter", "~/.pi/agent/mcp-adapter.json", "/pi-adapter"],
  ["Gemini CLI", "~/.gemini/settings.json", "/gemini"],
  ["Cursor", "~/.cursor/mcp.json", "/cursor"],
  ["Shared MCP", "~/.config/mcp/mcp.json", "/shared"]
]
const cliExamples = [
  ["/bin/!zrun", "!zrun"], ["/bin/!bash", "!bash"], ["/bin/!zsh", "!zsh"],
  ["/bin/!ssh", "!ssh"], ["/bin/!python3", "!python3"], ["/bin/!system-python", "!/usr/bin/python3"]
]

function hasGuide(text) {
  return text.includes(guideMarker)
}

function resourceGuide(strings) {
  return `${guideMarker}
# ${strings.t("exampleResourcesIntro")}
#
# ${strings.t("exampleEnvLocation")}
# ${strings.t("exampleEnvFormat")}
# MCP_WORKSPACE=/absolute/path/to/project
# MCP_PROJECT=demo
# MCP_TRACE=1
# NOTES_TOKEN=your-token
#
# ${strings.t("exampleResource")}
# [resources."/local/notes"]
# type = "streamable-http"
# url = "http://127.0.0.1:\${NOTES_PORT:-4100}/mcp"
# ${strings.t("exampleHttpOptions")}
# headers = { "X-Client" = "ssmcp" }
# env_http_headers = { "X-Project" = "MCP_PROJECT" }
# bearer_token_env_var = "NOTES_TOKEN"
# bearer_token_file = "./credentials/notes.token"
#
# ${strings.t("exampleStdio")}
# [resources."/local/tools"]
# type = "stdio"
# command = "python3"
# args = ["server.py"]
# cwd = "./tools"
# env = { WORKSPACE = "\${MCP_WORKSPACE}", MODE = "local" }
# env_vars = ["MCP_TRACE"]
# ${strings.t("exampleStdioEnv")}
#
# ${strings.t("exampleImportPresets")}
#
${harnessPresets.map(([name, path, prefix]) => `# ${name} → /mcp${prefix}/…
# [[imports]]
# path = "${path}"
# prefix = "${prefix}"
# mount = true`).join("\n#\n")}
#
# ${strings.t("exampleMount")}
# [mounts]
# "/notes" = "resource:/local/notes"
# "/tools" = "resource:/local/tools"
# "/codex-notes" = "resource:/codex/notes"
# "/search" = "resource:/claude/search"
#
# ${strings.t("exampleMeta")}
# "/empty" = "meta"
# ${strings.t("exampleCli")}
${cliExamples.map(([path, program]) => `# "${path}" = "${program}"`
  + (program === "!zrun" ? " # Execute shell commands efficiently." : "")).join("\n")}
# ${strings.t("exampleSkill")}
# "/skills/$skill_a" = "~/.agents/skills/skill_a"
# ${strings.t("exampleSkillCollection")}
# "/skills/$$skills_a/" = "~/.agents/skills"

# ${strings.t("exampleNative")}
# "/files/notes.txt" = "file:~/Documents/notes.txt"
# "/files/project" = "dir:~/Documents/project"
#
# ${strings.t("exampleHostMounts")}
# [hosts."alice@example.com".mounts]
# "/notes" = "resource:/codex/notes"
`
}

function example(strings, scope) {
  return `# ${strings.t("exampleTarget")}
# [background]
# target = "dev"

${resourceGuide(strings)}

# ${strings.t("exampleHost")}
# [hosts."alice@example.com"]
# alias = "dev"
# ${strings.t(scope === "system" ? "exampleSystemEnv" : "exampleUserEnv")}
# ${strings.t("examplePort")}
# server_port = 8443
# ${strings.t("exampleCa")}
# ca_file = "certs/receiver.pem"
`
}

const sections = [
  "[background]", "[[imports]]", "[resources.\"/local/example\"]", "[mounts]",
  "[hosts.\"alice@example.com\"]", "[hosts.\"alice@example.com\".mounts]"
]
const keys = {
  background: ['target = ', 'targets = []'],
  imports: ['path = ""', 'prefix = "/codex"', 'mount = true'],
  resources: ['type = "stdio"', 'type = "streamable-http"', 'type = "file"', 'type = "directory"',
    'path = ""', 'read_only = true', 'url = "http://127.0.0.1:4100/mcp"',
    'command = ""', 'args = []', 'cwd = "."', 'env = {}', 'env_vars = []',
    'headers = {}', 'http_headers = {}', 'env_http_headers = {}',
    'bearer_token_env_var = ""', 'bearer_token_file = ""'],
  hosts: ['alias = ""', 'publisher_name = ""', 'server_port = 443', 'ca_file = ""']
}

function matches(text, pattern) {
  const found = []
  let match
  while ((match = pattern.exec(text)) !== null) found.push(match)
  return found
}

function complete(text, cursor) {
  const start = cursor > 0 ? text.lastIndexOf("\n", cursor - 1) + 1 : 0
  const prefix = text.slice(start, cursor)
  const indent = prefix.match(/^\s*/)[0].length
  const before = text.slice(0, start)
  const table = matches(before, /^\s*\[\[?([\w-]+).*?\]\]?[ \t]*(?:#.*)?$/gm).pop()
  const section = table ? table[1] : ""
  const mounts = section === "mounts" || (section === "hosts" && /\.mounts\]/.test(table[0]))
  let values
  let from = start + indent
  let to = cursor
  let search = prefix.slice(indent)
  const assignment = /^(\s*[^=]+?\s*=\s*)("?[\w!~.:@/\[\]-]*)$/.exec(prefix)
  if (assignment && (mounts || (section === "background" && /^\s*target\s*=/.test(prefix)))) {
    from = start + assignment[1].length
    if (text[cursor] === '"' || text[cursor] === "'") to++
    search = assignment[2]
    if (mounts && /\/\$\$[^/"']*\/?["']?\s*=/.test(assignment[1])) {
      values = ['"~/.agents/skills"']
    } else if (mounts && /\/\$[^/"']*\/?["']?\s*=/.test(assignment[1])) {
      values = ['"~/.agents/skills/skill_a"']
    } else if (mounts) {
      values = matches(text, /^\s*\[resources\.("([^"\n]+)"|'([^'\n]+)')\]/gm)
        .map(match => JSON.stringify("resource:" + (match[2] || match[3])))
      values.push('"meta"', ...cliExamples.map(([_, program]) => JSON.stringify(program)))
    } else {
      values = matches(text, /^\s*\[hosts\.("([^"\n]+)"|'([^'\n]+)')\]/gm)
        .map(match => JSON.stringify(match[2] || match[3]))
      values.push(...matches(text, /^\s*alias\s*=\s*("([^"\n]+)"|'([^'\n]+)')/gm)
        .map(match => JSON.stringify(match[2] || match[3])))
    }
    if (search && !search.startsWith('"')) search = '"' + search
  } else if (search.startsWith("[") || !section) {
    values = sections.concat(['publisher_name = ""'])
  } else if (mounts) {
    values = ['"/example" = "resource:/local/example"',
      ...cliExamples.map(([path, program]) => `"${path}" = "${program}"`),
      '"/skills/$skill_a" = "~/.agents/skills/skill_a"',
      '"/skills/$$skills_a/" = "~/.agents/skills"']
  } else {
    values = keys[section] || []
  }

  // Avoid suggesting edits in the middle of a token or inside comments.
  if (text.slice(to).match(/^[^\s#]/)) return []
  return Array.from(new Set(values))
    .filter(value => value !== search && value.startsWith(search))
    .slice(0, 6)
    .map(value => ({ value, from, to }))
}

function escape(text) {
  return text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/ /g, "&nbsp;")
}

function lines(text) {
  let offset = 0
  return text.split("\n").map(line => {
    const entry = { line, offset }
    offset += line.length + 1
    return entry
  })
}

function highlight(line, colors) {
  const expression = /("(?:[^"\\]|\\.)*"|'[^']*'|#.*$|\b(?:true|false|[+-]?\d[\d_.]*)\b|[\[\]{}=])/g
  const table = /^\s*\[/.test(line)
  let result = ""
  let start = 0
  for (const match of matches(line, expression)) {
    const token = match[0]
    const color = token[0] === "#" ? colors.comment
      : token[0] === '"' || token[0] === "'" ? colors.string
      : token === "=" || /^[\[\]{}]$/.test(token) ? colors.section : colors.value
    result += escape(line.slice(start, match.index)) + '<font color="' + color + '">' + escape(token) + '</font>'
    start = match.index + token.length
  }
  result += escape(line.slice(start))
  return table ? '<font color="' + colors.section + '">' + result + '</font>' : result
}
