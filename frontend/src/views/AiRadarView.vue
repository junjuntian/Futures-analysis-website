<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { failureHint } from '../fetch-hint'

/**
 * 产业 AI 雷达页(V03-LIVE-P2)。
 *
 * 只读渲染 `/smart-money/v03_ai_radar.json`(由本机 WSL 4B 大模型语义提取 + 六维风控引擎
 * 每日 08:45 / 20:05 封存后只读同步至 nginx 静态目录),前端不做任何策略重算。
 */

type InstCode = 'FG' | 'JM' | 'LH' | 'SA'
const INSTRUMENTS: InstCode[] = ['FG', 'JM', 'LH', 'SA']
const INST_LABELS: Record<InstCode, string> = {
  FG: '玻璃 FG',
  JM: '焦煤 JM',
  LH: '生猪 LH',
  SA: '纯碱 SA'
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

interface OpenPositionItem {
  instrument: InstCode
  name: string
  signal_date: string
  session: string
  side: 'LONG' | 'SHORT'
  locked_contract: string
  entry_ref_price: number
  stop_pct: number
  stop_close_price: number | null
  horizon_trading_days: number
  sealed_at_bjt: string
}

interface MaturedTradeItem {
  signal_date: string
  session: string
  entry_date: string
  exit_date: string
  instrument: InstCode
  contract: string
  side: number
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
  trades_sample: MaturedTradeItem[]
}

interface LedgerSummaryItem {
  signal_date: string
  session: string
  sealed_at_bjt: string
  protocol_version: string
  signal_dir_sha256sums: string
  m1: Record<InstCode, { action: string; locked_contract: string; score: number; stop_pct_close_only: number }>
  m2: Record<InstCode, { action: string; locked_contract: string; score: number; stop_pct_close_only: number }>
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
    strategies: Record<string, Record<InstCode, StrategySignalItem>>
    labeled_items: LabeledNewsItem[]
  }
  open_positions: Record<string, OpenPositionItem[]>
  forward_score: {
    start_date: string
    trading_days_available: number
    strategies: Record<string, ForwardStrategyScore>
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
    by_instrument: Record<InstCode, number>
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
const ledgerTab = ref<'forward' | 'baseline'>('forward')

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

const m1Map = computed(() => data.value?.latest_signal.strategies[M1_KEY] ?? ({} as Record<InstCode, StrategySignalItem>))
const m2Map = computed(() => data.value?.latest_signal.strategies[M2_KEY] ?? ({} as Record<InstCode, StrategySignalItem>))

const m1OpenByInst = computed(() => {
  const list = data.value?.open_positions[M1_KEY] ?? []
  return Object.fromEntries(list.map((x) => [x.instrument, x])) as Partial<Record<InstCode, OpenPositionItem>>
})
const m2OpenByInst = computed(() => {
  const list = data.value?.open_positions[M2_KEY] ?? []
  return Object.fromEntries(list.map((x) => [x.instrument, x])) as Partial<Record<InstCode, OpenPositionItem>>
})

const allOpenPositions = computed(() => {
  const m1 = (data.value?.open_positions[M1_KEY] ?? []).map((p) => ({ ...p, strategyLabel: 'M1 硬事实趋势(10日)' }))
  const m2 = (data.value?.open_positions[M2_KEY] ?? []).map((p) => ({ ...p, strategyLabel: 'M2 情绪反转(5日)' }))
  return [...m1, ...m2]
})

const isSealedTimely = computed(() => {
  const s = data.value?.latest_signal
  if (!s?.sealed_at_bjt || !s?.seal_deadline_bjt) return true
  return s.sealed_at_bjt <= s.seal_deadline_bjt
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

const m1Score = computed(() => data.value?.forward_score?.strategies[M1_KEY] ?? null)
const m2Score = computed(() => data.value?.forward_score?.strategies[M2_KEY] ?? null)

function actionMeta(action: string | undefined): { label: string; cls: string } {
  switch (action) {
    case 'LONG':
      return { label: '顺势做多 LONG', cls: 'act-long' }
    case 'SHORT':
      return { label: '顺势做空 SHORT', cls: 'act-short' }
    case 'HOLD_LOCKED':
      return { label: '锁仓持有 HOLD', cls: 'act-hold' }
    case 'SKIP_FLOOR_GUARD':
      return { label: '双地板拦截禁空', cls: 'act-guard' }
    case 'SKIP_CEILING_GUARD':
      return { label: '双山顶拦截禁多', cls: 'act-guard' }
    case 'SKIP_SEASONAL_MISMATCH':
      return { label: '季节性背离拦截', cls: 'act-guard' }
    default:
      return { label: '噪音观望 SKIP', cls: 'act-skip' }
  }
}

function m2ActionMeta(action: string | undefined): { label: string; cls: string } {
  if (action === 'LONG') return { label: '恐慌逆向做多 LONG', cls: 'act-long' }
  if (action === 'SHORT') return { label: '狂热逆向做空 SHORT', cls: 'act-short' }
  return actionMeta(action)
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

function zText(z: number | null | undefined): string {
  if (z === null || z === undefined || !Number.isFinite(z)) return '—'
  return `${z >= 0 ? '+' : ''}${z.toFixed(2)}σ`
}

function safetyCushionStatus(item: StrategySignalItem | undefined): { text: string; cls: string } {
  if (!item) return { text: '—', cls: '' }
  if (item.pos60 <= 0.15 && item.fund_bull_pct <= 0.15) {
    return { text: '双地板保护 · 禁一般追空', cls: 'cushion-floor' }
  }
  if (item.pos60 >= 0.85 && item.fund_bull_pct >= 0.85) {
    return { text: '双山顶保护 · 禁一般追多', cls: 'cushion-ceil' }
  }
  if (item.pos60 <= 0.15) return { text: '价格处 60 日地板区(≤15%)', cls: 'cushion-low' }
  if (item.fund_bull_pct <= 0.15) return { text: '景气处 52 周低谷(≤15%)', cls: 'cushion-low' }
  if (item.pos60 >= 0.85 || item.fund_bull_pct >= 0.85) return { text: '单侧高位区(≥85%)', cls: 'cushion-high' }
  return { text: '常态区间 · 无极值门禁', cls: 'cushion-mid' }
}

function seasonalNote(z: number | undefined): { text: string; cls: string } {
  if (z === undefined || !Number.isFinite(z)) return { text: '—', cls: '' }
  if (z >= 0.75) return { text: '好于往年同期(超季节性去库/弱累库)', cls: 'red' }
  if (z <= -0.75) return { text: '弱于往年同期(超季节性累库/慢去库)', cls: 'green' }
  return { text: '符合历年同月季节性分布', cls: 'gray' }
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
  if (f === 1) return { text: '偏多 +1', cls: 'f-bull1' }
  if (f <= -2) return { text: '强利空 -2', cls: 'f-bear2' }
  if (f === -1) return { text: '偏空 -1', cls: 'f-bear1' }
  return { text: '中性 0', cls: 'f-flat' }
}

function sourceLabel(src: string): string {
  if (src.includes('eastmoney')) return '东财期货 TIER-1'
  if (src.includes('jin10')) return '金十核心快讯'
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
          一线产业硬事实 4B 语义提取（消解中文转折）+ 六维基本面/季节性风控 + 收盘价 ≤5% 硬封顶止损
        </p>
      </div>
      <div v-if="data" class="seal-box">
        <div class="seal-top">
          <span class="proto-pill">{{ data.protocol_version }}</span>
          <span :class="['seal-status', isSealedTimely ? 'ok' : 'bad']">
            {{ isSealedTimely ? '✓ 盘前合规封存' : '✗ 逾期封存作废' }}
          </span>
        </div>
        <div class="seal-meta">
          信号日 <b>{{ data.latest_signal.signal_date }}</b>
          （{{ data.latest_signal.session === 'evening' ? '晚盘主档 20:05' : '早盘档 08:45' }}）·
          封存 {{ fmtBjt(data.latest_signal.sealed_at_bjt) }} ·
          指纹 <code>{{ (data.latest_signal.archive_sha256sums_hash || '').slice(0, 12) }}</code>
        </div>
      </div>
    </div>

    <div v-if="loading" class="loading">正在加载 V03 产业 AI 雷达数据…</div>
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
            <h2>一、每日盘前信号与收盘止损看板</h2>
            <p class="desc">
              主策略 <b>M1（10日硬事实基本面趋势）</b>：<code>|F_dedup| ≥ 1.0</code> 且通过六维安全垫顺向开仓；止损<b>只看每日日线收盘价</b>（忽略盘中插针洗盘），硬封顶绝不超过 <b>5.00%</b>。
            </p>
          </div>
          <span class="rule-chip">换月保护：距交割 ≥ 2 个自然月</span>
        </div>

        <div class="sig-grid">
          <div v-for="inst in INSTRUMENTS" :key="inst" class="sig-card">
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
                已换月 · 避开 {{ m1Map[inst]?.raw_top_contract }}
              </span>
            </div>

            <div class="kv">
              <span class="k">硬事实净分 F_dedup</span>
              <b :class="['v', (m1Map[inst]?.score ?? 0) > 0 ? 'red' : (m1Map[inst]?.score ?? 0) < 0 ? 'green' : '']">
                {{ (m1Map[inst]?.score ?? 0) > 0 ? '+' : '' }}{{ (m1Map[inst]?.score ?? 0).toFixed(2) }}
                <small class="muted">（{{ m1Map[inst]?.n_fresh_clusters ?? 0 }} 独立簇 / {{ m1Map[inst]?.n_items ?? 0 }} 条）</small>
              </b>
            </div>

            <div class="kv">
              <span class="k">收盘止损幅度（≤5%封顶）</span>
              <b class="v stop-val">-{{ pct1(m1Map[inst]?.stop_pct_close_only) }}（仅看收盘）</b>
            </div>

            <div v-if="m1OpenByInst[inst]" class="open-ref-box">
              <span>在途参考 @{{ m1OpenByInst[inst]!.entry_ref_price }}</span>
              <span>→ 收盘{{ m1OpenByInst[inst]!.side === 'LONG' ? '跌破' : '涨破' }} <b>{{ m1OpenByInst[inst]!.stop_close_price }}</b> 平仓</span>
              <span>· 最长 {{ m1OpenByInst[inst]!.horizon_trading_days }} 日</span>
            </div>
            <div v-else class="kv">
              <span class="k">持有上限</span>
              <span class="v muted">最长 {{ m1Map[inst]?.horizon_trading_days ?? 10 }} 个交易日</span>
            </div>
          </div>
        </div>

        <!-- 辅策略 M2 副栏 -->
        <div class="m2-subbar">
          <div class="m2-head">
            <span class="m2-badge">辅策略 M2 · 5日极端情绪反转</span>
            <span class="m2-note">当同日媒体情绪拥挤和 <code>|C_sum| ≥ 2</code> 时逆向开仓（恐慌抄底 / 狂热摸顶），最长持有 5 个交易日</span>
          </div>
          <div class="m2-grid">
            <div v-for="inst in INSTRUMENTS" :key="'m2-' + inst" class="m2-item">
              <div class="m2-row1">
                <b>{{ INST_LABELS[inst] }}</b>
                <span class="mono">{{ m2Map[inst]?.locked_contract || '—' }}</span>
                <span :class="['act-pill sm', m2ActionMeta(m2Map[inst]?.action).cls]">
                  {{ m2ActionMeta(m2Map[inst]?.action).label }}
                </span>
              </div>
              <div class="m2-row2">
                <span>情绪分 C_sum：<b>{{ (m2Map[inst]?.score ?? 0) > 0 ? '+' : '' }}{{ m2Map[inst]?.score ?? 0 }}</b></span>
                <span>收盘止损：<b>-{{ pct1(m2Map[inst]?.stop_pct_close_only) }}</b></span>
                <span v-if="m2OpenByInst[inst]" class="red">
                  在途 @{{ m2OpenByInst[inst]!.entry_ref_price }}（破 {{ m2OpenByInst[inst]!.stop_close_price }} 止损）
                </span>
              </div>
            </div>
          </div>
        </div>
      </section>

      <!-- 板块 2：四品种三维估值与季节性温度计 -->
      <section class="section">
        <h2>二、四品种三维估值与季节性温度计</h2>
        <p class="desc">
          即使当日无开仓信号，也可每日速览各品种所处的 <b>60日价格位置</b>、<b>三禾52周产业利润/库存景气分位</b> 与 <b>历年同月库存季节性预期差</b>（双地板 ≤15% 禁追空，双山顶 ≥85% 禁追多）。
        </p>

        <div class="scroll-x">
          <table class="thermo-table">
            <thead>
              <tr>
                <th>品种 / 锁定合约</th>
                <th>60日价格分位 (pos60)</th>
                <th>三禾52周景气分位 (fund_bull_pct)</th>
                <th>双安全垫状态</th>
                <th>库存季节性预期差 (inv_surprise_z)</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="inst in INSTRUMENTS" :key="'th-' + inst">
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
                    <span class="muted">地板15% / 山顶85%</span>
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
                    <span class="muted">三禾利润/去库景气</span>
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
            <h2>三、4B 大模型消解转折的一线产业硬事实流</h2>
            <p class="desc">
              本机 <code>Qwen3.5-4B</code> LoRA 离线语义打标：识别中文「虽…但…/阶段性而非反转」转折结构（<code>t=1</code>），剥离复读水文，只提取含量化库存/开工/停产/现货调价的一线硬事实（<code>e=1</code>）。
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
                仅硬事实 e=1 ({{ hardFactCount }})
              </button>
              <button
                type="button"
                :class="['seg-btn', { on: !onlyHardFacts }]"
                data-testid="btn-all-items"
                @click="onlyHardFacts = false"
              >
                全部快讯 ({{ data.latest_signal.labeled_items.length }})
              </button>
            </div>
            <div class="seg-bar">
              <button
                v-for="code in (['ALL', ...INSTRUMENTS] as const)"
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
          <article v-for="item in filteredItems" :key="item.id" class="news-card">
            <div class="news-meta">
              <span class="inst-tag">{{ INST_LABELS[item.inst] || item.inst }}</span>
              <span :class="['f-pill', fBadge(item.f).cls]">{{ fBadge(item.f).text }}</span>
              <span v-if="item.e === 1" class="e-pill">📊 一线硬事实 (e=1)</span>
              <span v-else class="e-pill muted-pill">观点/宏观 (e=0)</span>
              <span v-if="item.t === 1" class="t-pill">⚡ 中文转折已消解 (t=1)</span>
              <span v-if="item.c !== 0" class="c-pill">
                情绪拥挤 c={{ item.c > 0 ? `+${item.c}` : item.c }}
              </span>
              <span class="news-src">{{ sourceLabel(item.source) }} · {{ item.published_at_bjt }}</span>
            </div>
            <h3 class="news-title">{{ item.title }}</h3>
            <p class="news-body">{{ item.text }}</p>
          </article>
        </div>
      </section>

      <!-- 板块 4：零后视镜纸面盲测跟踪账本 -->
      <section class="section">
        <div class="tabbar">
          <div :class="['tab', { on: ledgerTab === 'forward' }]" @click="ledgerTab = 'forward'">
            四、零后视镜前瞻盲测账本（{{ data.validation_baseline.forward_blind_start }} 起）
          </div>
          <div :class="['tab', { on: ledgerTab === 'baseline' }]" @click="ledgerTab = 'baseline'">
            研发期历史验证基准与六维规则（{{ data.validation_baseline.window }}）
          </div>
        </div>

        <template v-if="ledgerTab === 'forward'">
          <div class="stat-strip">
            <div class="stat-box">
              <span class="sk">当前在途锁仓</span>
              <b class="sv">{{ allOpenPositions.length }} 笔</b>
            </div>
            <div class="stat-box">
              <span class="sk">M1 已到期结算</span>
              <b class="sv">{{ m1Score?.matured_trades ?? 0 }} 笔</b>
            </div>
            <div class="stat-box">
              <span class="sk">M1 前瞻净收益(扣5bps)</span>
              <b :class="['sv', (m1Score?.cum_5bps ?? 0) > 0 ? 'red' : (m1Score?.cum_5bps ?? 0) < 0 ? 'green' : '']">
                {{ m1Score && m1Score.matured_trades > 0 ? pct2Signed(m1Score.cum_5bps) : '待首笔到期' }}
              </b>
            </div>
            <div class="stat-box">
              <span class="sk">M2 已到期 / 净收益</span>
              <b class="sv">
                {{ m2Score?.matured_trades ?? 0 }} 笔 /
                {{ m2Score && m2Score.matured_trades > 0 ? pct2Signed(m2Score.cum_5bps) : '待首笔到期' }}
              </b>
            </div>
            <div class="stat-box">
              <span class="sk">超时迟交废单拦截</span>
              <b class="sv">{{ (m1Score?.late_invalid_rejected ?? 0) + (m2Score?.late_invalid_rejected ?? 0) }} 笔</b>
            </div>
            <div class="stat-box">
              <span class="sk">不可变封存总期数</span>
              <b class="sv">{{ data.ledger_total_entries }} 期</b>
            </div>
          </div>

          <h3 class="sub-h3">当前在途锁仓明细（open_positions_ledger）</h3>
          <div v-if="!allOpenPositions.length" class="empty-tip">当前无在途持仓。</div>
          <div v-else class="scroll-x">
            <table>
              <thead>
                <tr>
                  <th>策略</th>
                  <th>品种</th>
                  <th>锁定合约</th>
                  <th>方向</th>
                  <th>信号封存日</th>
                  <th>进场参考价</th>
                  <th>收盘止损比例</th>
                  <th>收盘止损触发价</th>
                  <th>最长持有</th>
                  <th>封存时间戳</th>
                </tr>
              </thead>
              <tbody>
                <tr v-for="pos in allOpenPositions" :key="pos.strategyLabel + pos.instrument">
                  <td>{{ pos.strategyLabel }}</td>
                  <td><b>{{ pos.name }}</b></td>
                  <td class="mono">{{ pos.locked_contract }}</td>
                  <td>
                    <span :class="['act-pill sm', pos.side === 'LONG' ? 'act-long' : 'act-short']">
                      {{ pos.side === 'LONG' ? '做多 LONG' : '做空 SHORT' }}
                    </span>
                  </td>
                  <td>{{ pos.signal_date }} ({{ pos.session }})</td>
                  <td class="mono">{{ pos.entry_ref_price }}</td>
                  <td class="mono">-{{ pct1(pos.stop_pct) }}</td>
                  <td class="mono">
                    <b>{{ pos.stop_close_price ?? '—' }}</b>
                    <small class="muted">（仅收盘）</small>
                  </td>
                  <td>{{ pos.horizon_trading_days }} 交易日</td>
                  <td class="mono muted">{{ fmtBjt(pos.sealed_at_bjt) }}</td>
                </tr>
              </tbody>
            </table>
          </div>

          <h3 class="sub-h3">不可变信号封存流水账（signal_ledger.jsonl · SHA-256 防篡改）</h3>
          <div class="scroll-x">
            <table>
              <thead>
                <tr>
                  <th>信号日期</th>
                  <th>档次</th>
                  <th>封存时刻 (BJT)</th>
                  <th>玻璃 FG (M1 / M2)</th>
                  <th>焦煤 JM (M1 / M2)</th>
                  <th>生猪 LH (M1 / M2)</th>
                  <th>纯碱 SA (M1 / M2)</th>
                  <th>SHA-256 指纹</th>
                </tr>
              </thead>
              <tbody>
                <tr v-for="row in data.ledger_history" :key="row.signal_date + '-' + row.session">
                  <td class="mono"><b>{{ row.signal_date }}</b></td>
                  <td>{{ row.session === 'evening' ? '晚盘 20:05' : '早盘 08:45' }}</td>
                  <td class="mono">{{ fmtBjt(row.sealed_at_bjt) }}</td>
                  <td v-for="inst in INSTRUMENTS" :key="row.signal_date + row.session + inst">
                    <span :class="['mini-tag', actionMeta(row.m1[inst]?.action).cls]">
                      M1:{{ row.m1[inst]?.action === 'SKIP_NOISE' ? '观望' : row.m1[inst]?.action }}
                    </span>
                    <span :class="['mini-tag', actionMeta(row.m2[inst]?.action).cls]">
                      M2:{{ row.m2[inst]?.action === 'SKIP_NOISE' ? '观望' : row.m2[inst]?.action }}
                    </span>
                  </td>
                  <td class="mono muted" :title="row.signal_dir_sha256sums">
                    {{ (row.signal_dir_sha256sums || '').slice(0, 12) }}…
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
        </template>

        <template v-else>
          <div class="stat-strip">
            <div class="stat-box">
              <span class="sk">研发验证区间</span>
              <b class="sv">{{ data.validation_baseline.window }}</b>
            </div>
            <div class="stat-box">
              <span class="sk">M1 非重叠笔数 / 胜率</span>
              <b class="sv">{{ data.validation_baseline.trades }} 笔 / {{ pct1(data.validation_baseline.win_rate) }}</b>
            </div>
            <div class="stat-box">
              <span class="sk">1/4 等权组合净收益</span>
              <b class="sv red">{{ pct2Signed(data.validation_baseline.cum_net_return) }}</b>
            </div>
            <div class="stat-box">
              <span class="sk">年化夏普 / 最大回撤</span>
              <b class="sv">+{{ data.validation_baseline.sharpe.toFixed(2) }} / {{ pct2Signed(data.validation_baseline.max_drawdown) }}</b>
            </div>
            <div class="stat-box">
              <span class="sk">R1 随机丢弃 20% / 30%</span>
              <b class="sv">100% 盈利 (P10 夏普 {{ data.validation_baseline.r1_drop20.sharpe_p10 }} / {{ data.validation_baseline.r1_drop30.sharpe_p10 }})</b>
            </div>
            <div class="stat-box">
              <span class="sk">R2 对照最优全天候 95% CI</span>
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
                （扣双边 {{ data.validation_baseline.friction_bps }} bps 摩擦，最严次日开盘成交口径）
              </span>
            </div>
            <div class="rule-line">
              <span class="lab">证伪结论</span>
              <span>已实证淘汰纯 K 线技术指标、静态滞后基本面跨期月差（2025–2026 终测失效）、宏观联播文本（AUC 0.40–0.43）及纯正则关键词计数（中文转折句失真率 57.4%）。</span>
            </div>
            <div class="rule-line">
              <span class="lab">时间守卫</span>
              <span>有夜盘品种（FG/JM/SA）必须在 T 日 20:50:00 BJT（21:00 夜盘开盘前）完成封存；无夜盘生猪早盘档须在 08:50:00 BJT 前封存，逾期自动判 LATE_INVALID 剔除。</span>
            </div>
            <div class="rule-line">
              <span class="lab">风控退出</span>
              <span>开仓锁定 <code>stop_pct = min(max(2.0 × ATR14_pct, 1.20%), 5.00%)</code>，仅检查每日日线收盘价（忽略盘中插针）；收盘破止损或出现反向强硬事实（<code>side × F_dedup ≤ -2.0</code>）次日开盘离场。</span>
            </div>
          </div>
        </template>
      </section>
    </template>
  </div>
</template>

<style scoped>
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
.sec-head { display: flex; justify-content: space-between; align-items: flex-start; gap: 14px; flex-wrap: wrap; margin-bottom: 14px; }
.section h2 { font-size: 16px; margin: 0 0 4px; }
.section .desc { color: var(--tv-text-secondary); font-size: 12.5px; margin: 0 0 12px; line-height: 1.55; }
.sec-head .desc { margin-bottom: 0; }
.rule-chip { background: var(--tv-bg-inset); border: 1px solid var(--tv-border); border-radius: 4px; padding: 4px 10px; font-size: 12px; color: var(--tv-text-secondary); white-space: nowrap; }

.sig-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(255px, 1fr)); gap: 14px; }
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
.kv .k { color: var(--tv-text-secondary); }
.kv .v { text-align: right; font-variant-numeric: tabular-nums; }
.stop-val { color: var(--tv-warn); }
.open-ref-box {
  margin-top: 6px; padding: 6px 9px; border-radius: 4px; font-size: 12px;
  background: var(--tv-bg-card); border: 1px dashed var(--tv-border);
  display: flex; flex-wrap: wrap; gap: 6px; font-variant-numeric: tabular-nums;
}

.m2-subbar { margin-top: 14px; padding-top: 14px; border-top: 1px solid var(--tv-border); }
.m2-head { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; margin-bottom: 10px; }
.m2-badge { background: var(--tv-bg-inset); border: 1px solid var(--tv-border); font-weight: 600; font-size: 12.5px; padding: 3px 10px; border-radius: 4px; }
.m2-note { font-size: 12px; color: var(--tv-text-secondary); }
.m2-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(255px, 1fr)); gap: 10px; }
.m2-item { background: var(--tv-bg-inset); border: 1px solid var(--tv-border); border-radius: 5px; padding: 10px 12px; font-size: 12.5px; }
.m2-row1 { display: flex; align-items: center; justify-content: space-between; gap: 8px; margin-bottom: 6px; }
.m2-row2 { display: flex; flex-wrap: wrap; gap: 10px; color: var(--tv-text-secondary); font-size: 12px; }

.scroll-x { overflow-x: auto; }
table { width: 100%; border-collapse: collapse; font-size: 13px; }
th { text-align: left; color: var(--tv-text-secondary); font-weight: 500; padding: 9px 10px; border-bottom: 1px solid var(--tv-border); background: var(--tv-bg-inset); white-space: nowrap; }
td { padding: 10px; border-bottom: 1px solid var(--tv-border); vertical-align: middle; }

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

.sub-h3 { font-size: 14px; margin: 16px 0 8px; }
.mini-tag { display: inline-block; font-size: 11px; padding: 1px 6px; border-radius: 3px; margin-right: 4px; white-space: nowrap; }
.empty-tip { padding: 20px; text-align: center; color: var(--tv-text-muted); font-size: 13px; background: var(--tv-bg-inset); border-radius: 5px; }

.rule-list { display: flex; flex-direction: column; }
.rule-line { padding: 8px 0; border-bottom: 1px dashed var(--tv-border); display: flex; gap: 14px; font-size: 13px; line-height: 1.55; }
.rule-line .lab { color: var(--tv-text-secondary); width: 90px; flex-shrink: 0; font-weight: 600; }

.red { color: var(--tv-up); }
.green { color: var(--tv-down); }
.warn { color: var(--tv-warn); }
.gray, .muted { color: var(--tv-text-muted); }
.mono { font-variant-numeric: tabular-nums; font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; }
</style>
