<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { failureHint } from '../fetch-hint'

/**
 * 产业 AI 雷达页(V03-LIVE-P2)。
 *
 * 只读渲染 `/smart-money/v03_ai_radar.json`(由本机 WSL 4B 大模型语义提取 + 六维风控引擎
 * 每日 08:45 / 20:05 封存后只读同步至 nginx 静态目录),前端不做任何策略重算。
 */

type InstCode = 'FG' | 'JM' | 'LH' | 'SA' | 'JD'
const INSTRUMENTS: InstCode[] = ['FG', 'JM', 'LH', 'SA', 'JD']
const INST_LABELS: Record<InstCode, string> = {
  FG: '玻璃 FG',
  JM: '焦煤 JM',
  LH: '生猪 LH',
  SA: '纯碱 SA',
  JD: '鸡蛋 JD'
}

interface StrategySignalItem {
  action: string
  side: number
  score: number
  n_items?: number
  n_fresh_clusters?: number
  locked_contract: string
  raw_top_contract?: string
  roll_protected?: boolean
  stop_pct_close_only: number
  pos60: number
  fund_bull_pct: number
  inv_surprise_z: number
  exit_alert?: string | null
  horizon_trading_days?: number
}

interface LabeledNewsItem {
  id: string
  source: string
  ref_id?: string
  published_at_bjt: string
  inst: InstCode
  title: string
  text: string
  f: number
  e: number
  c: number
  t: number
}

interface ProbabilityRow {
  p_prior: number
  p_post_entry: number
  p_post_current: number
  qkelly_ref_weight: number
  n_history: number
  smooth_exit_advisory: boolean
  posterior_trace: { date: string; p_post_t: number }[]
}

interface RiskRow {
  c1_scale: number
  c1_weight_on_m1: number
  c1_weight_on_m3: number
}

interface OpenPositionItem {
  bayes_probability?: ProbabilityRow
  instrument: InstCode
  name: string
  signal_date: string
  session: string
  side: 'LONG' | 'SHORT'
  locked_contract: string
  entry_ref_price: number
  entry_open_price?: number | null
  entry_date?: string | null
  latest_price_date?: string | null
  latest_close?: number | null
  held_days?: number | null
  unrealized_net5?: number | null
  pending_state?: string | null
  stop_pct: number
  stop_close_price: number | null
  horizon_trading_days: number
  sealed_at_bjt: string
}

interface MaturedTradeItem {
  signal_date: string
  session: string
  entry_date: string
  trigger_date?: string | null
  exit_date: string
  instrument: InstCode
  contract: string
  side: number
  entry_price?: number | null
  exit_price?: number | null
  stop_pct: number
  exit_reason: string
  execution_flag: string
  gross: number
  net5: number
}

interface ForwardStrategyScore {
  matured_trades: number
  pending_unmatured: number
  late_invalid_rejected: number
  close_stop_triggered: number
  exec_constrained_count: number
  skip_rate: number
  win_rate_5bps: number
  cum_5bps: number
  worst_trade_5bps: number
  sharpe_5bps: number
  trades_sample?: MaturedTradeItem[]
  trades?: MaturedTradeItem[]
}

type SeatTier = 'RESONANCE_BOOST' | 'CONFLICT_TRIM' | 'UNLOAD_TRIM' | 'NEUTRAL_STANDARD' | 'OBSERVE_ONLY'

interface SeatOverlayRow {
  tier: SeatTier
  roster: string[]
  seat_data_date: string | null
  seat_lag_days: number | null
  net_grp: number | null
  grp_side: number | null
  flow_z: number | null
  level_pct: number | null
  unload_pct: number | null
  cal_hedge_ratio: number | null
}

interface ShadowScore {
  matured_trades: number
  cum_5bps: number
  cum_5bps_raw: number
  sharpe_5bps: number
  max_drawdown_5bps: number
  weighted_trades: number
  fallback_unit_trades: number
}

interface LedgerSummaryItem {
  signal_date: string
  session: string
  sealed_at_bjt: string
  protocol_version: string
  signal_dir_sha256sums: string
  m1: Partial<Record<InstCode, {
    action: string
    locked_contract: string
    score: number
    stop_pct_close_only: number
    seat_tier?: SeatTier | null
    seat_suggested_weight?: number | null
  }>>
  m2: Partial<Record<InstCode, { action: string; locked_contract: string; score: number; stop_pct_close_only: number }>>
}

interface RadarPayload {
  schema: string
  generated_at_bjt: string
  protocol_version: string
  protocol_sha256: string
  runner_status: {
    status: string
    date: string
    session: string
    updated_at_bjt: string
  }
  latest_signal: {
    signal_date: string
    session: string
    seal_deadline_bjt: string
    sealed_at_bjt: string
    archive_sha256sums_hash: string
    labeled_item_count: number
    strategies: Record<string, Partial<Record<InstCode, StrategySignalItem>>>
    rehearsal?: boolean
    replay_effective_at_bjt?: string | null
    portfolio_risk_overlay?: {
      status: string
      cov_date: string | null
      instruments?: InstCode[]
      corr_matrix_5var?: number[][] | null
      industrial_cluster_exposure_raw?: number
      industrial_cluster_exposure_c1?: number
      by_instrument: Partial<Record<InstCode, RiskRow>>
    } | null
    bayes_probability_overlay?: {
      by_instrument: Partial<Record<InstCode, ProbabilityRow>>
    } | null
    smart_money_overlay?: {
      seat_sync_degraded: boolean
      by_instrument: Partial<Record<InstCode, SeatOverlayRow>>
    } | null
    labeled_items: LabeledNewsItem[]
  }
  open_positions: Record<string, OpenPositionItem[]>
  forward_score: {
    start_date: string
    trading_days_available: number
    bayes_brier_scoreboard?: {
      eligible_trades: number
      settled_m1_trades: number
      scores: { p50: number | null; p_prior: number | null; p_post_entry: number | null }
    }
    strategies: {
      'V03-M1-FundTrend-H10'?: ForwardStrategyScore
      'V03-M2-CrowdRev-H5'?: ForwardStrategyScore
      'V03-M1-SeatTiered-Shadow'?: ShadowScore
      'V03-M3-CovC1-Shadow'?: { matured_trades: number; cum_5bps_raw: number | null }
    }
  } | null
  ledger_history: LedgerSummaryItem[]
  ledger_total_entries: number
  validation_baseline: {
    window: string
    trading_days: number
    friction_bps: number
    trades: number
    long_trades: number
    short_trades: number
    win_rate: number
    cum_net_return: number
    sharpe: number
    max_drawdown: number
    worst_trade: number
    by_instrument: Record<Exclude<InstCode, 'JD'>, number>
    v03_exp_8var_r1_admission?: { JD: { trades: number; net_5bps: number; m3_net_5bps: number } }
    r1_drop20: { pct_pos: number; sharpe_p10: number }
    r1_drop30: { pct_pos: number; sharpe_p10: number }
    r2_ci95: [number, number]
    forward_blind_start: string
    disclaimer: string
  }
}

const M1_KEY = 'V03-M1-FundTrend-H10'
const M2_KEY = 'V03-M2-CrowdRev-H5'

const data = ref<RadarPayload | null>(null)
const error = ref('')
const loading = ref(true)

const onlyHardFacts = ref(true)
const instFilter = ref<'ALL' | InstCode>('ALL')
const newsPage = ref(1)
const newsPageSize = ref(5)
const ledgerTab = ref<'forward' | 'baseline'>('forward')
const ledgerPage = ref(1)
const ledgerPageSize = ref(5)

onMounted(async () => {
  try {
    const res = await fetch(`/smart-money/v03_ai_radar.json?t=${Date.now()}`)
    if (!res.ok) throw new Error(`HTTP ${res.status}`)
    data.value = await res.json()
  } catch (e) {
    error.value = `${e instanceof Error ? e.message : '读取 AI 雷达数据失败'} — ${failureHint(e)}`
  } finally {
    loading.value = false
  }
})

const m1Map = computed(() => data.value?.latest_signal.strategies[M1_KEY] ?? {})
const m2Map = computed(() => data.value?.latest_signal.strategies[M2_KEY] ?? {})
const listed = computed(() => INSTRUMENTS.filter(i => i in m1Map.value || i in m2Map.value))
const ledgerListed = computed(() => INSTRUMENTS.filter(i =>
  listed.value.includes(i) || data.value?.ledger_history.some(r => i in r.m1 || i in r.m2)))
const risk = computed(() => data.value?.latest_signal.portfolio_risk_overlay)
const probabilities = computed(() => data.value?.latest_signal.bayes_probability_overlay?.by_instrument ?? {})
const brier = computed(() => data.value?.forward_score?.bayes_brier_scoreboard)
const c1Shadow = computed(() => data.value?.forward_score?.strategies['V03-M3-CovC1-Shadow'])
const dayOnly = new Set<InstCode>(['LH','JD'])
const number = (v: number | null | undefined, digits = 2) => v == null || !Number.isFinite(v) ? '—' : v.toFixed(digits)
const multiple = (v?: number) => v == null ? '—' : number(v) + 'x'
function heat(value?: number) {
  if (value == null) return {}
  const rgb = value >= 0 ? '225,90,46' : '42,129,197'
  return { backgroundColor: `rgba(${rgb},${0.08 + Math.abs(value) * 0.22})` }
}
function probabilityText(row: ProbabilityRow) {
  return `先验 ${pct1(row.p_prior)} → 入场后验 ${pct1(row.p_post_entry)} → 当前 ${pct1(row.p_post_current)}`
}

const m1OpenByInst = computed(() => {
  const list = data.value?.open_positions[M1_KEY] ?? []
  return Object.fromEntries(list.map((x) => [x.instrument, x])) as Partial<Record<InstCode, OpenPositionItem>>
})
const m2OpenByInst = computed(() => {
  const list = data.value?.open_positions[M2_KEY] ?? []
  return Object.fromEntries(list.map((x) => [x.instrument, x])) as Partial<Record<InstCode, OpenPositionItem>>
})

const allOpenPositions = computed(() => {
  const m1 = (data.value?.open_positions[M1_KEY] ?? []).map((p) => ({
    ...p,
    tier: 'M1' as const,
    strategyLabel: '主策略 M1 · 供需顺势(10日)'
  }))
  const m2 = (data.value?.open_positions[M2_KEY] ?? []).map((p) => ({
    ...p,
    tier: 'M2' as const,
    strategyLabel: '辅策略 M2 · 情绪反手(5日)'
  }))
  return [...m1, ...m2]
})

const hasOpenProbabilities = computed(() =>
  allOpenPositions.value.some((pos) => Boolean(pos.bayes_probability))
)

const isSealedTimely = computed(() => {
  const s = data.value?.latest_signal
  if (!s?.sealed_at_bjt || !s?.seal_deadline_bjt) return true
  return (s.rehearsal ? s.replay_effective_at_bjt ?? s.sealed_at_bjt : s.sealed_at_bjt) <= s.seal_deadline_bjt
})

const hardFactCount = computed(() =>
  (data.value?.latest_signal.labeled_items ?? []).filter((x) => x.e === 1).length
)

const filteredItems = computed(() => {
  const all = data.value?.latest_signal.labeled_items ?? []
  return all.filter((item) => {
    if (onlyHardFacts.value && item.e !== 1) return false
    if (instFilter.value !== 'ALL' && item.inst !== instFilter.value) return false
    return true
  })
})

const pagedNewsItems = computed(() => {
  const start = (newsPage.value - 1) * newsPageSize.value
  return filteredItems.value.slice(start, start + newsPageSize.value)
})

watch([onlyHardFacts, instFilter], () => {
  newsPage.value = 1
})
watch(() => Math.ceil(filteredItems.value.length / newsPageSize.value), (pages, previousPages) => {
  if (pages < previousPages) newsPage.value = 1
})

function changeNewsPageSize(size: number) {
  newsPageSize.value = size
  newsPage.value = 1
}

const ledgerHistory = computed(() => data.value?.ledger_history ?? [])
const pagedLedgerHistory = computed(() => {
  const start = (ledgerPage.value - 1) * ledgerPageSize.value
  return ledgerHistory.value.slice(start, start + ledgerPageSize.value)
})

watch(() => Math.ceil(ledgerHistory.value.length / ledgerPageSize.value), (pages) => {
  ledgerPage.value = Math.min(ledgerPage.value, Math.max(1, pages))
})

function changeLedgerPageSize(size: number) {
  ledgerPageSize.value = size
  ledgerPage.value = 1
}

const m1Score = computed(() => data.value?.forward_score?.strategies[M1_KEY] ?? null)
const m2Score = computed(() => data.value?.forward_score?.strategies[M2_KEY] ?? null)
const shadowScore = computed(() =>
  data.value?.forward_score?.strategies['V03-M1-SeatTiered-Shadow']
)

const allMaturedTrades = computed(() => {
  const m1List = (m1Score.value?.trades ?? m1Score.value?.trades_sample ?? []).map((t) => ({
    ...t,
    tier: 'M1' as const,
    strategyLabel: '主策略 M1'
  }))
  const m2List = (m2Score.value?.trades ?? m2Score.value?.trades_sample ?? []).map((t) => ({
    ...t,
    tier: 'M2' as const,
    strategyLabel: '辅策略 M2'
  }))
  return [...m1List, ...m2List].sort((a, b) => b.exit_date.localeCompare(a.exit_date))
})

function exitReasonLabel(reason: string | undefined, inst?: InstCode): string {
  const timing = inst && dayOnly.has(inst) ? '次日 09:00 早盘开盘平仓' : inst ? '当晚 21:00 夜盘开盘平仓' : '下一交易日开盘平仓'
  if (!reason) return '—'
  if (reason.startsWith('CLOSE_STOP')) return `收盘破位止损 · ${timing}`
  if (reason.startsWith('REVERSE_STRONG_FACT')) return `反向强干货 · ${timing}`
  if (reason.startsWith('MATURED_')) return `满期平仓信号 · ${timing}`
  return reason
}

function exitOpenSlotLabel(inst: InstCode): string {
  return dayOnly.has(inst) ? '次日 09:00 早盘开盘平' : '当晚 21:00 夜盘开盘平'
}
const seatOverlay = computed(() => data.value?.latest_signal.smart_money_overlay)
const seatTierLabels: Record<SeatTier, string> = {
  RESONANCE_BOOST: '共振确认 · 建议 1.25x',
  CONFLICT_TRIM: '方向分歧 · 建议 0.50x 轻仓',
  UNLOAD_TRIM: '高位卸仓 · 建议 0.50x 轻仓',
  NEUTRAL_STANDARD: '资金中性 · 建议 1.00x 标准仓',
  OBSERVE_ONLY: '观望'
}

const seatPercent = (value: number | null) => value == null ? '—' : pct1(value)
function seatNet(row: SeatOverlayRow): string {
  if (row.net_grp == null) return '净仓未知'
  const direction = row.net_grp > 0 ? '净多' : row.net_grp < 0 ? '净空' : '净仓'
  return `${direction} ${Math.abs(row.net_grp).toLocaleString('zh-CN')} 手`
}

function sealedM3Label(row?: LedgerSummaryItem['m1'][InstCode]): string {
  if (row?.seat_suggested_weight != null) return `${row.seat_suggested_weight.toFixed(2)}x`
  return row?.seat_tier === 'OBSERVE_ONLY' ? '观察' : '未记录'
}

function actionMeta(action: string | undefined): { label: string; cls: string } {
  if (!action) return { label: '无干货 / 抵消观望', cls: 'act-skip' }
  if (action === 'LONG') return { label: '顺势做多', cls: 'act-long' }
  if (action === 'SHORT') return { label: '顺势做空', cls: 'act-short' }
  if (action.startsWith('LONG+')) return { label: '平空反手做多 · 次日开盘', cls: 'act-long' }
  if (action.startsWith('SHORT+')) return { label: '平多反手做空 · 次日开盘', cls: 'act-short' }
  if (action === 'HOLD_LOCKED') return { label: '锁仓持有中', cls: 'act-hold' }
  if (action.startsWith('EXIT_CLOSE_STOP')) return { label: '收盘破位止损 · 次日开盘离场', cls: 'act-guard' }
  if (action.startsWith('EXIT_REVERSE_STRONG_FACT')) return { label: '反向强干货 · 次日开盘离场', cls: 'act-guard' }
  if (action.startsWith('EXIT_MATURED')) return { label: '满期平仓信号 · 次日开盘离场', cls: 'act-guard' }
  if (action === 'SKIP_FLOOR_GUARD') return { label: '地板保护 · 禁追空', cls: 'act-guard' }
  if (action === 'SKIP_CEILING_GUARD') return { label: '山顶保护 · 禁追多', cls: 'act-guard' }
  if (action === 'SKIP_SEASONAL_MISMATCH') return { label: '季节性反常 · 拦截', cls: 'act-guard' }
  if (action === 'SKIP_SESSION_NA') return { label: '非本时段 · 看晚盘主档', cls: 'act-skip' }
  return { label: '无干货 / 抵消观望', cls: 'act-skip' }
}

function m2ActionMeta(action: string | undefined): { label: string; cls: string } {
  if (!action) return { label: '情绪未极端 · 观望', cls: 'act-skip' }
  if (action === 'LONG') return { label: '恐慌抄底 · 反手做多', cls: 'act-long' }
  if (action === 'SHORT') return { label: '狂热摸顶 · 反手做空', cls: 'act-short' }
  if (action.startsWith('LONG+')) return { label: '平仓反手做多 · 次日开盘', cls: 'act-long' }
  if (action.startsWith('SHORT+')) return { label: '平仓反手做空 · 次日开盘', cls: 'act-short' }
  if (action === 'HOLD_LOCKED') return { label: '锁仓持有中', cls: 'act-hold' }
  if (action.startsWith('EXIT_CLOSE_STOP')) return { label: '收盘破位止损 · 次日开盘离场', cls: 'act-guard' }
  if (action.startsWith('EXIT_MATURED')) return { label: '满期平仓信号 · 次日开盘离场', cls: 'act-guard' }
  if (action === 'SKIP_SESSION_NA') return { label: '非本时段 · 看晚盘主档', cls: 'act-skip' }
  return { label: '情绪未极端 · 观望', cls: 'act-skip' }
}

/** 用大白话解释主策略供需净分的含义。 */
function m1ScoreExplain(item: StrategySignalItem | undefined): string {
  if (!item) return '—'
  const s = item.score ?? 0
  const clusters = item.n_fresh_clusters ?? 0
  if (clusters === 0) return '今日无量化供需干货'
  if (s >= 1) return '利多干货达标(≥+1)'
  if (s <= -1) return '利空干货达标(≤-1)'
  if (s === 0) return '利多利空干货互相抵消'
  return '力度不足 ±1 门槛'
}

/** 用大白话解释辅策略情绪分 C_sum 的含义。 */
function m2ScoreExplain(score: number | undefined): string {
  const s = score ?? 0
  if (s <= -2) return `${s}（极度恐慌 ≤-2 → 触发反手做多）`
  if (s >= 2) return `+${s}（极度狂热 ≥+2 → 触发反手做空）`
  if (s < 0) return `${s}（偏悲观，未到 -2 抄底线）`
  if (s > 0) return `+${s}（偏乐观，未到 +2 摸顶线）`
  return '0（市场情绪平稳）'
}

function pct1(v: number | null | undefined): string {
  if (v === null || v === undefined || !Number.isFinite(v)) return '—'
  return `${(v * 100).toFixed(1)}%`
}

function pct2Signed(v: number | null | undefined): string {
  if (v === null || v === undefined || !Number.isFinite(v)) return '—'
  const n = v * 100
  return `${n >= 0 ? '+' : ''}${n.toFixed(2)}%`
}

function fmtPrice(v: number | null | undefined): string {
  if (v === null || v === undefined || !Number.isFinite(v)) return '—'
  return v.toLocaleString('zh-CN', { maximumFractionDigits: 2 })
}

function openStateText(pos: OpenPositionItem, prefix: 'M1' | 'M2'): string {
  const dir = pos.side === 'LONG' ? '做多' : '做空'
  if (pos.pending_state === 'EXIT_SIGNALED_WAIT_NEXT_OPEN') return `${prefix} ${dir} · 已发平仓信号`
  if (!pos.entry_date || pos.pending_state === 'AWAITING_NEXT_OPEN') return `${prefix} 预约 — 待开盘${dir}`
  return `${prefix} 在途 — ${dir}中`
}

function remainingTradingDays(pos: OpenPositionItem): number | null {
  if (pos.held_days == null || pos.horizon_trading_days == null) return null
  return Math.max(0, pos.horizon_trading_days - pos.held_days)
}

function zText(z: number | null | undefined): string {
  if (z === null || z === undefined || !Number.isFinite(z)) return '—'
  return `${z >= 0 ? '+' : ''}${z.toFixed(2)}σ`
}

function safetyCushionStatus(item: StrategySignalItem | undefined): { text: string; cls: string } {
  if (!item) return { text: '—', cls: '' }
  if (item.pos60 <= 0.15 && item.fund_bull_pct <= 0.15) {
    return { text: '双地板保护 · 禁止追空', cls: 'cushion-floor' }
  }
  if (item.pos60 >= 0.85 && item.fund_bull_pct >= 0.85) {
    return { text: '双山顶保护 · 禁止追多', cls: 'cushion-ceil' }
  }
  if (item.pos60 <= 0.15) return { text: '价格处近60日地板区(≤15%)', cls: 'cushion-low' }
  if (item.fund_bull_pct <= 0.15) return { text: '行业景气处近一年低谷(≤15%)', cls: 'cushion-low' }
  if (item.pos60 >= 0.85 || item.fund_bull_pct >= 0.85) return { text: '单侧高位区(≥85%)', cls: 'cushion-high' }
  return { text: '中间安全区 · 正常开仓', cls: 'cushion-mid' }
}

function seasonalNote(z: number | undefined): { text: string; cls: string } {
  if (z === undefined || !Number.isFinite(z)) return { text: '—', cls: '' }
  if (z >= 0.75) return { text: '好于往年同月（超预期去库 / 淡季少累库）', cls: 'red' }
  if (z <= -0.75) return { text: '差于往年同月（超预期累库 / 旺季慢去库）', cls: 'green' }
  return { text: '与往年同月正常表现一致', cls: 'gray' }
}

/** 将 [-2.5, +2.5] 的 Z 值映射到 [0%, 100%] 中心对称条。 */
function zBarStyle(z: number | undefined) {
  const val = Math.max(-2.5, Math.min(2.5, z ?? 0))
  const pct = (Math.abs(val) / 2.5) * 50
  return val >= 0
    ? { left: '50%', width: `${pct.toFixed(1)}%` }
    : { left: `${(50 - pct).toFixed(1)}%`, width: `${pct.toFixed(1)}%` }
}

function fBadge(f: number): { text: string; cls: string } {
  if (f >= 2) return { text: '强利多 +2', cls: 'f-bull2' }
  if (f === 1) return { text: '偏利多 +1', cls: 'f-bull1' }
  if (f <= -2) return { text: '强利空 -2', cls: 'f-bear2' }
  if (f === -1) return { text: '偏利空 -1', cls: 'f-bear1' }
  return { text: '多空持平 0', cls: 'f-flat' }
}

function cLabel(c: number): string {
  if (c <= -2) return `市场极度恐慌 (${c})`
  if (c === -1) return '市场偏恐慌 (-1)'
  if (c >= 2) return `市场极度狂热 (+${c})`
  if (c === 1) return '市场偏狂热 (+1)'
  return ''
}

function sourceLabel(src: string): string {
  if (src.includes('eastmoney')) return '东财期货要闻'
  if (src.includes('jin10')) return '金十产业快讯'
  if (src.includes('sanhe')) return '三禾产业链'
  return src
}

function fmtBjt(iso: string | undefined): string {
  if (!iso) return '—'
  return iso.replace('T', ' ').replace('+08:00', ' BJT')
}
</script>

<template>
  <div class="page ai-radar">
    <div class="head-row">
      <div>
        <h1>产业 AI 雷达</h1>
        <p class="sub">
          用本地 AI 读懂每日产业真消息（过滤复读水文与中文转折陷阱）+ 价格/利润安全垫防追高杀跌 + 只看收盘价止损
        </p>
      </div>
      <div v-if="data" class="seal-box">
        <div class="seal-top">
          <span class="proto-pill">{{ data.protocol_version }}</span>
          <span :class="['seal-status', isSealedTimely ? 'ok' : 'bad']">
            {{ isSealedTimely ? '✓ 开盘前已锁定信号' : '✗ 逾期作废' }}
          </span>
        </div>
        <div class="seal-meta">
          信号日 <b>{{ data.latest_signal.signal_date }}</b>
          （{{ data.latest_signal.session === 'evening' ? '晚盘主档 20:05' : '早盘档 08:45' }}）·
          锁定于 {{ fmtBjt(data.latest_signal.sealed_at_bjt) }} ·
          防伪码 <code>{{ (data.latest_signal.archive_sha256sums_hash || '').slice(0, 12) }}</code>
        </div>
      </div>
    </div>

    <div v-if="loading" class="loading">正在加载产业 AI 雷达数据…</div>
    <div v-else-if="error" class="err">{{ error }}</div>

    <template v-else-if="data">
      <!-- 科研与前瞻盲测客观边界提示 -->
      <div class="disclaimer-banner">
        <span class="disc-tag">科研跟踪声明</span>
        <span>{{ data.validation_baseline.disclaimer }}</span>
      </div>

      <!-- 板块 1：每日盘前信号与收盘止损看板 -->
      <section class="section">
        <div class="sec-head">
          <div>
            <h2>一、每日盘前策略看板</h2>
            <p class="desc">
              M1 供需顺势 · M2 情绪反手 · <a class="m3-link" href="#ai-radar-m3">M3 聪明钱策略</a>
            </p>
          </div>
          <span class="rule-chip">自动避开临近交割合约（只做距交割 ≥ 2 个月合约）</span>
        </div>

        <!-- 主策略通俗规则盒 -->
        <div class="guide-box">
          <div class="guide-title">
            <span class="tier-badge m1">主策略 M1</span>
            <b>供需干货顺势波段（最长拿 10 个交易日）—— 怎么判断开不开仓？</b>
          </div>
          <ul class="guide-list">
            <li>
              <b>① 先挑真干货、去重复</b>：只认带真实数字的一线供需消息（库存增减、装置停产检修、煤矿安监、现货调价），自动踢掉“今日涨跌多少”的行情复读机；多家机构转发同一份库存周报只算 1 次。
            </li>
            <li>
              <b>② 多空抵消后够强才顺势做</b>：利多干货抵消利空后<b>净分 ≥ +1 就顺势做多</b>，<b>净分 ≤ -1 就顺势做空</b>；如果一多一空抵消成 0 分，或者当天全是口水观点，一律<b>空仓观望</b>（约 9 成时间空仓等机会）。
            </li>
            <li>
              <b>③ 三道保命符防追高杀跌</b>：<b>双地板不追空</b>（价格和行业利润同时跌进最低 15%）、<b>双山顶不追多</b>（同时冲进最高 85%）、<b>季节性反常不做</b>（例如字面写累库，但其实比往年同月累得少得多）。
            </li>
            <li>
              <b>④ 止损只看收盘价、所有平仓均在收盘后发信号、下一交易日开盘执行</b>：盘中上下插针洗盘不管，<b>只看每天下午 15:00 收盘价</b>；收盘浮亏超止损线（最多不超过 5%）、爆出反向重大干货，或拿满 10 个交易日收盘，均在当日收盘后（20:05）发出平仓信号，统一于<b>下一交易日开盘价</b>离场（<b>有夜盘的玻璃/焦煤/纯碱在交易所归属第二交易日，即当晚 21:00 夜盘开盘平仓；无夜盘的生猪和鸡蛋为次一交易日 09:00 早盘开盘平仓</b>）。
            </li>
          </ul>
        </div>

        <div class="sig-grid">
          <div v-for="inst in listed" :key="inst" class="sig-card">
            <div class="sig-card-head">
              <span class="inst-title">{{ INST_LABELS[inst] }}</span>
              <span :class="['act-pill', actionMeta(m1Map[inst]?.action).cls]">
                {{ actionMeta(m1Map[inst]?.action).label }}
              </span>
            </div>

            <div class="contract-row">
              <span class="locked-code">{{ m1Map[inst]?.locked_contract || '—' }}</span>
              <span
                v-if="m1Map[inst]?.roll_protected && m1Map[inst]?.raw_top_contract && m1Map[inst]?.raw_top_contract !== m1Map[inst]?.locked_contract"
                class="roll-tag"
              >
                换月保护 · 避开近月 {{ m1Map[inst]?.raw_top_contract }}
              </span>
            </div>

            <div class="kv">
              <span class="k">供需干货净分</span>
              <b :class="['v', (m1Map[inst]?.score ?? 0) >= 1 ? 'red' : (m1Map[inst]?.score ?? 0) <= -1 ? 'green' : '']">
                {{ (m1Map[inst]?.score ?? 0) > 0 ? '+' : '' }}{{ (m1Map[inst]?.score ?? 0).toFixed(2) }} 分
                <small class="muted">（{{ m1Map[inst]?.n_fresh_clusters ?? 0 }} 条独立干货 / 共 {{ m1Map[inst]?.n_items ?? 0 }} 条快讯）</small>
              </b>
            </div>

            <div class="kv">
              <span class="k">判定解读</span>
              <span class="v muted">{{ m1ScoreExplain(m1Map[inst]) }}</span>
            </div>

            <div class="kv">
              <span class="k">收盘价止损线（≤5%封顶）</span>
              <b class="v stop-val">-{{ pct1(m1Map[inst]?.stop_pct_close_only) }}（仅看收盘价）</b>
            </div>

            <div v-if="risk?.by_instrument[inst]" class="p2c-card-note">
              C1 参考 M1 {{ multiple(risk.by_instrument[inst]?.c1_weight_on_m1) }}
              · M3 {{ multiple(risk.by_instrument[inst]?.c1_weight_on_m3) }}
            </div>
            <template v-for="row in [probabilities[inst]]" :key="'p-' + inst">
              <div v-if="row" class="p2c-card-note">
                <b>只读概率</b> {{ probabilityText(row) }}
                <small v-if="row.posterior_trace.length" class="muted-note">
                  最近更新 {{ row.posterior_trace.at(-1)?.date }}
                  <span v-if="row.smooth_exit_advisory"> · 平滑退出观察</span>
                </small>
              </div>
            </template>
            <div v-if="m1OpenByInst[inst]" class="pos-summary-box m1-open" data-testid="m1-open-summary">
              <div class="pos-sum-head">
                <span class="pos-sum-title">
                  <span :class="['pos-dot', m1OpenByInst[inst]!.side === 'LONG' ? 'red' : 'green']" />
                  <b>{{ openStateText(m1OpenByInst[inst]!, 'M1') }}</b>
                </span>
                <span v-if="m1OpenByInst[inst]!.pending_state === 'EXIT_SIGNALED_WAIT_NEXT_OPEN'" class="mini-tag act-guard">
                  {{ exitOpenSlotLabel(inst) }}
                </span>
              </div>

              <div class="pos-pnl-row">
                <template v-if="m1OpenByInst[inst]!.unrealized_net5 != null">
                  <b :class="['pos-pnl-big', m1OpenByInst[inst]!.unrealized_net5! >= 0 ? 'red' : 'green']">
                    {{ pct2Signed(m1OpenByInst[inst]!.unrealized_net5) }}
                  </b>
                  <span class="pos-pnl-note">
                    浮动盈亏（扣 5 bps<template v-if="m1OpenByInst[inst]!.latest_price_date"> · 截至 {{ m1OpenByInst[inst]!.latest_price_date }}</template>）
                  </span>
                </template>
                <span v-else class="pos-pnl-wait">待下一交易日开盘成交</span>
              </div>

              <div class="pos-kv-list">
                <div v-if="m1OpenByInst[inst]!.latest_close != null" class="pos-kv">
                  <span class="k">收盘价</span>
                  <span class="v">{{ fmtPrice(m1OpenByInst[inst]!.latest_close) }} · {{ m1OpenByInst[inst]!.locked_contract }}</span>
                </div>
                <div class="pos-kv">
                  <span class="k">进场</span>
                  <span class="v">
                    <template v-if="m1OpenByInst[inst]!.entry_date">
                      {{ m1OpenByInst[inst]!.entry_date }} @ {{ fmtPrice(m1OpenByInst[inst]!.entry_open_price ?? m1OpenByInst[inst]!.entry_ref_price) }}
                    </template>
                    <template v-else>
                      信号 {{ m1OpenByInst[inst]!.signal_date }} · 参考 @ {{ fmtPrice(m1OpenByInst[inst]!.entry_ref_price) }}
                    </template>
                  </span>
                </div>
                <div class="pos-kv">
                  <span class="k">方向</span>
                  <span :class="['v', m1OpenByInst[inst]!.side === 'LONG' ? 'red' : 'green']">
                    <b>{{ m1OpenByInst[inst]!.side === 'LONG' ? '做多' : '做空' }}</b>
                  </span>
                </div>
                <div class="pos-kv">
                  <span class="k">持有</span>
                  <span class="v">
                    <template v-if="m1OpenByInst[inst]!.held_days != null">
                      已持 {{ m1OpenByInst[inst]!.held_days }} 个交易日 · 还剩 {{ remainingTradingDays(m1OpenByInst[inst]!) }} 日
                    </template>
                    <template v-else>
                      最长 {{ m1OpenByInst[inst]!.horizon_trading_days }} 个交易日
                    </template>
                  </span>
                </div>
                <div class="pos-kv">
                  <span class="k">收盘止损</span>
                  <span class="v">
                    {{ m1OpenByInst[inst]!.side === 'LONG' ? '跌破' : '涨破' }}
                    <b>{{ fmtPrice(m1OpenByInst[inst]!.stop_close_price) }}</b>
                    触发平仓
                  </span>
                </div>
              </div>
            </div>
            <div v-else-if="m2OpenByInst[inst]" class="open-ref-box m2-cross-hint">
              <span class="tier-mini m2">防看串提示</span>
              <span>
                主策略未开仓；下方<b>辅策略 M2</b> 有一笔在途{{ m2OpenByInst[inst]!.side === 'LONG' ? '做多' : '做空' }}
                （@{{ m2OpenByInst[inst]!.entry_ref_price }}，最长 {{ m2OpenByInst[inst]!.horizon_trading_days }} 日）
              </span>
            </div>
            <div v-else class="kv">
              <span class="k">持仓上限</span>
              <span class="v muted">开仓后最长拿 {{ m1Map[inst]?.horizon_trading_days ?? 10 }} 个交易日</span>
            </div>
          </div>
        </div>

        <!-- 辅策略 M2 副栏 -->
        <div class="m2-subbar">
          <div class="guide-box m2-guide">
            <div class="guide-title">
              <span class="tier-badge m2">辅策略 M2</span>
              <b>市场极端情绪反手短线（最长拿 5 个交易日）—— 怎么判断开不开仓？</b>
            </div>
            <p class="guide-p">
              AI 会给每条快讯的情绪打分（明显唱空恐慌记 <code>-1/-2</code>，狂热吹捧记 <code>+1/+2</code>，普通报道记 <code>0</code>）。
              当同一天大家一窝蜂唱空、<b>情绪分累加到 -2 分及以下 → 视为过度恐慌，下一交易日开盘反手抄底做多</b>；
              当一窝蜂吹捧、<b>累加到 +2 分及以上 → 视为过度狂热，反手摸顶做空</b>。情绪脉冲去得快，所以<b>拿满 5 个交易日收盘后即发出平仓信号、于下一交易日开盘离场</b>（有夜盘的玻璃/焦煤/纯碱为当晚 21:00 夜盘开盘，无夜盘的生猪和鸡蛋为次日 09:00 早盘开盘），止损同样只看收盘价且最多不超过 5%。
            </p>
          </div>

          <div class="m2-grid">
            <div v-for="inst in listed" :key="'m2-' + inst" class="m2-item">
              <div class="m2-row1">
                <b>{{ INST_LABELS[inst] }}</b>
                <span class="mono">{{ m2Map[inst]?.locked_contract || '—' }}</span>
                <span :class="['act-pill sm', m2ActionMeta(m2Map[inst]?.action).cls]">
                  {{ m2ActionMeta(m2Map[inst]?.action).label }}
                </span>
              </div>
              <div class="m2-row2">
                <span>当日情绪累计：<b>{{ m2ScoreExplain(m2Map[inst]?.score) }}</b></span>
              </div>
              <div class="m2-row2">
                <span>收盘止损：<b>-{{ pct1(m2Map[inst]?.stop_pct_close_only) }}</b></span>
              </div>
              <div v-if="m2OpenByInst[inst]" class="pos-summary-box m2-open" data-testid="m2-open-summary">
                <div class="pos-sum-head">
                  <span class="pos-sum-title">
                    <span :class="['pos-dot', m2OpenByInst[inst]!.side === 'LONG' ? 'red' : 'green']" />
                    <b>{{ openStateText(m2OpenByInst[inst]!, 'M2') }}</b>
                  </span>
                  <b
                    v-if="m2OpenByInst[inst]!.unrealized_net5 != null"
                    :class="['pos-pnl-mid', m2OpenByInst[inst]!.unrealized_net5! >= 0 ? 'red' : 'green']"
                  >
                    {{ pct2Signed(m2OpenByInst[inst]!.unrealized_net5) }}
                  </b>
                  <span v-else class="pos-pnl-wait sm">待开盘成交</span>
                </div>
                <div class="pos-kv-list">
                  <div v-if="m2OpenByInst[inst]!.latest_close != null" class="pos-kv">
                    <span class="k">收盘价</span>
                    <span class="v">{{ fmtPrice(m2OpenByInst[inst]!.latest_close) }} · {{ m2OpenByInst[inst]!.locked_contract }}</span>
                  </div>
                  <div class="pos-kv">
                    <span class="k">进场</span>
                    <span class="v">
                      <template v-if="m2OpenByInst[inst]!.entry_date">
                        {{ m2OpenByInst[inst]!.entry_date }} @ {{ fmtPrice(m2OpenByInst[inst]!.entry_open_price ?? m2OpenByInst[inst]!.entry_ref_price) }}
                      </template>
                      <template v-else>
                        信号 {{ m2OpenByInst[inst]!.signal_date }} · 参考 @ {{ fmtPrice(m2OpenByInst[inst]!.entry_ref_price) }}
                      </template>
                    </span>
                  </div>
                  <div class="pos-kv">
                    <span class="k">持有</span>
                    <span class="v">
                      <template v-if="m2OpenByInst[inst]!.held_days != null">
                        已持 {{ m2OpenByInst[inst]!.held_days }} / {{ m2OpenByInst[inst]!.horizon_trading_days }} 日（还剩 {{ remainingTradingDays(m2OpenByInst[inst]!) }} 日）
                      </template>
                      <template v-else>
                        最长 {{ m2OpenByInst[inst]!.horizon_trading_days }} 个交易日
                      </template>
                    </span>
                  </div>
                  <div class="pos-kv">
                    <span class="k">收盘止损</span>
                    <span class="v">{{ m2OpenByInst[inst]!.side === 'LONG' ? '跌破' : '涨破' }} <b>{{ fmtPrice(m2OpenByInst[inst]!.stop_close_price) }}</b></span>
                  </div>
                </div>
              </div>
            </div>
          </div>
        </div>
        <section id="ai-radar-m3" class="m3-section" aria-labelledby="ai-radar-m3-title">
          <div class="guide-box">
            <h3 id="ai-radar-m3-title" class="guide-title m3-title">
              <span class="tier-badge m3">M3</span>
              聪明钱策略
            </h3>
            <p class="guide-p">
              M3 单独记纸面账，沿用 M1 的合约、方向、进出场和止损。「4 家聪明钱 · 全品种轧差」按品种把四家席位各月份合约的多空相抵，
              用净仓和资金变化定仓位。同向共振 1.25x，中性 1.00x，反向冲突或高位卸仓 0.50x。M1 观望时，M3 只显示席位观察。
            </p>
          </div>
          <p v-if="!seatOverlay" class="empty-tip">本批次未封存 M3 席位数据。有新批次封存席位数据后，这里会显示当期品种分级。</p>
          <div v-else class="m2-grid">
            <div v-for="inst in listed" :key="inst" class="sig-card seat-overlay">
              <b class="inst-title">{{ INST_LABELS[inst] }}</b>
              <template v-for="row in [seatOverlay.by_instrument[inst]]" :key="inst">
                <template v-if="row">
                  <span :class="['seat-tier', row.tier]">
                    {{ seatTierLabels[row.tier] }}{{ row.tier === 'OBSERVE_ONLY' ? ' · ' + seatNet(row) : '' }}
                  </span>
                  <div v-if="row.tier !== 'OBSERVE_ONLY'">{{ seatNet(row) }}</div>
                  <div>5 日资金流 Z {{ row.flow_z?.toFixed(2) ?? '—' }} · 水位 {{ seatPercent(row.level_pct) }} · 卸仓 {{ seatPercent(row.unload_pct) }} · 跨月对冲 {{ seatPercent(row.cal_hedge_ratio) }}</div>
                  <div class="muted-note">
                    榜单 {{ row.seat_data_date ?? '暂无' }}
                    <span v-if="data.latest_signal.session === 'morning'"> · 早盘仅用前一交易日及以前</span>
                    <span v-if="seatOverlay.seat_sync_degraded"> · 同步降级</span>
                    <span v-if="row.seat_lag_days"> · 滞后 {{ row.seat_lag_days }} 个交易日</span>
                    <br />{{ row.roster.join('、') }}
                  </div>
                </template>
                <span v-else class="muted-note">本品种暂无席位数据</span>
              </template>
            </div>
          </div>
        </section>
        <section v-if="risk?.status === 'OK' && risk.corr_matrix_5var && risk.instruments" class="m3-section" aria-label="C1 组合风控">
          <h3 class="sub-h3">C1 协方差去伪分散</h3>
          <p class="muted-note">行情截至 {{ risk.cov_date }} · FG / SA / JM 工业簇 M3 原始敞口
            {{ multiple(risk.industrial_cluster_exposure_raw) }} → C1 {{ multiple(risk.industrial_cluster_exposure_c1) }}
          </p>
          <div class="scroll-x">
            <table class="corr-table" aria-label="滚动收缩相关性矩阵">
              <thead><tr><th>收缩相关性</th><th v-for="inst in risk.instruments" :key="inst">{{ inst }}</th></tr></thead>
              <tbody>
                <tr v-for="(inst,i) in risk.instruments" :key="inst">
                  <th scope="row">{{ inst }}</th>
                  <td v-for="(peer,j) in risk.instruments" :key="peer"
                      :style="heat(risk.corr_matrix_5var?.[i]?.[j])">{{ number(risk.corr_matrix_5var?.[i]?.[j]) }}</td>
                </tr>
              </tbody>
            </table>
          </div>
        </section>
      </section>

      <!-- 板块 2：四品种三维估值与季节性温度计 -->
      <section class="section">
        <h2>二、品种高低位置与季节性温度计</h2>
        <p class="desc">
          就算当天没信号，每天扫一眼也能知道各品种现在处在<b>价格地板还是山顶</b>、<b>行业赚钱还是亏钱</b>、<b>库存比往年同期好还是差</b>（价格与景气同时 ≤15% 为双地板禁追空，同时 ≥85% 为双山顶禁追多）。
        </p>

        <div class="scroll-x">
          <table class="thermo-table">
            <thead>
              <tr>
                <th>品种 / 当前主力远月</th>
                <th>近60日价格高低位置</th>
                <th>近一年行业利润/去库景气度</th>
                <th>防追高杀跌安全垫</th>
                <th>对比往年同月库存表现</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="inst in listed" :key="'th-' + inst">
                <td>
                  <div class="th-inst">
                    <b>{{ INST_LABELS[inst] }}</b>
                    <span class="mono muted">{{ m1Map[inst]?.locked_contract }}</span>
                  </div>
                </td>
                <td class="meter-cell">
                  <div class="meter-label">
                    <b :class="(m1Map[inst]?.pos60 ?? 0.5) <= 0.15 ? 'green' : (m1Map[inst]?.pos60 ?? 0.5) >= 0.85 ? 'warn' : ''">
                      {{ pct1(m1Map[inst]?.pos60) }}
                    </b>
                    <span class="muted">≤15%地板 / ≥85%山顶</span>
                  </div>
                  <div class="meter-track">
                    <i
                      :class="['meter-fill', (m1Map[inst]?.pos60 ?? 0.5) <= 0.15 ? 'low' : (m1Map[inst]?.pos60 ?? 0.5) >= 0.85 ? 'high' : 'mid']"
                      :style="{ width: `${Math.min(100, Math.max(0, (m1Map[inst]?.pos60 ?? 0) * 100)).toFixed(1)}%` }"
                    />
                  </div>
                </td>
                <td class="meter-cell">
                  <div class="meter-label">
                    <b :class="(m1Map[inst]?.fund_bull_pct ?? 0.5) <= 0.15 ? 'green' : (m1Map[inst]?.fund_bull_pct ?? 0.5) >= 0.85 ? 'warn' : ''">
                      {{ pct1(m1Map[inst]?.fund_bull_pct) }}
                    </b>
                    <span class="muted">越低越惨淡 / 越高越景气</span>
                  </div>
                  <div class="meter-track">
                    <i
                      :class="['meter-fill', (m1Map[inst]?.fund_bull_pct ?? 0.5) <= 0.15 ? 'low' : (m1Map[inst]?.fund_bull_pct ?? 0.5) >= 0.85 ? 'high' : 'mid']"
                      :style="{ width: `${Math.min(100, Math.max(0, (m1Map[inst]?.fund_bull_pct ?? 0) * 100)).toFixed(1)}%` }"
                    />
                  </div>
                </td>
                <td>
                  <span :class="['cushion-pill', safetyCushionStatus(m1Map[inst]).cls]">
                    {{ safetyCushionStatus(m1Map[inst]).text }}
                  </span>
                </td>
                <td class="z-cell">
                  <div class="meter-label">
                    <b :class="seasonalNote(m1Map[inst]?.inv_surprise_z).cls">
                      {{ zText(m1Map[inst]?.inv_surprise_z) }}
                    </b>
                    <span :class="['z-desc', seasonalNote(m1Map[inst]?.inv_surprise_z).cls]">
                      {{ seasonalNote(m1Map[inst]?.inv_surprise_z).text }}
                    </span>
                  </div>
                  <div class="z-track">
                    <span class="z-midline" />
                    <i
                      :class="['z-bar', (m1Map[inst]?.inv_surprise_z ?? 0) >= 0 ? 'pos' : 'neg']"
                      :style="zBarStyle(m1Map[inst]?.inv_surprise_z)"
                    />
                  </div>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </section>

      <!-- 板块 3：4B 大模型消解转折的一线产业硬事实流 -->
      <section class="section">
        <div class="sec-head">
          <div>
            <h2>三、AI 提纯的一线产业供需干货快讯</h2>
            <p class="desc">
              普通关键词软件遇到「虽然处于旺季，<b>但</b>出栏压力仍大」会误判成利好；本地 4B 模型专门识别这类中文转折，<b>以「但是」后面的真意定多空</b>，并把有真实数据的供需干货筛出来。
            </p>
          </div>
          <div class="filter-group">
            <div class="seg-bar">
              <button
                type="button"
                :class="['seg-btn', { on: onlyHardFacts }]"
                data-testid="btn-hard-only"
                @click="onlyHardFacts = true"
              >
                只看真实供需干货 ({{ hardFactCount }})
              </button>
              <button
                type="button"
                :class="['seg-btn', { on: !onlyHardFacts }]"
                data-testid="btn-all-items"
                @click="onlyHardFacts = false"
              >
                看全部快讯 ({{ data.latest_signal.labeled_items.length }})
              </button>
            </div>
            <div class="seg-bar">
              <button
                v-for="code in (['ALL', ...listed] as const)"
                :key="code"
                type="button"
                :class="['seg-btn', { on: instFilter === code }]"
                @click="instFilter = code"
              >
                {{ code === 'ALL' ? '全品种' : INST_LABELS[code] }}
              </button>
            </div>
          </div>
        </div>

        <div v-if="!filteredItems.length" class="empty-tip">当前筛选条件下暂无快讯记录。</div>
        <div v-else class="news-list">
          <article v-for="item in pagedNewsItems" :key="item.id" class="news-card">
            <div class="news-meta">
              <span class="inst-tag">{{ INST_LABELS[item.inst] || item.inst }}</span>
              <span :class="['f-pill', fBadge(item.f).cls]">{{ fBadge(item.f).text }}</span>
              <span v-if="item.e === 1" class="e-pill">📊 有实据供需干货</span>
              <span v-else class="e-pill muted-pill">纯观点 / 外围宏观</span>
              <span v-if="item.t === 1" class="t-pill">⚡ 含「虽…但…」转折（已按转折后真意判方向）</span>
              <span v-if="item.c !== 0" class="c-pill">{{ cLabel(item.c) }}</span>
              <span class="news-src">{{ sourceLabel(item.source) }} · {{ item.published_at_bjt }}</span>
            </div>
            <h3 class="news-title">{{ item.title }}</h3>
            <p class="news-body">{{ item.text }}</p>
          </article>
        </div>
        <div v-if="filteredItems.length > 0" class="pager" data-testid="news-pager">
          <el-pagination
            v-model:current-page="newsPage"
            :page-size="newsPageSize"
            :page-sizes="[5, 10, 20, 50]"
            :total="filteredItems.length"
            layout="total, sizes, prev, pager, next, jumper"
            background
            @size-change="changeNewsPageSize"
          />
        </div>
      </section>

      <!-- 板块 4：零后视镜纸面盲测跟踪账本 -->
      <section class="section">
        <div class="tabbar">
          <div :class="['tab', { on: ledgerTab === 'forward' }]" @click="ledgerTab = 'forward'">
            四、实盘前瞻跟踪账本（{{ data.validation_baseline.forward_blind_start }} 起零后视镜记录）
          </div>
          <div :class="['tab', { on: ledgerTab === 'baseline' }]" @click="ledgerTab = 'baseline'">
            历史研发回测成绩与常见疑问说明（{{ data.validation_baseline.window }}）
          </div>
        </div>

        <template v-if="ledgerTab === 'forward'">
          <div class="seat-score-compare">
            <div class="stat-box">
              <b>主策略 M1（等权 1.0x）</b>
              <span>结算 {{ m1Score?.matured_trades ?? 0 }} 笔</span>
              <span v-if="m1Score?.matured_trades">净收益 {{ pct2Signed(m1Score.cum_5bps) }} · 夏普 {{ m1Score.sharpe_5bps.toFixed(2) }}</span>
              <span v-else>待首笔平仓</span>
            </div>
            <div class="stat-box">
              <b>辅策略 M2（情绪反手）</b>
              <span>结算 {{ m2Score?.matured_trades ?? 0 }} 笔</span>
              <span v-if="m2Score?.matured_trades">净收益 {{ pct2Signed(m2Score.cum_5bps) }} · 夏普 {{ m2Score.sharpe_5bps.toFixed(2) }}</span>
              <span v-else>待首笔平仓</span>
            </div>
            <div class="stat-box m3-score">
              <b>M3 · 聪明钱策略</b>
              <span class="muted-note">影子账本，按 M1 交易和席位分级仓位结算</span>
              <template v-if="shadowScore">
                <span>结算 {{ shadowScore.matured_trades }} 笔 · 封存权重 {{ shadowScore.weighted_trades }} 笔 · 缺权重按 1.0x {{ shadowScore.fallback_unit_trades }} 笔</span>
                <span v-if="shadowScore.matured_trades">归一化净收益 {{ pct2Signed(shadowScore.cum_5bps) }} · 原始净收益 {{ pct2Signed(shadowScore.cum_5bps_raw) }} · 夏普 {{ shadowScore.sharpe_5bps.toFixed(2) }} · 回撤 {{ pct2Signed(shadowScore.max_drawdown_5bps) }}</span>
                <span v-else>待首笔平仓</span>
              </template>
              <span v-else>等待 M3 账本同步</span>
            </div>
          </div>
          <div v-if="brier && data.latest_signal.bayes_probability_overlay" class="stat-box p2c-score">
            <b>前瞻 Brier Score</b>
            <span>封存概率覆盖 {{ brier.eligible_trades }} / {{ brier.settled_m1_trades }} 笔已结算 M1</span>
            <span>恒定 0.50 {{ number(brier.scores.p50, 4) }} · 先验 {{ number(brier.scores.p_prior, 4) }}
              · 入场后验 {{ number(brier.scores.p_post_entry, 4) }}</span>
            <span v-if="c1Shadow && data.latest_signal.portfolio_risk_overlay">C1 影子已结算 {{ c1Shadow.matured_trades }} 笔 · {{ pct2Signed(c1Shadow.cum_5bps_raw) }}</span>
            <small class="muted-note">小样本阶段仅作只读概率参考，不替代 M1/M3 仓位。</small>
          </div>
          <div class="stat-strip">
            <div class="stat-box">
              <span class="sk">当前在途持仓（M1+M2合计）</span>
              <b class="sv">{{ allOpenPositions.length }} 笔</b>
            </div>
            <div class="stat-box">
              <span class="sk">开盘后迟交作废单</span>
              <b class="sv">{{ (m1Score?.late_invalid_rejected ?? 0) + (m2Score?.late_invalid_rejected ?? 0) }} 笔</b>
            </div>
            <div class="stat-box">
              <span class="sk">已锁定历史总期数</span>
              <b class="sv">{{ data.ledger_total_entries }} 期</b>
            </div>
          </div>

          <div class="sub-head-line">
            <h3 class="sub-h3">当前在途持仓明细（主策略 M1 与辅策略 M2 分开记账）</h3>
            <span class="muted-note">M1、M2 各自记录在途持仓。M3 复用 M1 的交易，前瞻结果单独列在上方。</span>
          </div>
          <div v-if="!allOpenPositions.length" class="empty-tip">当前无在途持仓。</div>
          <div v-else class="scroll-x">
            <table class="open-pos-table" data-testid="open-positions-table">
              <thead>
                <tr>
                  <th>所属策略</th>
                  <th>品种</th>
                  <th>锁定合约</th>
                  <th>方向</th>
                  <th>信号发出日</th>
                  <th>进场开盘价</th>
                  <th>持仓进度 / 最新收盘浮盈</th>
                  <th v-if="hasOpenProbabilities">动态胜率（先验→入场→当前）</th>
                  <th>收盘止损比例</th>
                  <th>收盘止损触发价</th>
                  <th>最长持有上限</th>
                  <th>盘前锁定时间</th>
                </tr>
              </thead>
              <tbody>
                <tr v-for="pos in allOpenPositions" :key="pos.strategyLabel + pos.instrument">
                  <td>
                    <span :class="['tier-badge', pos.tier === 'M1' ? 'm1' : 'm2']">
                      {{ pos.strategyLabel }}
                    </span>
                  </td>
                  <td class="cell-nowrap" data-testid="open-pos-inst"><b>{{ pos.name }}</b></td>
                  <td class="mono cell-nowrap">{{ pos.locked_contract }}</td>
                  <td class="cell-nowrap">
                    <span :class="['act-pill sm', pos.side === 'LONG' ? 'act-long' : 'act-short']">
                      {{ pos.side === 'LONG' ? '做多 LONG' : '做空 SHORT' }}
                    </span>
                  </td>
                  <td class="cell-nowrap">{{ pos.signal_date }} ({{ pos.session === 'evening' ? '晚盘后' : '早盘前' }})</td>
                  <td class="mono cell-nowrap">
                    {{ pos.entry_open_price ?? pos.entry_ref_price }}
                    <small v-if="pos.entry_date" class="muted">({{ pos.entry_date.slice(5) }})</small>
                  </td>
                  <td class="mono cell-nowrap">
                    <template v-if="pos.held_days != null">
                      <span>{{ pos.held_days }}/{{ pos.horizon_trading_days }} 日 · </span>
                      <b :class="(pos.unrealized_net5 ?? 0) >= 0 ? 'red' : 'green'">{{ pct2Signed(pos.unrealized_net5) }}</b>
                      <small v-if="pos.pending_state === 'EXIT_SIGNALED_WAIT_NEXT_OPEN'" class="muted">（已发平仓信号·待次日开盘）</small>
                    </template>
                    <span v-else class="muted">待开盘进场</span>
                  </td>
                  <td v-if="hasOpenProbabilities" class="cell-nowrap" data-testid="open-pos-prob">
                    <template v-if="pos.bayes_probability">
                      <span class="prob-inline">{{ probabilityText(pos.bayes_probability) }}</span>
                      <small v-if="pos.bayes_probability.posterior_trace.length" class="muted prob-date">
                        更新 {{ pos.bayes_probability.posterior_trace.at(-1)?.date }}
                      </small>
                    </template>
                    <span v-else class="muted">—</span>
                  </td>
                  <td class="mono cell-nowrap">-{{ pct1(pos.stop_pct) }}</td>
                  <td class="mono cell-nowrap">
                    <b>{{ pos.stop_close_price ?? '—' }}</b>
                    <small class="muted">（仅看收盘）</small>
                  </td>
                  <td class="cell-nowrap">{{ pos.horizon_trading_days }} 个交易日（{{ exitOpenSlotLabel(pos.instrument) }}）</td>
                  <td class="mono muted cell-nowrap">{{ fmtBjt(pos.sealed_at_bjt) }}</td>
                </tr>
              </tbody>
            </table>
          </div>

          <template v-if="allMaturedTrades.length">
            <div class="sub-head-line">
              <h3 class="sub-h3">已平仓结算交易明细（收盘后发出平仓信号 · 有夜盘品种当晚 21:00 夜盘开盘 / 无夜盘生猪和鸡蛋次日 09:00 早盘开盘成交 · 已扣 5 bps）</h3>
            </div>
            <div class="scroll-x">
              <table>
                <thead>
                  <tr>
                    <th>所属策略</th>
                    <th>品种 / 合约</th>
                    <th>方向</th>
                    <th>进场日 @ 开盘价</th>
                    <th>平仓信号触发日 / 原因与执行时点</th>
                    <th>实际平仓日 @ 开盘价</th>
                    <th>净收益 (扣5bps)</th>
                  </tr>
                </thead>
                <tbody>
                  <tr v-for="tr in allMaturedTrades" :key="tr.tier + tr.instrument + tr.entry_date">
                    <td class="cell-nowrap">
                      <span :class="['tier-badge', tr.tier === 'M1' ? 'm1' : 'm2']">{{ tr.strategyLabel }}</span>
                    </td>
                    <td class="cell-nowrap"><b>{{ INST_LABELS[tr.instrument] || tr.instrument }}</b> <span class="mono muted">{{ tr.contract }}</span></td>
                    <td class="cell-nowrap">
                      <span :class="['act-pill sm', tr.side > 0 ? 'act-long' : 'act-short']">
                        {{ tr.side > 0 ? '做多 LONG' : '做空 SHORT' }}
                      </span>
                    </td>
                    <td class="mono cell-nowrap">{{ tr.entry_date }} @ {{ tr.entry_price ?? '—' }}</td>
                    <td class="cell-nowrap">{{ tr.trigger_date ?? '—' }} · {{ exitReasonLabel(tr.exit_reason, tr.instrument) }}</td>
                    <td class="mono cell-nowrap">{{ tr.exit_date }} @ {{ tr.exit_price ?? '—' }}</td>
                    <td class="mono cell-nowrap"><b :class="tr.net5 >= 0 ? 'red' : 'green'">{{ pct2Signed(tr.net5) }}</b></td>
                  </tr>
                </tbody>
              </table>
            </div>
          </template>

          <h3 class="sub-h3">每日盘前锁定记录表（带防篡改指纹）</h3>
          <p class="desc">每个品种的 M3 标签显示当批封存的仓位倍数或观察状态。缺少 M3 数据的批次显示「未记录」。</p>
          <div class="scroll-x" data-testid="sealed-ledger">
            <table>
              <thead>
                <tr>
                  <th>信号日期</th>
                  <th>档次</th>
                  <th>锁定时刻 (BJT)</th>
                  <th v-for="inst in ledgerListed" :key="inst">{{ INST_LABELS[inst] }}（M1 / M2 / M3）</th>
                  <th>SHA-256 防伪码</th>
                </tr>
              </thead>
              <tbody>
                <tr v-for="row in pagedLedgerHistory" :key="row.signal_date + '-' + row.session">
                  <td class="mono cell-nowrap"><b>{{ row.signal_date }}</b></td>
                  <td class="cell-nowrap">{{ row.session === 'evening' ? '晚盘 20:05' : '早盘 08:45' }}</td>
                  <td class="mono cell-nowrap">{{ fmtBjt(row.sealed_at_bjt) }}</td>
                  <td v-for="inst in ledgerListed" :key="row.signal_date + row.session + inst">
                    <template v-if="row.m1[inst] || row.m2[inst]">
                    <span :class="['mini-tag', actionMeta(row.m1[inst]?.action).cls]">
                      主:{{ row.m1[inst]?.action === 'SKIP_NOISE' ? '观望' : row.m1[inst]?.action }}
                    </span>
                    <span :class="['mini-tag', m2ActionMeta(row.m2[inst]?.action).cls]">
                      辅:{{ row.m2[inst]?.action === 'SKIP_NOISE' ? '观望' : row.m2[inst]?.action }}
                    </span>
                    <span class="mini-tag m3-history">M3 {{ sealedM3Label(row.m1[inst]) }}</span>
                    </template>
                    <span v-else class="muted">—</span>
                  </td>
                  <td class="mono muted" :title="row.signal_dir_sha256sums">
                    {{ (row.signal_dir_sha256sums || '').slice(0, 12) }}…
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
          <div v-if="ledgerHistory.length > 0" class="pager" data-testid="ledger-pager">
            <el-pagination
              v-model:current-page="ledgerPage"
              :page-size="ledgerPageSize"
              :page-sizes="[5, 10, 20, 50]"
              :total="ledgerHistory.length"
              layout="total, sizes, prev, pager, next, jumper"
              background
              @size-change="changeLedgerPageSize"
            />
          </div>
        </template>

        <template v-else>
          <div class="stat-strip">
            <div class="stat-box">
              <span class="sk">研发验证区间</span>
              <b class="sv">{{ data.validation_baseline.window }}</b>
            </div>
            <div class="stat-box">
              <span class="sk">主策略 M1 笔数 / 胜率</span>
              <b class="sv">{{ data.validation_baseline.trades }} 笔 / {{ pct1(data.validation_baseline.win_rate) }}</b>
            </div>
            <div class="stat-box">
              <span class="sk">四品种等权净收益</span>
              <b class="sv red">{{ pct2Signed(data.validation_baseline.cum_net_return) }}</b>
            </div>
            <div class="stat-box">
              <span class="sk">年化夏普 / 最大回撤</span>
              <b class="sv">+{{ data.validation_baseline.sharpe.toFixed(2) }} / {{ pct2Signed(data.validation_baseline.max_drawdown) }}</b>
            </div>
            <div class="stat-box">
              <span class="sk">随机删掉 20% / 30% 交易</span>
              <b class="sv">1000次测试 100% 仍盈利</b>
            </div>
            <div class="stat-box">
              <span class="sk">对照同期死拿单边 95% 区间</span>
              <b class="sv">[{{ pct2Signed(data.validation_baseline.r2_ci95[0]) }}, {{ pct2Signed(data.validation_baseline.r2_ci95[1]) }}]</b>
            </div>
          </div>

          <div class="rule-list">
            <div class="rule-line">
              <span class="lab">四品种分项</span>
              <span>
                玻璃 FG <b class="red">{{ pct2Signed(data.validation_baseline.by_instrument.FG) }}</b> ·
                焦煤 JM <b class="red">{{ pct2Signed(data.validation_baseline.by_instrument.JM) }}</b> ·
                生猪 LH <b class="red">{{ pct2Signed(data.validation_baseline.by_instrument.LH) }}</b> ·
                纯碱 SA <b class="red">{{ pct2Signed(data.validation_baseline.by_instrument.SA) }}</b>
                <template v-if="data.validation_baseline.v03_exp_8var_r1_admission">
                  <br>鸡蛋 JD 的独立准入窗共 {{ data.validation_baseline.v03_exp_8var_r1_admission.JD.trades }} 笔，
                  M1 {{ pct2Signed(data.validation_baseline.v03_exp_8var_r1_admission.JD.net_5bps) }}，
                  M3 {{ pct2Signed(data.validation_baseline.v03_exp_8var_r1_admission.JD.m3_net_5bps) }}。
                </template>
                （已扣双边 {{ data.validation_baseline.friction_bps }} bps 滑点手续费，统一按次日开盘价成交计价）
              </span>
            </div>
            <div class="rule-line">
              <span class="lab">为什么只有 6 个月 27 笔？</span>
              <span>
                ① 免费公开的东方财富/金十接口最多只能回溯最近 6 个月带精确到秒发布时间的产业快讯；
                ② 策略宁缺毋滥，没有真实数字干货绝不出手（约 85%～95% 时间主动空仓），且持仓期间不重复加仓，4 个品种 × 123 个交易日严筛下来共 27 笔。正因样本还不够长，自 2026-12-01 起转入实盘前瞻盲测继续验证。
              </span>
            </div>
            <div class="rule-line">
              <span class="lab">为什么主 10 日、辅 5 日？</span>
              <span>
                实盘数据对照测出来的：库存增减、煤矿停产等真实供需变化传导到盘面走完一波通常要两周左右（主策略只拿 5 天胜率仅 52.4% 赚不到钱，拿 10 天胜率升至 74.1%、夏普 +3.90）；
                反过来，辅策略抓的是过度恐慌/狂热的情绪过头，5 天内修复完就失效了（拿 10 天反而回吐）。注意 10 天/5 天只是<b>最长持有上限</b>，中途收盘破止损或出反向大消息都会提前离场。
              </span>
            </div>
            <div class="rule-line">
              <span class="lab">前期踩坑淘汰</span>
              <span>已实测证伪并淘汰：纯 K 线指标、滞后基本面跨期月差（2025–2026 盲测失效）、新闻联播宏观文本（预警力接近瞎猜 AUC 0.40–0.43）、以及传统关键词统计（读不懂「虽…但…」转折句，方向判反率高达 57.4%）。</span>
            </div>
          </div>
        </template>
      </section>
    </template>
  </div>
</template>

<style scoped>
.corr-table { width: max-content; font-variant-numeric: tabular-nums; }
.corr-table td, .corr-table th { text-align: center; min-width: 3.2rem; }
.p2c-card-note { display: block; font-size: 12px; margin: 6px 0; line-height: 1.55; }
.p2c-score { margin: 12px 0; }

.m3-section { margin-top: 16px; padding-top: 16px; border-top: 1px solid var(--tv-border); scroll-margin-top: 16px; }
.m3-title { margin: 0 0 6px; font-size: 15px; }
.m3-link { color: var(--tv-blue); font-weight: 600; }
.seat-overlay { display: grid; align-content: start; gap: 6px; }
.seat-tier { justify-self: start; border-radius: 4px; padding: 3px 7px; background: var(--tv-surface); }
.seat-tier.RESONANCE_BOOST { color: #a84321; background: #fff0dc; }
.seat-tier.CONFLICT_TRIM, .seat-tier.UNLOAD_TRIM { color: #835200; background: #fff4d2; }
.seat-score-compare { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 250px), 1fr)); gap: 10px; margin-bottom: 12px; }
.seat-score-compare .stat-box { display: grid; gap: 4px; }
.seat-score-compare .m3-score { border-color: var(--tv-blue); }
.m3-history { color: var(--tv-blue); background: var(--tv-blue-bg); }
.ai-radar h1 { font-size: 26px; font-weight: 700; margin: 0 0 6px; }
.sub { color: var(--tv-text-secondary); margin: 0; font-size: 13.5px; }
.head-row { display: flex; justify-content: space-between; align-items: flex-start; gap: 16px; flex-wrap: wrap; margin-bottom: 14px; }

.seal-box { background: var(--tv-bg-card); border: 1px solid var(--tv-border); border-radius: 6px; padding: 10px 14px; font-size: 12.5px; }
.seal-top { display: flex; align-items: center; gap: 8px; margin-bottom: 4px; }
.proto-pill { background: var(--tv-blue-bg); color: var(--tv-blue); font-weight: 600; padding: 2px 8px; border-radius: 4px; font-size: 12px; }
.seal-status { font-weight: 600; font-size: 12px; }
.seal-status.ok { color: var(--tv-down); }
.seal-status.bad { color: var(--tv-up); }
.seal-meta { color: var(--tv-text-secondary); }

.disclaimer-banner {
  display: flex; align-items: center; gap: 10px; padding: 10px 14px; margin-bottom: 18px;
  background: var(--tv-warn-bg); border: 1px solid var(--tv-warn); border-radius: 6px;
  font-size: 12.5px; line-height: 1.5; color: var(--tv-text);
}
.disc-tag { background: var(--tv-warn); color: #fff; font-weight: 600; padding: 2px 8px; border-radius: 4px; white-space: nowrap; font-size: 12px; }

.loading { padding: 60px; text-align: center; color: var(--tv-text-secondary); }
.err { padding: 20px; background: var(--tv-up-bg); border: 1px solid var(--tv-up); border-radius: 6px; color: var(--tv-up); }

.section { background: var(--tv-bg-card); border: 1px solid var(--tv-border); border-radius: 6px; padding: 18px 20px; margin-bottom: 20px; }
.sec-head { display: flex; justify-content: space-between; align-items: flex-start; gap: 14px; flex-wrap: wrap; margin-bottom: 12px; }
.section h2 { font-size: 16px; margin: 0 0 4px; }
.section .desc { color: var(--tv-text-secondary); font-size: 12.5px; margin: 0 0 12px; line-height: 1.55; }
.sec-head .desc { margin-bottom: 0; }
.rule-chip { background: var(--tv-bg-inset); border: 1px solid var(--tv-border); border-radius: 4px; padding: 4px 10px; font-size: 12px; color: var(--tv-text-secondary); white-space: nowrap; }

.guide-box {
  background: var(--tv-bg-inset); border: 1px solid var(--tv-border); border-radius: 6px;
  padding: 12px 15px; margin-bottom: 14px; font-size: 12.5px; line-height: 1.65;
}
.m2-guide { margin-bottom: 12px; }
.guide-title { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; margin-bottom: 6px; font-size: 13.5px; }
.guide-list { margin: 0; padding-left: 18px; color: var(--tv-text-secondary); }
.guide-list li { margin: 3px 0; }
.guide-list b, .guide-p b { color: var(--tv-text); }
.guide-p { margin: 0; color: var(--tv-text-secondary); }

.tier-badge { display: inline-block; font-size: 12px; font-weight: 600; padding: 2px 8px; border-radius: 4px; white-space: nowrap; }
.tier-badge.m1 { background: var(--tv-blue-bg); color: var(--tv-blue); border: 1px solid var(--tv-blue); }
.tier-badge.m2 { background: var(--tv-warn-bg); color: var(--tv-warn); border: 1px solid var(--tv-warn); }
.tier-badge.m3 { background: var(--tv-blue); color: #fff; }
.tier-mini { display: inline-block; font-size: 11px; font-weight: 600; padding: 1px 6px; border-radius: 3px; white-space: nowrap; }
.tier-mini.m1 { background: var(--tv-blue-bg); color: var(--tv-blue); }
.tier-mini.m2 { background: var(--tv-warn-bg); color: var(--tv-warn); }

.sig-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(260px, 1fr)); gap: 14px; }
.sig-card { background: var(--tv-bg-inset); border: 1px solid var(--tv-border); border-radius: 6px; padding: 14px 16px; }
.sig-card-head { display: flex; justify-content: space-between; align-items: center; gap: 8px; margin-bottom: 8px; }
.inst-title { font-size: 15px; font-weight: 700; }

/* 中国期货红涨绿跌:做多红、做空绿 */
.act-pill { font-size: 12px; font-weight: 600; padding: 3px 9px; border-radius: 4px; white-space: nowrap; }
.act-pill.sm { padding: 2px 7px; font-size: 11.5px; }
.act-long { background: var(--tv-up-bg); color: var(--tv-up); border: 1px solid var(--tv-up); }
.act-short { background: var(--tv-down-bg); color: var(--tv-down); border: 1px solid var(--tv-down); }
.act-hold { background: var(--tv-blue-bg); color: var(--tv-blue); border: 1px solid var(--tv-blue); }
.act-guard { background: var(--tv-warn-bg); color: var(--tv-warn); border: 1px solid var(--tv-warn); }
.act-skip { background: var(--tv-bg-card); color: var(--tv-text-muted); border: 1px solid var(--tv-border); }

.contract-row { display: flex; align-items: center; gap: 8px; margin-bottom: 10px; flex-wrap: wrap; }
.locked-code { font-size: 20px; font-weight: 700; font-variant-numeric: tabular-nums; }
.roll-tag { font-size: 11.5px; padding: 2px 7px; border-radius: 4px; background: var(--tv-blue-bg); color: var(--tv-blue); }

.kv { display: flex; justify-content: space-between; align-items: baseline; padding: 4px 0; font-size: 12.5px; gap: 8px; }
.kv .k { color: var(--tv-text-secondary); white-space: nowrap; }
.kv .v { text-align: right; font-variant-numeric: tabular-nums; }
.stop-val { color: var(--tv-warn); }
.open-ref-box {
  margin-top: 8px; padding: 7px 9px; border-radius: 4px; font-size: 12px;
  background: var(--tv-bg-card); border: 1px dashed var(--tv-border);
  display: flex; align-items: center; flex-wrap: wrap; gap: 6px; font-variant-numeric: tabular-nums;
}
.m2-cross-hint { border-color: var(--tv-warn); color: var(--tv-text-secondary); }

.pos-summary-box {
  margin-top: 10px; padding: 11px 12px; border-radius: 6px;
  background: var(--tv-bg-card); border: 1px solid var(--tv-border);
  font-variant-numeric: tabular-nums;
}
.pos-summary-box.m2-open { margin-top: 8px; padding: 9px 10px; }
.pos-sum-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; flex-wrap: wrap; margin-bottom: 4px; }
.pos-sum-title { display: inline-flex; align-items: center; gap: 7px; font-size: 13.5px; color: var(--tv-text); }
.pos-dot { width: 9px; height: 9px; border-radius: 50%; display: inline-block; flex-shrink: 0; }
.pos-dot.red { background: var(--tv-up); }
.pos-dot.green { background: var(--tv-down); }
.pos-pnl-row { display: flex; align-items: baseline; gap: 8px; flex-wrap: wrap; margin: 4px 0 8px; }
.pos-pnl-big { font-size: 26px; font-weight: 700; line-height: 1.15; letter-spacing: -0.01em; }
.pos-pnl-mid { font-size: 18px; font-weight: 700; line-height: 1.2; }
.pos-pnl-note { font-size: 11.5px; color: var(--tv-text-muted); }
.pos-pnl-wait { font-size: 13px; font-weight: 600; color: var(--tv-text-secondary); }
.pos-pnl-wait.sm { font-size: 12px; }
.pos-kv-list { border-top: 1px solid var(--tv-border); padding-top: 6px; display: flex; flex-direction: column; gap: 3px; }
.pos-kv { display: flex; justify-content: space-between; align-items: baseline; gap: 10px; font-size: 12.5px; line-height: 1.45; }
.pos-kv .k { color: var(--tv-text-secondary); white-space: nowrap; }
.pos-kv .v { text-align: right; color: var(--tv-text); }

.m2-subbar { margin-top: 16px; padding-top: 16px; border-top: 1px solid var(--tv-border); }
.m2-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(260px, 1fr)); gap: 10px; }
.m2-item { background: var(--tv-bg-inset); border: 1px solid var(--tv-border); border-radius: 5px; padding: 10px 12px; font-size: 12.5px; }
.m2-row1 { display: flex; align-items: center; justify-content: space-between; gap: 8px; margin-bottom: 6px; }
.m2-row2 { display: flex; flex-wrap: wrap; gap: 10px; color: var(--tv-text-secondary); font-size: 12px; margin-top: 4px; }
.m2-row2 b { color: var(--tv-text); }

.scroll-x { overflow-x: auto; }
.pager { display: flex; justify-content: flex-end; flex-wrap: wrap; margin-top: 14px; }
table { width: 100%; border-collapse: collapse; font-size: 13px; }
th { text-align: left; color: var(--tv-text-secondary); font-weight: 500; padding: 9px 10px; border-bottom: 1px solid var(--tv-border); background: var(--tv-bg-inset); white-space: nowrap; }
td { padding: 10px; border-bottom: 1px solid var(--tv-border); vertical-align: middle; }
.open-pos-table th, .open-pos-table td { white-space: nowrap; padding: 9px 12px; }
.cell-nowrap { white-space: nowrap; }
.prob-inline { display: block; font-size: 12px; font-variant-numeric: tabular-nums; white-space: nowrap; }
.prob-date { display: block; font-size: 11px; margin-top: 2px; white-space: nowrap; }

.th-inst { display: flex; flex-direction: column; gap: 2px; white-space: nowrap; }
.meter-cell { min-width: 190px; }
.meter-label { display: flex; justify-content: space-between; gap: 8px; font-size: 12px; margin-bottom: 5px; font-variant-numeric: tabular-nums; }
.meter-track { height: 7px; background: var(--tv-bg-inset); border-radius: 4px; overflow: hidden; border: 1px solid var(--tv-border); }
.meter-fill { display: block; height: 100%; border-radius: 4px; }
.meter-fill.low { background: var(--tv-down); }
.meter-fill.mid { background: var(--tv-blue); }
.meter-fill.high { background: var(--tv-warn); }

.cushion-pill { display: inline-block; font-size: 12px; padding: 3px 9px; border-radius: 4px; white-space: nowrap; font-weight: 600; }
.cushion-floor, .cushion-ceil { background: var(--tv-warn-bg); color: var(--tv-warn); border: 1px solid var(--tv-warn); }
.cushion-low { background: var(--tv-down-bg); color: var(--tv-down); }
.cushion-high { background: var(--tv-warn-bg); color: var(--tv-warn); }
.cushion-mid { background: var(--tv-bg-inset); color: var(--tv-text-secondary); }

.z-cell { min-width: 240px; }
.z-desc { font-size: 11.5px; }
.z-track { position: relative; height: 8px; background: var(--tv-bg-inset); border-radius: 4px; border: 1px solid var(--tv-border); overflow: hidden; }
.z-midline { position: absolute; left: 50%; top: 0; bottom: 0; width: 1px; background: var(--tv-text-muted); }
.z-bar { position: absolute; top: 0; bottom: 0; }
.z-bar.pos { background: var(--tv-up); }
.z-bar.neg { background: var(--tv-down); }

.filter-group { display: flex; gap: 10px; flex-wrap: wrap; }
.seg-bar { display: inline-flex; border: 1px solid var(--tv-border); border-radius: 5px; overflow: hidden; }
.seg-btn { padding: 5px 12px; font-size: 12.5px; cursor: pointer; border: 0; background: var(--tv-bg-inset); color: var(--tv-text-secondary); white-space: nowrap; }
.seg-btn + .seg-btn { border-left: 1px solid var(--tv-border); }
.seg-btn.on { background: var(--tv-blue); color: #fff; font-weight: 600; }

.news-list { display: flex; flex-direction: column; gap: 10px; }
.news-card { background: var(--tv-bg-inset); border: 1px solid var(--tv-border); border-radius: 6px; padding: 12px 15px; }
.news-meta { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; margin-bottom: 6px; font-size: 12px; }
.inst-tag { font-weight: 700; padding: 2px 8px; border-radius: 4px; background: var(--tv-bg-card); border: 1px solid var(--tv-border); }
.f-pill { font-weight: 600; padding: 2px 8px; border-radius: 4px; }
.f-bull2, .f-bull1 { background: var(--tv-up-bg); color: var(--tv-up); }
.f-bear2, .f-bear1 { background: var(--tv-down-bg); color: var(--tv-down); }
.f-flat { background: var(--tv-bg-card); color: var(--tv-text-muted); }
.e-pill { padding: 2px 8px; border-radius: 4px; background: var(--tv-blue-bg); color: var(--tv-blue); font-weight: 600; }
.muted-pill { background: var(--tv-bg-card); color: var(--tv-text-muted); font-weight: 400; }
.t-pill { padding: 2px 8px; border-radius: 4px; background: var(--tv-warn-bg); color: var(--tv-warn); font-weight: 600; }
.c-pill { padding: 2px 8px; border-radius: 4px; background: var(--tv-bg-card); border: 1px solid var(--tv-border); color: var(--tv-text-secondary); }
.news-src { margin-left: auto; color: var(--tv-text-muted); font-variant-numeric: tabular-nums; }
.news-title { font-size: 14px; margin: 0 0 5px; line-height: 1.45; }
.news-body { font-size: 13px; color: var(--tv-text-secondary); margin: 0; line-height: 1.6; }

.tabbar { display: flex; margin-bottom: 16px; border-bottom: 2px solid var(--tv-border); gap: 4px; flex-wrap: wrap; }
.tab { padding: 8px 16px; cursor: pointer; color: var(--tv-text-secondary); border-bottom: 2px solid transparent; margin-bottom: -2px; font-size: 13.5px; }
.tab.on { color: var(--tv-blue); border-color: var(--tv-blue); font-weight: 600; }

.stat-strip { display: grid; grid-template-columns: repeat(auto-fit, minmax(180px, 1fr)); gap: 10px; margin-bottom: 16px; }
.stat-box { background: var(--tv-bg-inset); border: 1px solid var(--tv-border); border-radius: 5px; padding: 10px 12px; display: flex; flex-direction: column; gap: 4px; }
.sk { font-size: 12px; color: var(--tv-text-secondary); }
.sv { font-size: 15px; font-variant-numeric: tabular-nums; }

.sub-head-line { display: flex; align-items: baseline; justify-content: space-between; gap: 12px; flex-wrap: wrap; margin: 16px 0 8px; }
.sub-head-line .sub-h3 { margin: 0; }
.sub-h3 { font-size: 14px; margin: 16px 0 8px; }
.muted-note { font-size: 12px; color: var(--tv-text-secondary); }
.mini-tag { display: inline-block; font-size: 11px; padding: 1px 6px; border-radius: 3px; margin-right: 4px; white-space: nowrap; }
.empty-tip { padding: 20px; text-align: center; color: var(--tv-text-muted); font-size: 13px; background: var(--tv-bg-inset); border-radius: 5px; }

.rule-list { display: flex; flex-direction: column; }
.rule-line { padding: 9px 0; border-bottom: 1px dashed var(--tv-border); display: flex; gap: 14px; font-size: 13px; line-height: 1.6; }
.rule-line .lab { color: var(--tv-text-secondary); width: 150px; flex-shrink: 0; font-weight: 600; }

.red { color: var(--tv-up); }
.green { color: var(--tv-down); }
.warn { color: var(--tv-warn); }
.gray, .muted { color: var(--tv-text-muted); }
.mono { font-variant-numeric: tabular-nums; font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; }
</style>
