function append(rows, line) {
  let record
  try {
    record = JSON.parse(line)
  } catch (_) {
    return rows
  }
  const message = record.MESSAGE
  if (typeof message !== "string" || !message.length) return rows
  const time = Number(record.__REALTIME_TIMESTAMP) / 1000 || Date.now()
  const source = record.SYSLOG_IDENTIFIER || record._COMM || ""
  const priority = record.PRIORITY || ""
  const key = JSON.stringify([source, priority, message])
  const next = rows.slice()
  let count = 1
  for (let i = next.length - 1; i >= 0; i--) {
    if (time - next[i].time > 60000) break
    if (next[i].key !== key) continue
    count += next[i].count
    next.splice(i, 1)
    break
  }
  next.push({key, time, source, message: message.slice(0, 8192), count})
  return next.slice(-300)
}
