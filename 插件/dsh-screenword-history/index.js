import os from 'node:os'
import path from 'node:path'

/**
 * ScreenWord 查词会话的只读查看插件。
 *
 * Host 侧提供两个来源：
 * - 模型工具 screenword_sessions / screenword_history；
 * - 侧栏面板用的 /api/screenword-history/* 精确 Fetch 路由。
 *
 * 两者都只走 ctx.sessionQuery 的冷读接口（listSessions / readSession），
 * 不会激活会话、不会拿写句柄，因此不会挡住 ScreenWord 自己的 ACP 进程写入。
 */

export const name = 'screenword-history'

export const inject = ['tools', 'sessionQuery', 'connection']

const DEFAULT_LIST_LIMIT = 20
const DEFAULT_HISTORY_LIMIT = 60

const JSON_HEADERS = { 'cache-control': 'no-store', 'content-type': 'application/json; charset=utf-8' }

const TEXT_OUTPUT = {
  schema: { type: 'string' },
  render(_args, value) {
    return [{ type: 'text', text: typeof value === 'string' ? value : JSON.stringify(value, null, 2) }]
  },
}

function trimCwd(value) {
  return typeof value === 'string' ? value.trim().replace(/[\\/]+$/, '') : ''
}

/** ScreenWord 的默认数据目录，也就是它 ACP 会话的工作目录。 */
function defaultCwd() {
  const localAppData = process.env.LOCALAPPDATA || path.join(os.homedir(), 'AppData', 'Local')
  return path.join(localAppData, 'Programs', 'ScreenWord', 'data')
}

/** 展开配置里的路径：尾部斜杠、%VAR% 环境变量和开头的 ~/ 或 ~\。 */
function expandCwd(value) {
  const trimmed = trimCwd(value)
  if (trimmed === '') return ''
  const expanded = trimmed.replace(/%([^%]+)%/g, (match, name) => {
    const replacement = process.env[name]
    return replacement === undefined ? match : replacement
  })
  if (expanded.startsWith('~/') || expanded.startsWith('~\\')) {
    return path.join(os.homedir(), expanded.slice(2))
  }
  return expanded
}

function samePath(left, right) {
  return left.toLowerCase() === right.toLowerCase()
}

function textOf(content) {
  if (typeof content === 'string') return content.trim()
  if (!Array.isArray(content)) return ''
  return content
    .filter(block => block && block.type === 'text' && typeof block.text === 'string')
    .map(block => block.text)
    .join('\n')
    .trim()
}

function messageOf(event) {
  if (!event || typeof event !== 'object') return undefined
  const data = event.data ?? {}
  if (event.type === 'user/message') return { role: 'user', content: data.content }
  if (event.type === 'assistant/message') return { role: 'assistant', content: data.message?.content }
  return undefined
}

function formatTime(milliseconds) {
  if (!Number.isFinite(milliseconds)) return '未知时间'
  const date = new Date(milliseconds)
  const pad = value => String(value).padStart(2, '0')
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} `
    + `${pad(date.getHours())}:${pad(date.getMinutes())}`
}

function positiveInteger(value, fallback) {
  return Number.isInteger(value) && value > 0 ? value : fallback
}

function describe(error) {
  return error instanceof Error ? error.message : String(error)
}

function createReader(ctx, cwd, billing) {
  const sessionsIn = async () => {
    const records = await ctx.sessionQuery.listSessions()
    return records
      .filter(record => {
        const recordCwd = trimCwd(record?.header?.cwd)
        return recordCwd.length > 0 && samePath(recordCwd, cwd)
      })
      .sort((left, right) => (right?.header?.createdAt ?? 0) - (left?.header?.createdAt ?? 0))
  }

  const transcriptOf = async sessionId => {
    const snapshot = await ctx.sessionQuery.readSession(sessionId)
    const messages = []
    for (const event of snapshot.events ?? []) {
      const message = messageOf(event)
      if (!message) continue
      const text = textOf(message.content)
      if (text.length === 0) continue
      messages.push({ role: message.role, text, time: Number.isFinite(event.time) ? event.time : null })
    }
    const header = snapshot.session ?? {}
    return {
      id: sessionId,
      cwd: header.cwd ?? cwd,
      createdAt: Number.isFinite(header.createdAt) ? header.createdAt : null,
      total: messages.length,
      stats: foldStats(snapshot.events ?? [], billing),
      messages,
    }
  }

  return { sessionsIn, transcriptOf }
}

function serializedSessions(records) {
  return records.map(record => ({
    id: record.header?.id ?? '',
    createdAt: Number.isFinite(record.header?.createdAt) ? record.header.createdAt : null,
    live: record.live === true,
  }))
}

function tokenTotal(value) {
  return Number.isFinite(value) && value > 0 ? value : 0
}

/** 计费默认值：DeepSeek 官方价目（USD / 百万 token，峰值价），别名与峰谷时段同官方。 */
const DEFAULT_BILLING = {
  currency: 'CNY',
  usdToCny: 7.2,
  offPeakRatio: 0.5,
  prices: { 'deepseek-flash': [0.150065, 0.003001, 0.600262] },
  aliases: {
    'deepseek-v4.1-flash': 'deepseek-flash',
    'deepseek-v4-flash': 'deepseek-flash',
    'deepseek-chat': 'deepseek-flash',
    'deepseek-reasoner': 'deepseek-flash',
  },
  schedule: {
    peakDays: [1, 2, 3, 4, 5],
    peakWindows: [{ start: '01:00', end: '04:00' }, { start: '06:00', end: '10:00' }],
  },
}

function normalizeBilling(input) {
  const source = input && typeof input === 'object' ? input : {}
  return {
    currency: typeof source.currency === 'string' ? source.currency : DEFAULT_BILLING.currency,
    usdToCny: Number.isFinite(source.usdToCny) && source.usdToCny > 0 ? source.usdToCny : DEFAULT_BILLING.usdToCny,
    offPeakRatio: Number.isFinite(source.offPeakRatio) && source.offPeakRatio > 0 && source.offPeakRatio <= 1
      ? source.offPeakRatio
      : DEFAULT_BILLING.offPeakRatio,
    prices: source.prices && typeof source.prices === 'object' ? source.prices : DEFAULT_BILLING.prices,
    aliases: source.aliases && typeof source.aliases === 'object' ? source.aliases : DEFAULT_BILLING.aliases,
    schedule: source.schedule && typeof source.schedule === 'object' ? source.schedule : DEFAULT_BILLING.schedule,
  }
}

function minutesOf(text) {
  const match = /^(\d{1,2}):(\d{2})$/.exec(String(text ?? ''))
  return match === null ? NaN : Number(match[1]) * 60 + Number(match[2])
}

/** 按请求时刻判断是否处于 DeepSeek 的峰值时段（UTC 工作日两个窗口）。 */
function isPeakAt(milliseconds, schedule) {
  if (!Number.isFinite(milliseconds)) return true
  const date = new Date(milliseconds)
  const weekday = date.getUTCDay()
  const days = Array.isArray(schedule.peakDays) ? schedule.peakDays : DEFAULT_BILLING.schedule.peakDays
  if (!days.includes(weekday)) return false
  const minutes = date.getUTCHours() * 60 + date.getUTCMinutes()
  const windows = Array.isArray(schedule.peakWindows) ? schedule.peakWindows : DEFAULT_BILLING.schedule.peakWindows
  return windows.some(window => {
    const start = minutesOf(window.start)
    const end = minutesOf(window.end)
    return Number.isFinite(start) && Number.isFinite(end) && minutes >= start && minutes < end
  })
}

function priceFor(model, billing) {
  if (typeof model !== 'string' || model === '') return null
  const key = model.trim().toLowerCase()
  const canonical = typeof billing.aliases[key] === 'string' ? billing.aliases[key] : key
  const entry = billing.prices[canonical]
  if (!Array.isArray(entry) || entry.length < 3) return null
  const [miss, hit, output] = entry.map(value => (Number.isFinite(value) && value > 0 ? value : 0))
  return { miss, hit, output }
}

/**
 * 汇总一个会话日志的对话统计，只依赖事件本身，不依赖 projection 注册表。
 * turn 口径与 dsh-session-stats 一致：有闭合 step 的 turn 才算一轮。
 * 费用按每条回复自己的时间戳判断峰谷，逐条累加。
 * @param {readonly any[]} events - sessionQuery.readSession 返回的原始事件。
 * @param {object} [billing] - 计费配置，缺省使用 DeepSeek 官方价目。
 */
export function foldStats(events, billing = DEFAULT_BILLING) {
  const config = normalizeBilling(billing)
  const turns = new Set()
  let steps = 0
  let outputTokens = 0
  let reasoningTokens = 0
  let cacheReadTokens = 0
  let uncachedInputTokens = 0
  let cost = 0
  let priced = false
  let lastUsage = null
  let contextWindow = null
  let provider = null
  let model = null
  let reasoningEffort = null

  for (const event of events ?? []) {
    if (!event || typeof event !== 'object') continue
    const data = event.data ?? {}
    switch (event.type) {
      case 'step/end': {
        steps += 1
        if (Number.isFinite(data.turn)) turns.add(data.turn)
        break
      }
      case 'assistant/message': {
        const usage = data.usage
        if (!usage || typeof usage !== 'object') break
        const input = tokenTotal(usage.inputTokens)
        const cacheRead = tokenTotal(usage.cacheReadTokens)
        const cacheWrite = tokenTotal(usage.cacheWriteTokens)
        const output = tokenTotal(usage.outputTokens)
        lastUsage = usage
        outputTokens += output
        reasoningTokens += tokenTotal(usage.reasoningTokens)
        cacheReadTokens += cacheRead
        uncachedInputTokens += input
        const price = priceFor(model, config)
        if (price !== null) {
          const peak = isPeakAt(event.time, config.schedule)
          const ratio = peak ? 1 : config.offPeakRatio
          cost += ((input * price.miss) + (cacheRead * price.hit) + (cacheWrite * price.miss) + (output * price.output))
            * ratio / 1_000_000
          priced = true
        }
        break
      }
      case 'request/context': {
        if (typeof data.provider === 'string') provider = data.provider
        if (typeof data.model === 'string') model = data.model
        if (Number.isFinite(data.contextWindow) && data.contextWindow > 0) contextWindow = data.contextWindow
        break
      }
      case 'request/header': {
        const config2 = data.header?.config
        if (!config2 || typeof config2 !== 'object') break
        if (typeof config2.provider === 'string') provider = config2.provider
        if (typeof config2.model === 'string') model = config2.model
        if (typeof config2.reasoningEffort === 'string') reasoningEffort = config2.reasoningEffort
        break
      }
      default:
        break
    }
  }

  const billedInput = uncachedInputTokens + cacheReadTokens
  return {
    turns: turns.size,
    steps,
    outputTokens,
    reasoningTokens,
    cacheReadTokens,
    uncachedInputTokens,
    cacheHitRate: billedInput > 0 ? cacheReadTokens / billedInput : null,
    cost: priced ? cost * (config.currency === 'CNY' ? config.usdToCny : 1) : null,
    currency: config.currency,
    lastInputTokens: lastUsage && Number.isFinite(lastUsage.inputTokens) ? lastUsage.inputTokens : null,
    contextWindow,
    provider,
    model,
    reasoningEffort,
  }
}

export function apply(ctx, config = {}) {
  const cwd = expandCwd(config.cwd) || expandCwd(process.env.SCREENWORD_DATA_DIR) || defaultCwd()
  const listLimit = positiveInteger(config.listLimit, DEFAULT_LIST_LIMIT)
  const historyLimit = positiveInteger(config.historyLimit, DEFAULT_HISTORY_LIMIT)
  const billing = normalizeBilling(config.billing)
  const reader = createReader(ctx, cwd, billing)

  ctx.tools.register({
    name: 'screenword_sessions',
    description: 'List the DSH sessions owned by ScreenWord (read-only cold read; takes no write handle, locks nothing).',
    parameters: {
      type: 'object',
      properties: {
        limit: { type: 'integer', description: 'Maximum sessions to return. Defaults to 20.' },
      },
      additionalProperties: false,
    },
    output: TEXT_OUTPUT,
    isConcurrencySafe: () => true,
    execute: async args => {
      const limit = positiveInteger(args?.limit, listLimit)
      try {
        const records = await reader.sessionsIn()
        if (records.length === 0) {
          return `ScreenWord 数据目录 ${cwd} 下还没有 DSH 会话。`
        }
        const rows = records.slice(0, limit).map((record, index) => {
          const header = record.header ?? {}
          const state = record.live ? 'live' : 'cold'
          return `${index + 1}. ${header.id}  ${formatTime(header.createdAt)}  ${state}`
        })
        return [
          `ScreenWord 会话（工作目录 ${cwd}，共 ${records.length} 个）：`,
          ...rows,
          '',
          '用 screenword_history 读取某个会话的对话内容；省略 session 参数则读最新一个。',
        ].join('\n')
      } catch (error) {
        return `读取 ScreenWord 会话列表失败：${describe(error)}`
      }
    },
  })

  ctx.tools.register({
    name: 'screenword_history',
    description: 'Read a ScreenWord DSH session transcript (read-only cold read; takes no write handle, locks nothing).',
    parameters: {
      type: 'object',
      properties: {
        session: { type: 'string', description: 'Session id. Omit to read the newest ScreenWord session.' },
        limit: { type: 'integer', description: 'Maximum messages to return, keeping the newest. Defaults to 60.' },
        full: { type: 'boolean', description: 'Return every message instead of only the newest ones.' },
      },
      additionalProperties: false,
    },
    output: TEXT_OUTPUT,
    isConcurrencySafe: () => true,
    execute: async args => {
      try {
        const requested = typeof args?.session === 'string' ? args.session.trim() : ''
        const records = await reader.sessionsIn()
        if (records.length === 0) {
          return `ScreenWord 数据目录 ${cwd} 下还没有 DSH 会话。`
        }
        const sessionId = requested || records[0].header.id
        if (requested && !records.some(record => record.header.id === requested)) {
          return `会话 ${requested} 不在 ScreenWord 目录 ${cwd} 下；用 screenword_sessions 查看可用会话。`
        }
        const limit = args?.full === true ? 0 : positiveInteger(args?.limit, historyLimit)
        const snapshot = await reader.transcriptOf(sessionId)
        const shown = limit > 0 ? snapshot.messages.slice(-limit) : snapshot.messages
        const body = shown.map(message => `${message.role === 'user' ? '用户' : '助手'}：${message.text}`).join('\n\n')
        return [
          `ScreenWord 会话 ${sessionId}`,
          `工作目录：${snapshot.cwd}`,
          `创建时间：${formatTime(snapshot.createdAt)}`,
          `文字消息：${snapshot.total} 条（显示最新 ${shown.length} 条）`,
          '',
          body || '（这个会话还没有可读的文字消息）',
          '',
          '只读快照：ScreenWord 正在写入的回合可能尚未落盘。',
        ].join('\n')
      } catch (error) {
        return `读取 ScreenWord 会话失败：${describe(error)}`
      }
    },
  })

  const failure = error => Response.json({ error: describe(error) }, { status: 500, headers: JSON_HEADERS })

  ctx.effect(() => ctx.connection.fetch.register({
    path: '/api/screenword-history/sessions',
    methods: ['GET'],
    requestBody: 'buffered',
    fetch: async () => {
      try {
        const records = await reader.sessionsIn()
        return Response.json({ cwd, sessions: serializedSessions(records) }, { headers: JSON_HEADERS })
      } catch (error) {
        return failure(error)
      }
    },
  }))

  ctx.effect(() => ctx.connection.fetch.register({
    path: '/api/screenword-history/transcript',
    methods: ['GET'],
    requestBody: 'buffered',
    fetch: async request => {
      try {
        const url = new URL(request.url)
        const requested = (url.searchParams.get('session') ?? '').trim()
        const records = await reader.sessionsIn()
        const sessionId = requested || records[0]?.header?.id
        if (!sessionId) return Response.json({ error: '还没有 ScreenWord 会话。' }, { status: 404, headers: JSON_HEADERS })
        if (requested && !records.some(record => record.header.id === requested)) {
          return Response.json({ error: '会话不在 ScreenWord 目录下。' }, { status: 404, headers: JSON_HEADERS })
        }
        return Response.json(await reader.transcriptOf(sessionId), { headers: JSON_HEADERS })
      } catch (error) {
        return failure(error)
      }
    },
  }))
}
