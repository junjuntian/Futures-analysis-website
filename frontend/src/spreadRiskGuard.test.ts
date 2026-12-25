import { describe, expect, it } from 'vitest'
import type { SpreadMonitorItem } from './api'
import {
  bufferedStopS1,
  crossesCancelMonths,
  isPositiveWatchPool,
  m3SpreadOverlay,
  negSpreadBuyRisk,
  parseContractYearMonth,
  poolResearchInfo,
  sameCurveClusterWarnings,
  sameCurveWarningForItem,
  warehouseReceiptInfo,
  type RadarSmartMoneySnapshot
} from './spreadRiskGuard'

function makeItem(overrides: Partial<SpreadMonitorItem> = {}): SpreadMonitorItem {
  return {
    trade_date: '2026-12-09',
    instrument_1: 'LH',
    contract_1: 'LH2703',
    instrument_2: 'LH2705',
    contract_2: 'LH2705',
    is_cross_variety: false,
    spread: '-120',
    alert: 'low',
    is_new_alert: false,
    turn: 'low',
    is_new_turn: true,
    turn_crosses: 1,
    days_left: 48,
    expired: false,
    pair: {
      low: '-150',
      high: '200',
      position: '0.08',
      alert: 'low',
      days: 90
    },
    years: null,
    revert: {
      side: 'low',
      hit: 5,
      n: 6,
      rate: '0.83',
      move_points: '180',
      drift_points: '65',
      mae_points: '60',
      mae_max_points: '140',
      days: 45
    },
    revert_alt: null,
    basis: null,
    shelves: [],
    note: null,
    ...overrides
  }
}

describe('spreadRiskGuard (DEC-269 / V04-ARB-DEEP-R1)', () => {
  it('classifies all 12 monitor pools into WATCH_ONLY vs REJECT accurately', () => {
    for (const pool of ['SC', 'LH', 'I', 'JD']) {
      const item = makeItem({ instrument_1: pool, instrument_2: pool, is_cross_variety: false })
      expect(poolResearchInfo(item).tier).toBe('WATCH_ONLY')
      expect(isPositiveWatchPool(item)).toBe(true)
    }
    const fgsa = makeItem({
      instrument_1: 'FG',
      instrument_2: 'SA',
      contract_1: 'FG2705',
      contract_2: 'SA2705',
      is_cross_variety: true
    })
    expect(poolResearchInfo(fgsa).pool).toBe('FG-SA')
    expect(poolResearchInfo(fgsa).tier).toBe('WATCH_ONLY')
    expect(isPositiveWatchPool(fgsa)).toBe(true)

    for (const pool of ['JM', 'FU', 'MA', 'SA', 'FG', 'IH', 'AP']) {
      const item = makeItem({ instrument_1: pool, instrument_2: pool, is_cross_variety: false })
      expect(poolResearchInfo(item).tier).toBe('REJECT')
      expect(isPositiveWatchPool(item)).toBe(false)
    }

    const unknown = makeItem({ instrument_1: 'CU', instrument_2: 'CU', is_cross_variety: false })
    expect(poolResearchInfo(unknown).tier).toBe('UNKNOWN')
    expect(isPositiveWatchPool(unknown)).toBe(false)
  })

  it('parses contract YYMM and evaluates exchange warehouse receipt cancellation rules', () => {
    expect(parseContractYearMonth('FG2705')).toEqual({ year: 2027, month: 5 })
    expect(parseContractYearMonth('I2609')).toEqual({ year: 2026, month: 9 })
    expect(parseContractYearMonth('BAD')).toBeNull()

    // MA: 5/11月集中注销 -> 01-05 同周期可滚仓, 05-09 与 09-01 跨注销月
    expect(crossesCancelMonths('MA2701', 'MA2705', [5, 11])).toBe(false)
    expect(crossesCancelMonths('MA2705', 'MA2709', [5, 11])).toBe(true)
    expect(crossesCancelMonths('MA2709', 'MA2801', [5, 11])).toBe(true)

    // I: 3/9月末注销 -> 05-09 同周期可滚仓, 01-05 与 09-01 跨注销月
    expect(warehouseReceiptInfo(makeItem({ instrument_1: 'I', contract_1: 'I2705', contract_2: 'I2709' })).rollable).toBe(true)
    expect(warehouseReceiptInfo(makeItem({ instrument_1: 'I', contract_1: 'I2701', contract_2: 'I2705' })).rollable).toBe(false)
    expect(warehouseReceiptInfo(makeItem({ instrument_1: 'I', contract_1: 'I2709', contract_2: 'I2801' })).rollable).toBe(false)

    // FG / SA: 单数月注销 -> 主力 01-05 不可滚, 邻月 02-03 可滚
    expect(warehouseReceiptInfo(makeItem({ instrument_1: 'FG', contract_1: 'FG2701', contract_2: 'FG2705' })).rollable).toBe(false)
    expect(warehouseReceiptInfo(makeItem({ instrument_1: 'SA', contract_1: 'SA2702', contract_2: 'SA2703' })).rollable).toBe(true)

    // SC 长期有效; FU <=12 月可滚、>12 月不可滚
    expect(warehouseReceiptInfo(makeItem({ instrument_1: 'SC', contract_1: 'SC2701', contract_2: 'SC2805' })).rollable).toBe(true)
    expect(warehouseReceiptInfo(makeItem({ instrument_1: 'FU', contract_1: 'FU2705', contract_2: 'FU2709' })).rollable).toBe(true)
    expect(warehouseReceiptInfo(makeItem({ instrument_1: 'FU', contract_1: 'FU2701', contract_2: 'FU2805' })).rollable).toBe(false)

    // JM 逐交割月注销; LH/JD/AP 生鲜不可储; IH 现金交割
    expect(warehouseReceiptInfo(makeItem({ instrument_1: 'JM', contract_1: 'JM2701', contract_2: 'JM2705' })).regime).toBe('PER_DELIVERY_MONTH_CANCEL')
    expect(warehouseReceiptInfo(makeItem({ instrument_1: 'LH', contract_1: 'LH2703', contract_2: 'LH2705' })).regime).toBe('NON_STORABLE')
    expect(warehouseReceiptInfo(makeItem({ instrument_1: 'IH', contract_1: 'IH2703', contract_2: 'IH2706' })).regime).toBe('FINANCIAL_CASH')
  })

  it('flags non-rollable negative-spread long (正套) without false positives on rollable or reverse spreads', () => {
    // 生鲜 LH 负价差 + low(正套) -> 亮高危红牌
    expect(negSpreadBuyRisk(makeItem({ instrument_1: 'LH', spread: '-120' })).flagged).toBe(true)
    // FG 跨注销月 01-05 负价差 + low -> 亮红牌
    expect(
      negSpreadBuyRisk(
        makeItem({ instrument_1: 'FG', contract_1: 'FG2701', contract_2: 'FG2705', spread: '-35' })
      ).flagged
    ).toBe(true)
    // JM 逐月注销 负价差 + low -> 亮红牌
    expect(
      negSpreadBuyRisk(
        makeItem({ instrument_1: 'JM', contract_1: 'JM2701', contract_2: 'JM2705', spread: '-40' })
      ).flagged
    ).toBe(true)

    // 可滚仓 SC / I 05-09 / MA 01-05 负价差正套 -> 不误报
    expect(
      negSpreadBuyRisk(
        makeItem({ instrument_1: 'SC', contract_1: 'SC2703', contract_2: 'SC2705', spread: '-12' })
      ).flagged
    ).toBe(false)
    expect(
      negSpreadBuyRisk(
        makeItem({ instrument_1: 'I', contract_1: 'I2705', contract_2: 'I2709', spread: '-25' })
      ).flagged
    ).toBe(false)
    expect(
      negSpreadBuyRisk(
        makeItem({ instrument_1: 'MA', contract_1: 'MA2701', contract_2: 'MA2705', spread: '-40' })
      ).flagged
    ).toBe(false)

    // 正价差或反套(high)或跨品种 -> 不报
    expect(negSpreadBuyRisk(makeItem({ instrument_1: 'LH', spread: '80' })).flagged).toBe(false)
    expect(
      negSpreadBuyRisk(
        makeItem({
          instrument_1: 'LH',
          spread: '-80',
          alert: 'high',
          turn: 'high',
          revert: { ...makeItem().revert!, side: 'high' }
        })
      ).flagged
    ).toBe(false)
    expect(
      negSpreadBuyRisk(
        makeItem({ instrument_1: 'FG', instrument_2: 'SA', is_cross_variety: true, spread: '-150' })
      ).flagged
    ).toBe(false)
  })

  it('computes S1 buffered stop level and distance on both low and high sides', () => {
    const lowStop = bufferedStopS1(makeItem({ spread: '-120' }))
    expect(lowStop).not.toBeNull()
    // low extreme = -150, mae = 60 -> buffer = 30 -> s1 = -180, dist = -120 - (-180) = 60
    expect(lowStop!.s1Level).toBe(-180)
    expect(lowStop!.distancePts).toBe(60)

    const highStop = bufferedStopS1(
      makeItem({
        spread: '180',
        alert: 'high',
        turn: 'high',
        revert: { ...makeItem().revert!, side: 'high', mae_points: '80' }
      })
    )
    expect(highStop).not.toBeNull()
    // high extreme = 200, mae = 80 -> buffer = 40 -> s1 = 240, dist = 240 - 180 = 60
    expect(highStop!.s1Level).toBe(240)
    expect(highStop!.distancePts).toBe(60)

    // missing mae -> null
    expect(
      bufferedStopS1(makeItem({ revert: { ...makeItem().revert!, mae_points: null } }))
    ).toBeNull()
  })

  it('evaluates read-only public M3 overlay for FG-SA and calendar spreads, disabled in historyMode', () => {
    const radar: RadarSmartMoneySnapshot = {
      signal_date: '2026-12-09',
      by_instrument: {
        FG: { seat_data_date: '2026-12-09', grp_side: 1, net_grp: 12000, flow_z: 1.1 },
        SA: { seat_data_date: '2026-12-09', grp_side: -1, net_grp: -9500, flow_z: -0.9 },
        LH: { seat_data_date: '2026-12-09', grp_side: -1, net_grp: -3400, flow_z: -0.6 },
        JM: { seat_data_date: '2026-12-09', grp_side: 1, net_grp: 8000, flow_z: 0.7 }
      }
    }

    // 历史模式严禁贴今天席位
    expect(m3SpreadOverlay(makeItem(), radar, true)).toBeNull()

    // 非历史模式但卡片日期与 M3 榜单日期相差超过 3 天（如 2026-09-15 vs 2026-12-09）同样严禁时间穿越
    expect(m3SpreadOverlay(makeItem({ trade_date: '2026-09-15' }), radar, false)).toBeNull()
    expect(m3SpreadOverlay(makeItem({ trade_date: '2026-12-12' }), radar, false)).not.toBeNull()

    // FG-SA: 多玻空碱(+1 - (-1) = +2 -> 做多价差方向) + low(做多价差) -> 共振
    const fgsaLong = makeItem({
      instrument_1: 'FG',
      instrument_2: 'SA',
      contract_1: 'FG2705',
      contract_2: 'SA2705',
      is_cross_variety: true
    })
    expect(m3SpreadOverlay(fgsaLong, radar, false)?.tone).toBe('aligned')

    // FG-SA 做空价差(high) -> 逆向警示
    const fgsaShort = makeItem({
      instrument_1: 'FG',
      instrument_2: 'SA',
      is_cross_variety: true,
      alert: 'high',
      turn: 'high',
      revert: { ...makeItem().revert!, side: 'high' }
    })
    expect(m3SpreadOverlay(fgsaShort, radar, false)?.tone).toBe('opposed')

    // LH 聪明钱偏空(-1) + 做空价差(high) -> 共振且非负期望池
    const lhShort = makeItem({
      instrument_1: 'LH',
      alert: 'high',
      turn: 'high',
      revert: { ...makeItem().revert!, side: 'high' }
    })
    const lhRes = m3SpreadOverlay(lhShort, radar, false)
    expect(lhRes?.tone).toBe('aligned')
    expect(lhRes?.cautionRejectPool).toBe(false)

    // JM 属于历史负期望淘汰池 -> cautionRejectPool = true
    const jmLong = makeItem({ instrument_1: 'JM', contract_1: 'JM2701', contract_2: 'JM2705' })
    const jmRes = m3SpreadOverlay(jmLong, radar, false)
    expect(jmRes?.tone).toBe('aligned')
    expect(jmRes?.cautionRejectPool).toBe(true)

    // 缺少 JSON -> 优雅降级返回 null
    expect(m3SpreadOverlay(lhShort, null, false)).toBeNull()
  })

  it('includes V05 post-hoc selection bias caution on WATCH_ONLY pool details (DEC-270)', () => {
    for (const pool of ['SC', 'LH', 'I', 'JD']) {
      const meta = poolResearchInfo(
        makeItem({ instrument_1: pool, instrument_2: pool, is_cross_variety: false })
      )
      expect(meta.detail).toContain('V05-DIR5')
      expect(meta.detail).toContain('51.93')
    }
    const fgsaMeta = poolResearchInfo(
      makeItem({ instrument_1: 'FG', instrument_2: 'SA', is_cross_variety: true })
    )
    expect(fgsaMeta.detail).toContain('V05-DIR5')
  })

  it('detects same-variety same-direction calendar spread clustering without false positives (DEC-270)', () => {
    const fu1 = makeItem({
      instrument_1: 'FU',
      instrument_2: 'FU',
      contract_1: 'FU2604',
      contract_2: 'FU2605',
      alert: 'high',
      turn: 'high',
      revert: { ...makeItem().revert!, side: 'high' }
    })
    const fu2 = makeItem({
      instrument_1: 'FU',
      instrument_2: 'FU',
      contract_1: 'FU2605',
      contract_2: 'FU2609',
      alert: 'high',
      turn: 'high',
      revert: { ...makeItem().revert!, side: 'high' }
    })
    const fuLong = makeItem({
      instrument_1: 'FU',
      instrument_2: 'FU',
      contract_1: 'FU2606',
      contract_2: 'FU2607',
      alert: 'low',
      turn: 'low',
      revert: { ...makeItem().revert!, side: 'low' }
    })
    const sc1 = makeItem({
      instrument_1: 'SC',
      instrument_2: 'SC',
      contract_1: 'SC2605',
      contract_2: 'SC2606',
      alert: 'high',
      turn: 'high',
      revert: { ...makeItem().revert!, side: 'high' }
    })
    const cross1 = makeItem({
      instrument_1: 'FG',
      instrument_2: 'SA',
      contract_1: 'FG2609',
      contract_2: 'SA2609',
      is_cross_variety: true,
      alert: 'high',
      turn: 'high',
      revert: { ...makeItem().revert!, side: 'high' }
    })
    const cross2 = makeItem({
      instrument_1: 'FG',
      instrument_2: 'SA',
      contract_1: 'FG2701',
      contract_2: 'SA2701',
      is_cross_variety: true,
      alert: 'high',
      turn: 'high',
      revert: { ...makeItem().revert!, side: 'high' }
    })

    // 历史模式横跨多年，严禁误报为同日同曲线叠仓
    expect(sameCurveClusterWarnings([fu1, fu2], true)).toEqual([])

    // 当日：FU 反套 2 组命中；FU 正套 1 组、SC 反套 1 组、跨品种 FG-SA 均不误报
    const warnings = sameCurveClusterWarnings([fu1, fu2, fuLong, sc1, cross1, cross2], false)
    expect(warnings).toHaveLength(1)
    expect(warnings[0].instrument).toBe('FU')
    expect(warnings[0].side).toBe('high')
    expect(warnings[0].count).toBe(2)
    expect(warnings[0].pairs).toEqual(['FU2604−FU2605', 'FU2605−FU2609'])
    expect(warnings[0].badge).toBe('⚠ 同曲线叠仓 ×2')
    expect(warnings[0].detail).toContain('2026-03-04')

    expect(sameCurveWarningForItem(fu1, warnings)?.count).toBe(2)
    expect(sameCurveWarningForItem(fu2, warnings)?.count).toBe(2)
    expect(sameCurveWarningForItem(fuLong, warnings)).toBeNull()
    expect(sameCurveWarningForItem(sc1, warnings)).toBeNull()
    expect(sameCurveWarningForItem(cross1, warnings)).toBeNull()
  })
})
