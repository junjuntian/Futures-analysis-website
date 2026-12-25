/**
 * 套利监控 V04–V05 零前视研究风控护栏（DEC-269 / DEC-270 · 2026-12-10）。
 *
 * 全部规则均源自 `V04-ARB-DEEP-R1`（133/133 OK）与 V05 五方向及方案 3 终审收官实证
 * （全项目 447/447 OK，详见 docs/V04_ARB_RESEARCH_SUMMARY.md）。抽成纯函数独立模块以保证
 * 100% 单测覆盖，且**绝不改写**既有 ⚡ 进场触发与 ✓ 合格门逻辑，仅作只读风控与防呆警示层。
 */

import type { SpreadMonitorItem } from './api'

export type PoolTier = 'WATCH_ONLY' | 'REJECT' | 'UNKNOWN'

export interface PoolResearchMeta {
  pool: string
  tier: PoolTier
  badge: string
  shortStat: string
  detail: string
}

export type RollRegime =
  | 'SAME_CYCLE_ROLLABLE'
  | 'CROSS_CANCEL_MONTH'
  | 'PER_DELIVERY_MONTH_CANCEL'
  | 'NON_STORABLE'
  | 'FINANCIAL_CASH'
  | 'CROSS_VARIETY'
  | 'UNKNOWN'

export interface WarehouseReceiptMeta {
  regime: RollRegime
  label: string
  shortRule: string
  detail: string
  rollable: boolean
}

export interface NegSpreadBuyRiskMeta {
  flagged: boolean
  label: string
  detail: string
}

export interface BufferedStopS1Meta {
  side: 'high' | 'low'
  extreme: number
  buffer: number
  s1Level: number
  distancePts: number
}

export interface RadarSeatRow {
  seat_data_date: string | null
  grp_side: number | null
  net_grp: number | null
  flow_z: number | null
  roster?: string[]
}

export interface RadarSmartMoneySnapshot {
  signal_date: string | null
  by_instrument: Record<string, RadarSeatRow | undefined>
}

export interface M3SpreadHint {
  tone: 'aligned' | 'opposed' | 'neutral'
  label: string
  detail: string
  dataDate: string | null
  cautionRejectPool: boolean
}

export interface SameCurveClusterWarning {
  key: string
  instrument: string
  side: 'high' | 'low'
  directionLabel: string
  count: number
  pairs: string[]
  badge: string
  detail: string
}

/**
 * 12 个套利监控池在 V04-ARB-DEEP-R1（2019–2026，5 bps，零前视点时重建）中的实证准入分级。
 * 全局多重检验下 0 个 PASS_READY（均须前瞻观察、不自动实盘）；
 * V05-DIR5-PORTFOLIO 进一步验证：6 年事后挑出 5 观察池（+63.75%）较真实全池盲跑（+11.82%）
 * 虚高 +51.93 个百分点，且固定删池 WF2 在 2021–2026 反亏 −10.62%——切勿据此重仓押注单池。
 */
const V05_SELECTION_BIAS_NOTE =
  ' ⚠ V05-DIR5 事后挑池警告：6 年事后选池较全 12 池盲跑（+11.82%）虚高 +51.93 个百分点，不挑池 PORT_A0 5 bps 年化仅约 2%，切勿据此单池重仓。'

const POOL_META_TABLE: Record<string, Omit<PoolResearchMeta, 'pool'>> = {
  SC: {
    tier: 'WATCH_ONLY',
    badge: '历史观察池（防事后偏差）',
    shortStat: '零前视 +130.3% · 夏普 0.57（仅历史回顾）',
    detail:
      'V04-ARB-DEEP-R1 零前视实测（5 bps）：原油跨月 83 笔结算累计 +130.26%、MDD −35.3%、夏普 0.566（WATCH_ONLY）。保税仓单长期有效，具备硬跨月滚仓托底。' +
      V05_SELECTION_BIAS_NOTE
  },
  'FG-SA': {
    tier: 'WATCH_ONLY',
    badge: '历史观察池（防事后偏差）',
    shortStat: '零前视 +58.0% · 叠M3 +122.9%（仅历史回顾）',
    detail:
      'V04-ARB-DEEP-R1 零前视实测（5 bps）：玻璃−纯碱跨品种 27 笔结算纯 A0 +58.03%，叠加公开席位 M3 达 +122.90%、夏普 0.481（WATCH_ONLY）。上下游工厂利润锚逻辑较硬。' +
      V05_SELECTION_BIAS_NOTE
  },
  LH: {
    tier: 'WATCH_ONLY',
    badge: '历史观察池（防事后偏差）',
    shortStat: '零前视 +66.1% · 叠M3 +80.5%（仅历史回顾）',
    detail:
      'V04-ARB-DEEP-R1 零前视实测（5 bps）：生猪跨月 97 笔结算纯 A0 +66.06%，叠 M3 +80.54%、夏普 0.501（WATCH_ONLY）。盈利主要来自正价差反套，活体不可储须严避负价差正套。' +
      V05_SELECTION_BIAS_NOTE
  },
  I: {
    tier: 'WATCH_ONLY',
    badge: '历史观察池（防事后偏差）',
    shortStat: '零前视 +42.3% · 夏普 0.36（仅历史回顾）',
    detail:
      'V04-ARB-DEEP-R1 零前视实测（5 bps）：铁矿石跨月 142 笔结算 +42.29%、MDD −35.6%、夏普 0.363（WATCH_ONLY）。大商所 3/9 月末注销，05-09 属同周期可滚仓。' +
      V05_SELECTION_BIAS_NOTE
  },
  JD: {
    tier: 'WATCH_ONLY',
    badge: '历史观察池（靠M3微正）',
    shortStat: '纯A0 −6.8% · 叠M3 +0.2%',
    detail:
      'V04-ARB-DEEP-R1 零前视实测（5 bps）：鸡蛋跨月 179 笔纯 A0 −6.79%，叠 M3 翻正至 +0.24%（WATCH_ONLY）。鲜蛋不可跨月滚仓，须避开负价差正套并参考公开席位方向。' +
      V05_SELECTION_BIAS_NOTE
  },
  JM: {
    tier: 'REJECT',
    badge: '⚠ 历史负期望池（淘汰）',
    shortStat: '零前视 −80.1%（正反全亏）',
    detail:
      'V04-ARB-DEEP-R1 零前视实测（5 bps）：焦煤跨月 119 笔结算累计 −80.14%（正套 −28.5%、反套 −84.6%，双边全亏，夏普 −0.653，裁定 REJECT）。大商所焦煤逐交割月注销仓单，跨月无法滚仓，强烈建议避坑。'
  },
  FU: {
    tier: 'REJECT',
    badge: '⚠ 历史负期望池（淘汰）',
    shortStat: '零前视 −75.6%',
    detail:
      'V04-ARB-DEEP-R1 零前视实测（5 bps）：高硫燃油跨月 191 笔结算累计 −75.61%（叠 M3 −63.87%，夏普 −0.559，裁定 REJECT）。仅燃料油−原油裂解（FU-SC）呈正期望观察态。'
  },
  MA: {
    tier: 'REJECT',
    badge: '⚠ 历史负期望池（淘汰）',
    shortStat: '零前视 −52.6%',
    detail:
      'V04-ARB-DEEP-R1 零前视实测（5 bps）：甲醇跨月 186 笔结算累计 −52.55%（叠 M3 −54.34%，M3 无方向区分度，裁定 REJECT）。'
  },
  SA: {
    tier: 'REJECT',
    badge: '⚠ 历史负期望池（淘汰）',
    shortStat: '纯碱跨月 −30.1%（看玻纯跨品种）',
    detail:
      'V04-ARB-DEEP-R1 零前视实测（5 bps）：纯碱自身跨月 23 笔累计 −30.09%（裁定 REJECT）。郑商所单数月每两月集中注销仓单导致主力跨月无法滚仓；建议聚焦 FG-SA 跨品种而非 SA 自身跨月。'
  },
  FG: {
    tier: 'REJECT',
    badge: '⚠ 历史负期望池（淘汰）',
    shortStat: '玻璃跨月 −19.4%（看玻纯跨品种）',
    detail:
      'V04-ARB-DEEP-R1 零前视实测（5 bps）：玻璃自身跨月 33 笔累计 −19.43%（裁定 REJECT）。郑商所单数月每两月集中注销仓单导致主力跨月无法滚仓；建议聚焦 FG-SA 跨品种而非 FG 自身跨月。'
  },
  IH: {
    tier: 'REJECT',
    badge: '⚠ 历史负期望池（淘汰）',
    shortStat: '零前视 −6.7%（现金交割）',
    detail:
      'V04-ARB-DEEP-R1 零前视实测（5 bps）：上证 50 股指跨月 19 笔累计 −6.69%（夏普 −1.113，裁定 REJECT）。现金交割金融期货无商品实物仓储逻辑。'
  },
  AP: {
    tier: 'REJECT',
    badge: '⚠ 历史负期望池（淘汰）',
    shortStat: '零前视 −3.6%（季产断层）',
    detail:
      'V04-ARB-DEEP-R1 零前视实测（5 bps）：苹果跨月 199 笔累计 −3.62%（叠 M3 −6.69%，裁定 REJECT）。鲜果新旧产季断层且不可跨季滚仓。'
  }
}

export function poolKeyOf(
  item: Pick<SpreadMonitorItem, 'is_cross_variety' | 'instrument_1' | 'instrument_2'>
): string {
  if (item.is_cross_variety) {
    return `${item.instrument_1}-${item.instrument_2}`
  }
  return item.instrument_1
}

export function poolResearchInfo(
  item: Pick<SpreadMonitorItem, 'is_cross_variety' | 'instrument_1' | 'instrument_2'>
): PoolResearchMeta {
  const pool = poolKeyOf(item)
  const hit = POOL_META_TABLE[pool]
  if (hit) return { pool, ...hit }
  return {
    pool,
    tier: 'UNKNOWN',
    badge: '未评级池',
    shortStat: '暂无 V04 零前视基线',
    detail: '该品种组合未纳入 2026-12-09 V04-ARB-DEEP-R1 十二池零前视普查。'
  }
}

export function isPositiveWatchPool(
  item: Pick<SpreadMonitorItem, 'is_cross_variety' | 'instrument_1' | 'instrument_2'>
): boolean {
  return poolResearchInfo(item).tier === 'WATCH_ONLY'
}

/** 解析合约代码末尾 4 位 YYMM，例如 FG2705 -> { year: 2027, month: 5 }。 */
export function parseContractYearMonth(contract: string): { year: number; month: number } | null {
  const m = contract.match(/(\d{2})(\d{2})$/)
  if (!m) return null
  const yy = Number(m[1])
  const month = Number(m[2])
  if (!Number.isInteger(yy) || !Number.isInteger(month) || month < 1 || month > 12) return null
  return { year: 2000 + yy, month }
}

/**
 * 判断从 c1 到期月（含）至 c2 到期月（不含）的半开月份区间 [c1, c2) 内，
 * 是否存在任一集中注销月份。
 * 例：MA（5/11月注销）01-05 区间 {1,2,3,4} -> 不跨（可滚仓）；05-09 区间 {5,6,7,8} -> 跨5月。
 * 例：I（3/9月注销）05-09 区间 {5,6,7,8} -> 不跨（可滚仓）；01-05 区间 {1,2,3,4} -> 跨3月。
 */
export function crossesCancelMonths(
  c1: string,
  c2: string,
  cancelMonths: readonly number[]
): boolean | null {
  const a = parseContractYearMonth(c1)
  const b = parseContractYearMonth(c2)
  if (!a || !b) return null
  const start = a.year * 12 + (a.month - 1)
  const end = b.year * 12 + (b.month - 1)
  if (end <= start) return false
  const set = new Set(cancelMonths)
  for (let idx = start; idx < end; idx++) {
    const month = (idx % 12) + 1
    if (set.has(month)) return true
  }
  return false
}

export function monthGapOf(c1: string, c2: string): number | null {
  const a = parseContractYearMonth(c1)
  const b = parseContractYearMonth(c2)
  if (!a || !b) return null
  return (b.year - a.year) * 12 + (b.month - a.month)
}

/** 按 2026-12-09 核验的郑商所/大商所/上期所/能源中心现行官方业务细则判定仓单滚仓制度。 */
export function warehouseReceiptInfo(
  item: Pick<SpreadMonitorItem, 'is_cross_variety' | 'instrument_1' | 'contract_1' | 'contract_2'>
): WarehouseReceiptMeta {
  if (item.is_cross_variety) {
    return {
      regime: 'CROSS_VARIETY',
      label: '跨品种利润锚',
      shortRule: '上下游成本/利润再平衡',
      detail: '跨品种套利由上下游工厂现金流与原料配比约束驱动，不适用单品种跨月仓单滚仓规则。',
      rollable: false
    }
  }
  const inst = item.instrument_1
  if (inst === 'SC') {
    return {
      regime: 'SAME_CYCLE_ROLLABLE',
      label: '可滚仓 · 长期仓单',
      shortRule: 'INE 保税仓单无有效期',
      detail: '《能源中心交割细则》：原油保税标准仓单不设有效期、无集中注销月，负价差具较强实物搬砖底线。',
      rollable: true
    }
  }
  if (inst === 'FU') {
    const gap = monthGapOf(item.contract_1, item.contract_2)
    const ok = gap !== null && gap <= 12
    return ok
      ? {
          regime: 'SAME_CYCLE_ROLLABLE',
          label: '可滚仓 · 跨年仓单',
          shortRule: 'SHFE 有效至次年末',
          detail: '《上期所燃料油细则》：保税仓单有效至生效次年最后交割月，12 月内跨月可滚仓（但 FU 历史整体负期望，仍须慎防）。',
          rollable: true
        }
      : {
          regime: 'CROSS_CANCEL_MONTH',
          label: '超期不可滚',
          shortRule: '间隔 >12 月超仓单效期',
          detail: '高硫燃料油保税仓单有效至次年末，超长跨期组合无法直接滚仓。',
          rollable: false
        }
  }
  if (inst === 'MA') {
    const crossed = crossesCancelMonths(item.contract_1, item.contract_2, [5, 11])
    return crossed === false
      ? {
          regime: 'SAME_CYCLE_ROLLABLE',
          label: '同周期可滚仓',
          shortRule: '未跨 5/11 月注销',
          detail: '《郑商所甲醇细则》第 15 条：每年 5、11 月第 15 交易日集中注销。当前组合未跨注销节点，同周期可滚仓。',
          rollable: true
        }
      : {
          regime: 'CROSS_CANCEL_MONTH',
          label: '跨注销月',
          shortRule: '跨 5/11 月集中注销',
          detail: '《郑商所甲醇细则》第 15 条：每年 5、11 月第 15 交易日集中注销。老仓单无法直接滚入远月。',
          rollable: false
        }
  }
  if (inst === 'I') {
    const crossed = crossesCancelMonths(item.contract_1, item.contract_2, [3, 9])
    return crossed === false
      ? {
          regime: 'SAME_CYCLE_ROLLABLE',
          label: '同周期可滚仓',
          shortRule: '未跨 3/9 月末注销',
          detail: '《大商所铁矿石细则》：每年 3、9 月末强制集中注销。当前组合未跨注销节点（如 05-09），可同周期滚仓。',
          rollable: true
        }
      : {
          regime: 'CROSS_CANCEL_MONTH',
          label: '跨注销月',
          shortRule: '跨 3/9 月末集中注销',
          detail: '《大商所铁矿石细则》：每年 3、9 月末强制集中注销。老仓单无法直接滚入远月。',
          rollable: false
        }
  }
  if (inst === 'FG' || inst === 'SA') {
    const crossed = crossesCancelMonths(item.contract_1, item.contract_2, [1, 3, 5, 7, 9, 11])
    return crossed === false
      ? {
          regime: 'SAME_CYCLE_ROLLABLE',
          label: '同周期可滚仓',
          shortRule: '未跨单数月注销',
          detail: '《郑商所玻璃/纯碱细则》第 15 条：单数月第 15 交易日集中注销。当前邻月未跨单数月。',
          rollable: true
        }
      : {
          regime: 'CROSS_CANCEL_MONTH',
          label: '跨单数月注销',
          shortRule: '每两月单数月注销',
          detail:
            '《郑商所玻璃/纯碱细则》第 15 条：每年 1/3/5/7/9/11 月第 15 交易日集中注销。主力 01/05/09 跨月均无法直接滚仓，V04 实测跨注销月负价差正套胜率仅 5.9%。',
          rollable: false
        }
  }
  if (inst === 'JM') {
    return {
      regime: 'PER_DELIVERY_MONTH_CANCEL',
      label: '逐交割月注销',
      shortRule: '交割后 3 日清零',
      detail:
        '《大商所焦煤细则》：每个交割月最后交割日后 3 个交易日内强制注销仓单，跨月无法直接滚仓。V04 实测 JM 跨月累计 −80.14%，已淘汰。',
      rollable: false
    }
  }
  if (inst === 'LH' || inst === 'JD' || inst === 'AP') {
    return {
      regime: 'NON_STORABLE',
      label: '生鲜不可滚仓',
      shortRule: '无跨月实物囤货底线',
      detail:
        '活体生猪/鲜蛋/季产苹果无法跨月长期存仓交割，负价差不存在“仓储+利息”无风险托底。V04 实测生鲜负价差正套累计严重失血。',
      rollable: false
    }
  }
  if (inst === 'IH') {
    return {
      regime: 'FINANCIAL_CASH',
      label: '现金交割金融',
      shortRule: '无实物仓单',
      detail: '中金所股指期货为现金交割，价差由分红与贴水对冲驱动，不适用商品实物仓储套利逻辑。',
      rollable: false
    }
  }
  return {
    regime: 'UNKNOWN',
    label: '制度未录',
    shortRule: '未核验仓单规则',
    detail: '该品种尚未录入仓单注销规则。',
    rollable: false
  }
}

/** 判定活跃方向侧：优先用已展示的回归统计侧，否则用拐头侧，其次用报警侧。 */
export function activeSideOf(
  item: Pick<SpreadMonitorItem, 'revert' | 'turn' | 'alert'>
): 'high' | 'low' | null {
  const raw = item.revert?.side ?? item.turn ?? item.alert ?? null
  return raw === 'high' || raw === 'low' ? raw : null
}

/**
 * 不可滚仓品种的「负价差正套」高危红牌（DEC-269 / V04-ARB-DEEP-R1 D1）：
 * 仅可滚仓工业品负价差正套历史为正（+3.06%）；跨注销月、逐月注销及生鲜不可储品种的负价差
 * 做多价差（正套）全线失血，原六池剔除后净收益从 −73.3% 改善至 +2.6%（q_bh=0.0038）。
 */
export function negSpreadBuyRisk(
  item: Pick<
    SpreadMonitorItem,
    'is_cross_variety' | 'instrument_1' | 'contract_1' | 'contract_2' | 'spread' | 'revert' | 'turn' | 'alert'
  >
): NegSpreadBuyRiskMeta {
  if (item.is_cross_variety) {
    return { flagged: false, label: '', detail: '' }
  }
  const spreadVal = Number(item.spread)
  const side = activeSideOf(item)
  if (!Number.isFinite(spreadVal) || spreadVal >= 0 || side !== 'low') {
    return { flagged: false, label: '', detail: '' }
  }
  const wr = warehouseReceiptInfo(item)
  if (wr.rollable || wr.regime === 'FINANCIAL_CASH' || wr.regime === 'UNKNOWN') {
    return { flagged: false, label: '', detail: '' }
  }
  return {
    flagged: true,
    label: '⛔ 不可滚仓·负价差正套高危',
    detail:
      `当前为负价差（${spreadVal}）且方向为做多价差（正套），但该组合属「${wr.label}」，缺乏实物跨月滚仓无风险底线。` +
      'V04-ARB-DEEP-R1 零前视实测：不可滚仓品种的负价差正套全线失血（跨注销月胜率 5.9%、焦煤 −56.4%、生鲜 −45.3%），' +
      '原六池剔除该类交易可将纯 A0 从 −73.34% 拉回 +2.59%（BH-FDR q=0.0038）。建议跳过或严格等待右侧确认。'
  }
}

/**
 * S1 缓冲止损参考线（DEC-269 / V04-ARB-DEEP-R1 D2）：
 * 在当年极值之外预留 0.5 × 历年常态浮亏（mae_points）作为震荡缓冲，配合单笔 ≤1% 风险预算、
 * 组合并发风险 ≤6% 定手数。V04 零前视实测将原六池 1x 账户从 −34.65%/MDD −63.69% 改善至
 * +11.56%/MDD −35.05%（全库十二池 MDD 从 −60.71% 压至 −23.96%）。
 */
export function bufferedStopS1(
  item: Pick<SpreadMonitorItem, 'spread' | 'pair' | 'revert' | 'turn' | 'alert'>
): BufferedStopS1Meta | null {
  const side = activeSideOf(item)
  if (!side || !item.revert?.mae_points) return null
  const now = Number(item.spread)
  const mae = Math.abs(Number(item.revert.mae_points))
  const extreme = Number(side === 'high' ? item.pair.high : item.pair.low)
  if (!Number.isFinite(now) || !Number.isFinite(mae) || !Number.isFinite(extreme)) return null
  const buffer = 0.5 * mae
  const s1Level = side === 'high' ? extreme + buffer : extreme - buffer
  const distancePts = Math.max(0, side === 'high' ? s1Level - now : now - s1Level)
  return { side, extreme, buffer, s1Level, distancePts }
}

/**
 * 公开席位 M3 只读印证（DEC-269）：
 * 直接复用 `/smart-money/v03_ai_radar.json` 中的公开席位 M3 方向，严格按日期对齐（历史模式或
 * 非同日不冒充当日状态），且对历史负期望池明确标注「不放大仓位」。
 * 实证边界（V04-ARB-DEEP-R1）：原六池 M3 顺向均值 +0.84% vs 逆向 −1.34%（双侧 p=0.0060），
 * 仅作方向辅助与逆向避雷标，不替代策略底座。
 */
function isoDayDiff(a: string | null | undefined, b: string | null | undefined): number | null {
  if (!a || !b) return null
  const ta = Date.parse(`${a.slice(0, 10)}T00:00:00Z`)
  const tb = Date.parse(`${b.slice(0, 10)}T00:00:00Z`)
  if (!Number.isFinite(ta) || !Number.isFinite(tb)) return null
  return Math.abs(ta - tb) / 86_400_000
}

export function m3SpreadOverlay(
  item: Pick<
    SpreadMonitorItem,
    'trade_date' | 'is_cross_variety' | 'instrument_1' | 'instrument_2' | 'revert' | 'turn' | 'alert'
  >,
  radar: RadarSmartMoneySnapshot | null,
  historyMode: boolean
): M3SpreadHint | null {
  if (!radar || historyMode) return null
  const side = activeSideOf(item)
  if (!side) return null
  const tradeDir = side === 'high' ? -1 : 1
  const poolMeta = poolResearchInfo(item)
  const cautionRejectPool = poolMeta.tier === 'REJECT'

  if (item.is_cross_variety && item.instrument_1 === 'FG' && item.instrument_2 === 'SA') {
    const fg = radar.by_instrument['FG']
    const sa = radar.by_instrument['SA']
    if (!fg || !sa || fg.grp_side === null || sa.grp_side === null) return null
    const dataDate = fg.seat_data_date ?? sa.seat_data_date ?? radar.signal_date
    const gapDays = isoDayDiff(item.trade_date, dataDate)
    if (gapDays === null || gapDays > 3) return null
    const diff = fg.grp_side - sa.grp_side
    const sideText = (v: number) => (v > 0 ? '偏多' : v < 0 ? '偏空' : '中性')
    const baseDetail =
      `公开席位 4 家全品种轧差（数据日 ${dataDate ?? '—'}）：玻璃 ${sideText(fg.grp_side)}（净 ${fg.net_grp ?? '—'}）` +
      ` / 纯碱 ${sideText(sa.grp_side)}（净 ${sa.net_grp ?? '—'}）。V04 零前视实测：FG-SA 叠加 M3 由 +58.0% 提至 +122.9%，原六池顺逆双侧 p=0.0060（只读参考）。`
    if (diff === 0) {
      return {
        tone: 'neutral',
        label: 'M3 聪明钱中性（玻/碱同向）',
        detail: baseDetail,
        dataDate,
        cautionRejectPool: false
      }
    }
    const m3Dir = diff > 0 ? 1 : -1
    const aligned = m3Dir === tradeDir
    return {
      tone: aligned ? 'aligned' : 'opposed',
      label: aligned ? 'M3 聪明钱共振（只读）' : '⚠ M3 聪明钱逆向',
      detail: baseDetail,
      dataDate,
      cautionRejectPool: false
    }
  }

  if (item.is_cross_variety) return null
  const row = radar.by_instrument[item.instrument_1]
  if (!row || row.grp_side === null) return null
  const dataDate = row.seat_data_date ?? radar.signal_date
  const gapDays = isoDayDiff(item.trade_date, dataDate)
  if (gapDays === null || gapDays > 3) return null
  const sideWord = row.grp_side > 0 ? '偏多' : row.grp_side < 0 ? '偏空' : '中性'
  const rejectSuffix = cautionRejectPool
    ? ' 注意：该品种自身跨月在 V04 零前视实测中属历史负期望淘汰池，M3 不可用于放大仓位。'
    : ' V04 零前视原六池实测：顺向均值 +0.84% vs 逆向 −1.34%（双侧 p=0.0060），仅作只读辅助。'
  const detail = `公开席位 4 家全品种轧差（数据日 ${dataDate ?? '—'}）：${item.instrument_1} 聪明钱${sideWord}（净 ${row.net_grp ?? '—'}）。${rejectSuffix}`

  if (row.grp_side === 0) {
    return {
      tone: 'neutral',
      label: 'M3 聪明钱中性',
      detail,
      dataDate,
      cautionRejectPool
    }
  }
  const aligned = row.grp_side === tradeDir
  return {
    tone: aligned ? 'aligned' : 'opposed',
    label: aligned ? 'M3 聪明钱共振（只读）' : '⚠ M3 聪明钱逆向',
    detail,
    dataDate,
    cautionRejectPool
  }
}

export type SameCurveItem = Pick<
  SpreadMonitorItem,
  'is_cross_variety' | 'instrument_1' | 'contract_1' | 'contract_2' | 'revert' | 'turn' | 'alert'
>

/**
 * 同品种同向跨月“同曲线叠仓”检测（DEC-270 / V05-POSTMORTEM-BRAINSTORM）：
 * 实证警示：2026-03-04 燃油 FU 当日 8 组共享同一期限结构曲线的跨月反套同时触发止损跳空，
 * 单日击穿名义 6% 并发帽并导致 WF2 单日回撤 −12.94%（开盘跳空 −11.21%）。
 * 当非历史模式下的当日 ⚡ 进场列表里，同一品种同一方向出现 >= 2 组单品种跨月信号时，
 * 返回聚类告警，提醒按单品种合并计帽、切勿当作多笔独立风险同向叠仓。
 */
export function sameCurveClusterWarnings(
  entryItems: readonly SameCurveItem[],
  historyMode: boolean
): SameCurveClusterWarning[] {
  if (historyMode || entryItems.length < 2) return []
  const buckets = new Map<
    string,
    { instrument: string; side: 'high' | 'low'; pairs: string[] }
  >()
  for (const item of entryItems) {
    if (item.is_cross_variety) continue
    const side = activeSideOf(item)
    if (!side) continue
    const key = `${item.instrument_1}:${side}`
    const pair = `${item.contract_1}−${item.contract_2}`
    const bucket = buckets.get(key)
    if (bucket) {
      if (!bucket.pairs.includes(pair)) bucket.pairs.push(pair)
    } else {
      buckets.set(key, { instrument: item.instrument_1, side, pairs: [pair] })
    }
  }

  const warnings: SameCurveClusterWarning[] = []
  for (const [key, b] of buckets.entries()) {
    if (b.pairs.length < 2) continue
    const directionLabel = b.side === 'high' ? '做空价差（反套）' : '做多价差（正套）'
    warnings.push({
      key,
      instrument: b.instrument,
      side: b.side,
      directionLabel,
      count: b.pairs.length,
      pairs: b.pairs,
      badge: `⚠ 同曲线叠仓 ×${b.pairs.length}`,
      detail:
        `DEC-270 同曲线风险警示：当日 ${b.instrument} ${directionLabel}同时触发 ${b.pairs.length} 组跨月信号（${b.pairs.join('、')}）。` +
        '多组跨月共享同一期限结构曲线，绝非独立分散风险（实证 2026-03-04 燃油 8 组同向反套跳空单日击穿 6% 并发帽、跌 −12.94%）。' +
        '请按单品种合并计入 1%/6% 风险预算，勿同向叠仓。'
    })
  }
  return warnings.sort((a, b) => b.count - a.count || a.key.localeCompare(b.key))
}

export function sameCurveWarningForItem(
  item: SameCurveItem,
  warnings: readonly SameCurveClusterWarning[]
): SameCurveClusterWarning | null {
  if (item.is_cross_variety || !warnings.length) return null
  const side = activeSideOf(item)
  if (!side) return null
  const key = `${item.instrument_1}:${side}`
  return warnings.find((w) => w.key === key) ?? null
}
