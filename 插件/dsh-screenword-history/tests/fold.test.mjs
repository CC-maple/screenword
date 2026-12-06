import test from 'node:test'
import assert from 'node:assert/strict'
import { foldStats } from '../index.js'

const usage = (input, output, cache) => ({
  inputTokens: input,
  outputTokens: output,
  cacheReadTokens: cache,
})

test('aggregates turns, steps, tokens and the last request context', () => {
  const events = [
    { type: 'turn/start', data: { turn: 1 } },
    { type: 'request/header', data: { header: { config: { provider: 'deepseek-account', model: 'deepseek-flash', reasoningEffort: 'high' } } } },
    { type: 'request/context', data: { provider: 'deepseek-account', model: 'deepseek-flash', contextWindow: 128000 } },
    { type: 'assistant/message', data: { turn: 1, step: 1, usage: usage(1000, 20, 800) } },
    { type: 'step/end', data: { turn: 1, step: 1 } },
    { type: 'assistant/message', data: { turn: 1, step: 2, usage: usage(1200, 22, 1000) } },
    { type: 'step/end', data: { turn: 1, step: 2 } },
    { type: 'step/end', data: { turn: 2, step: 1 } },
  ]

  const stats = foldStats(events)

  assert.equal(stats.turns, 2, '同一 turn 的多个 step 只算一轮')
  assert.equal(stats.steps, 3)
  assert.equal(stats.outputTokens, 42)
  assert.equal(stats.cacheReadTokens, 1800)
  assert.equal(stats.uncachedInputTokens, 2200)
  assert.equal(stats.cacheHitRate, 1800 / 4000)
  assert.equal(stats.lastInputTokens, 1200, '输入取最近一次请求，不累加')
  assert.equal(stats.contextWindow, 128000)
  assert.equal(stats.model, 'deepseek-flash')
  assert.equal(stats.provider, 'deepseek-account')
  assert.equal(stats.reasoningEffort, 'high')
  assert.ok(Number.isFinite(stats.cost) && stats.cost > 0, '已知模型应算出预估费用')
})

test('off-peak requests cost half of peak requests', () => {
  const event = time => ({
    type: 'assistant/message',
    time,
    data: { usage: { inputTokens: 1_000_000, outputTokens: 0, cacheReadTokens: 0 } },
  })
  const header = { type: 'request/header', data: { header: { config: { model: 'deepseek-flash' } } } }

  const peak = foldStats([header, event(Date.UTC(2026, 11, 1, 2, 0))]).cost
  const offPeak = foldStats([header, event(Date.UTC(2026, 11, 1, 12, 0))]).cost

  assert.ok(Number.isFinite(peak) && peak > 0)
  assert.ok(Math.abs(offPeak - peak * 0.5) < 1e-9, '谷时按 offPeakRatio 折算')
})

test('missing usage keeps totals at zero and last input null', () => {
  const stats = foldStats([{ type: 'step/end', data: { turn: 1 } }])

  assert.equal(stats.turns, 1)
  assert.equal(stats.steps, 1)
  assert.equal(stats.outputTokens, 0)
  assert.equal(stats.cacheReadTokens, 0)
  assert.equal(stats.lastInputTokens, null)
  assert.equal(stats.contextWindow, null)
  assert.equal(stats.model, null)
  assert.equal(stats.cacheHitRate, null)
  assert.equal(stats.cost, null, '没有用量就没有费用')
})

test('unpriced models report no cost but still count tokens', () => {
  const stats = foldStats([
    { type: 'request/header', data: { header: { config: { model: 'mystery-model' } } } },
    { type: 'assistant/message', data: { usage: usage(10, 5, 0) } },
  ])

  assert.equal(stats.cost, null)
  assert.equal(stats.outputTokens, 5)
})

test('empty and malformed logs do not throw', () => {
  assert.equal(foldStats([]).turns, 0)
  assert.equal(foldStats(undefined).steps, 0)
  assert.equal(foldStats([null, {}, { type: 'assistant/message' }]).lastInputTokens, null)
  assert.equal(foldStats([{ type: 'assistant/message', data: { usage: { outputTokens: 'nope' } } }]).outputTokens, 0)
})
