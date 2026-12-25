import { DOMWrapper, flushPromises, mount } from '@vue/test-utils'
import ElementPlus from 'element-plus'
import { nextTick, reactive } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import AiRadarView from './AiRadarView.vue'

/** 夹具严格照抄 ops/sync_v03_ai_radar.py 对 2026-12-01 真实封存产物的输出形状。 */
const SAMPLE_RADAR = {
  schema: 'v03_website_radar_v1',
  generated_at_bjt: '2026-12-02T00:15:00+08:00',
  protocol_version: 'V03-LIVE-P2',
  protocol_sha256: 'd4b8ca5fa00902d534b95fb5ba856bb3dfae81f80fbdb16bc357ab7d5b9febae',
  runner_status: {
    status: 'SEALED_OK',
    date: '2026-12-01',
    session: 'evening',
    updated_at_bjt: '2026-12-01T20:00:32+08:00'
  },
  latest_signal: {
    signal_date: '2026-12-01',
    session: 'evening',
    seal_deadline_bjt: '2026-12-01T20:50:00+08:00',
    sealed_at_bjt: '2026-12-01T20:00:32+08:00',
    archive_sha256sums_hash: '3e9812454daf14f2fcaaee424138466cfaa5b6954438b900',
    labeled_item_count: 3,
    strategies: {
      'V03-M1-FundTrend-H10': {
        FG: {
          action: 'SKIP_NOISE', side: 0, score: 0, n_items: 1, n_fresh_clusters: 0,
          locked_contract: 'FG2703', raw_top_contract: 'FG2701', roll_protected: true,
          stop_pct_close_only: 0.05, pos60: 0.3667, fund_bull_pct: 0.7308, inv_surprise_z: 0.212,
          exit_alert: null, horizon_trading_days: 10
        },
        JM: {
          action: 'LONG', side: 1, score: 1, n_items: 4, n_fresh_clusters: 2,
          locked_contract: 'JM2705', raw_top_contract: 'JM2701', roll_protected: true,
          stop_pct_close_only: 0.05, pos60: 0.5106, fund_bull_pct: 0.1538, inv_surprise_z: -0.2776,
          exit_alert: null, horizon_trading_days: 10
        },
        LH: {
          action: 'SKIP_FLOOR_GUARD', side: 0, score: -1.1, n_items: 6, n_fresh_clusters: 2,
          locked_contract: 'LH2703', raw_top_contract: 'LH2703', roll_protected: false,
          stop_pct_close_only: 0.05, pos60: 0.1203, fund_bull_pct: 0.11, inv_surprise_z: -0.0117,
          exit_alert: null, horizon_trading_days: 10
        },
        SA: {
          action: 'LONG', side: 1, score: 2.0, n_items: 4, n_fresh_clusters: 2,
          locked_contract: 'SA2705', raw_top_contract: 'SA2701', roll_protected: true,
          stop_pct_close_only: 0.0414, pos60: 0.3478, fund_bull_pct: 0.6058, inv_surprise_z: 0.85,
          exit_alert: null, horizon_trading_days: 10
        }
      },
      'V03-M2-CrowdRev-H5': {
        FG: { action: 'SKIP_NOISE', side: 0, score: 0, locked_contract: 'FG2703', stop_pct_close_only: 0.05, pos60: 0.3667, fund_bull_pct: 0.7308, inv_surprise_z: 0.212 },
        JM: { action: 'SKIP_NOISE', side: 0, score: 0, locked_contract: 'JM2705', stop_pct_close_only: 0.05, pos60: 0.5106, fund_bull_pct: 0.1538, inv_surprise_z: -0.2776 },
        LH: { action: 'LONG', side: 1, score: -2.0, locked_contract: 'LH2703', stop_pct_close_only: 0.05, pos60: 0.1203, fund_bull_pct: 0.11, inv_surprise_z: -0.0117 },
        SA: { action: 'SKIP_NOISE', side: 0, score: -1.0, locked_contract: 'SA2705', stop_pct_close_only: 0.0414, pos60: 0.3478, fund_bull_pct: 0.6058, inv_surprise_z: 0.85 }
      }
    },
    labeled_items: [
      {
        id: 'F001', source: 'eastmoney_tier1', published_at_bjt: '2026-12-01 06:50:16',
        inst: 'LH', title: '宏观展望标题', text: '无量化硬事实但含转折句',
        f: 1, e: 0, c: 0, t: 1
      },
      {
        id: 'F012', source: 'jin10_core_4var', published_at_bjt: '2026-12-01 08:19:33',
        inst: 'SA', title: '隆众纯碱库存下降', text: '国内纯碱厂家总库存145.14万吨，较上周四下降2.17万吨',
        f: 1, e: 1, c: 0, t: 0
      },
      {
        id: 'F014', source: 'jin10_core_4var', published_at_bjt: '2026-12-01 16:10:44',
        inst: 'LH', title: '生猪旺季但出栏基数高', text: '处于需求旺季，但前期触底反弹后供应后置压力仍在',
        f: -1, e: 1, c: -1, t: 1
      }
    ]
  },
  open_positions: {
    'V03-M1-FundTrend-H10': [
      {
        instrument: 'SA', name: '纯碱 SA', signal_date: '2026-12-01', session: 'evening',
        side: 'LONG', locked_contract: 'SA2705', entry_ref_price: 1020.0,
        stop_pct: 0.0414, stop_close_price: 977.77, horizon_trading_days: 10,
        sealed_at_bjt: '2026-12-01T20:00:32+08:00'
      }
    ],
    'V03-M2-CrowdRev-H5': [
      {
        instrument: 'LH', name: '生猪 LH', signal_date: '2026-12-01', session: 'evening',
        side: 'LONG', locked_contract: 'LH2703', entry_ref_price: 9435.0,
        stop_pct: 0.05, stop_close_price: 8963.25, horizon_trading_days: 5,
        sealed_at_bjt: '2026-12-01T20:00:32+08:00'
      }
    ]
  },
  forward_score: {
    start_date: '2026-12-01',
    trading_days_available: 0,
    strategies: {
      'V03-M1-FundTrend-H10': {
        matured_trades: 0, pending_unmatured: 0, late_invalid_rejected: 0,
        close_stop_triggered: 0, exec_constrained_count: 0, skip_rate: 0,
        win_rate_5bps: 0, cum_5bps: 0, worst_trade_5bps: 0, sharpe_5bps: 0, trades_sample: []
      },
      'V03-M2-CrowdRev-H5': {
        matured_trades: 0, pending_unmatured: 0, late_invalid_rejected: 0,
        close_stop_triggered: 0, exec_constrained_count: 0, skip_rate: 0,
        win_rate_5bps: 0, cum_5bps: 0, worst_trade_5bps: 0, sharpe_5bps: 0, trades_sample: []
      }
    }
  },
  ledger_history: [
    {
      signal_date: '2026-12-01',
      session: 'evening',
      sealed_at_bjt: '2026-12-01T20:00:32+08:00',
      protocol_version: 'V03-LIVE-P2',
      signal_dir_sha256sums: 'e0ce210f419516b1da54f39b912e98d62347ca7dd43fcd23e5f320bfe88e4c84',
      m1: {
        FG: { action: 'SKIP_NOISE', locked_contract: 'FG2703', score: 0, stop_pct_close_only: 0.05 },
        JM: { action: 'LONG', locked_contract: 'JM2705', score: 1, stop_pct_close_only: 0.05 },
        LH: { action: 'SKIP_FLOOR_GUARD', locked_contract: 'LH2703', score: -1.1, stop_pct_close_only: 0.05 },
        SA: { action: 'LONG', locked_contract: 'SA2705', score: 2.0, stop_pct_close_only: 0.0414 }
      },
      m2: {
        FG: { action: 'SKIP_NOISE', locked_contract: 'FG2703', score: 0, stop_pct_close_only: 0.05 },
        JM: { action: 'SKIP_NOISE', locked_contract: 'JM2705', score: 0, stop_pct_close_only: 0.05 },
        LH: { action: 'LONG', locked_contract: 'LH2703', score: -2.0, stop_pct_close_only: 0.05 },
        SA: { action: 'SKIP_NOISE', locked_contract: 'SA2705', score: -1.0, stop_pct_close_only: 0.0414 }
      }
    }
  ],
  ledger_total_entries: 1,
  validation_baseline: {
    window: '2026-06-01 ~ 2026-11-27',
    trading_days: 123,
    friction_bps: 5,
    trades: 27,
    long_trades: 6,
    short_trades: 21,
    win_rate: 0.7407,
    cum_net_return: 0.1755,
    sharpe: 3.9,
    max_drawdown: -0.0174,
    worst_trade: -0.0593,
    by_instrument: { FG: 0.138, JM: 0.1593, LH: 0.1852, SA: 0.2195 },
    r1_drop20: { pct_pos: 1.0, sharpe_p10: 2.67 },
    r1_drop30: { pct_pos: 1.0, sharpe_p10: 2.29 },
    r2_ci95: [-0.0115, 0.0327] as [number, number],
    forward_blind_start: '2026-12-01',
    disclaimer: '历史验证仅基于 6 个月 27 笔样本；自 2026-12-01 起进入零后视镜真实未来前瞻盲测期。'
  }
}

function mountRadar(attachTo?: HTMLElement) {
  return mount(AiRadarView, { attachTo, global: { plugins: [ElementPlus] } })
}

async function selectPageSize(pager: Pick<DOMWrapper<Element>, 'get'>, size: number) {
  await pager.get('.el-select__wrapper').trigger('click')
  const listboxId = pager.get('[role="combobox"]').attributes('aria-controls')
  const options = new DOMWrapper(document.body).get(`[id="${listboxId}"]`).findAll('[role="option"]')
  expect(options.map(option => option.text())).toEqual(['5/page', '10/page', '20/page', '50/page'])
  const option = options.find(item => item.text() === `${size}/page`)
  if (!option) throw new Error(`Page size ${size} is unavailable`)
  await option.trigger('click')
}

describe('AiRadarView', () => {
  beforeEach(() => {
    vi.stubGlobal('fetch', vi.fn(async () => ({
      ok: true,
      status: 200,
      json: async () => SAMPLE_RADAR
    }) as Response))
  })

  it('展示主辅策略规则和旧批次的 M3 状态，以及温度计与干货快讯流', async () => {
    const w = mountRadar()
    await flushPromises()
    const t = w.text()

    // 通俗规则与合规封存
    expect(t).toContain('V03-LIVE-P2')
    expect(t).toContain('开盘前已锁定信号')
    expect(w.get('a[href="#ai-radar-m3"]').text()).toBe('M3 聪明钱策略')
    expect(w.get('#ai-radar-m3').text()).toContain('本批次未封存 M3 席位数据')
    expect(w.get('.m3-score').text()).toContain('等待 M3 账本同步')
    expect(w.findAll('.m3-history').map(tag => tag.text())).toEqual(Array(4).fill('M3 未记录'))
    expect(t).toContain('供需干货顺势波段')
    expect(t).toContain('市场极端情绪反手短线')

    // 主策略 M1 换月保护、在途止损价 + 生猪 M1 未开仓但提示 M2 在途防看串
    expect(t).toContain('SA2705')
    expect(t).toContain('换月保护 · 避开近月 SA2701')
    expect(t).toContain('977.77')
    expect(t).toContain('防看串提示')
    expect(t).toContain('主策略未开仓；下方辅策略 M2 有一笔在途做多')
    expect(t).toContain('恐慌抄底 · 反手做多')
    expect(t).toContain('极度恐慌 ≤-2 → 触发反手做多')

    // 板块 2:双地板保护与季节性人话说明
    expect(t).toContain('双地板保护 · 禁止追空')
    expect(t).toContain('好于往年同月（超预期去库 / 淡季少累库）')

    // 板块 3:默认只看有实据供需干货,转折标签写清按转折后真意判方向
    expect(t).toContain('隆众纯碱库存下降')
    expect(t).toContain('含「虽…但…」转折（已按转折后真意判方向）')
    expect(t).not.toContain('宏观展望标题')

    await w.get('[data-testid="btn-all-items"]').trigger('click')
    expect(w.text()).toContain('宏观展望标题')

    // 板块 4:在途表区分主/辅策略徽标 + 切换历史回测说明页看到 6 个月与 10日/5日原由
    expect(t).toContain('主策略 M1 · 供需顺势(10日)')
    expect(t).toContain('辅策略 M2 · 情绪反手(5日)')
    await w.findAll('.tab')[1].trigger('click')
    expect(w.text()).toContain('为什么只有 6 个月 27 笔？')
    expect(w.text()).toContain('为什么主 10 日、辅 5 日？')
    w.unmount()
  })

  it('在 M3 区显示四品种分级、早盘滞后与影子结算，并标出封存仓位', async () => {
    const row = {
      roster: ['海通期货', '东证期货', '金瑞期货', '华泰期货'],
      seat_data_date: '2026-12-01', seat_lag_days: 1, net_grp: -12345, grp_side: -1,
      flow_z: -0.82, level_pct: 0.45, unload_pct: 0.27, cal_hedge_ratio: 0.14,
    }
    const payload = {
      ...SAMPLE_RADAR,
      latest_signal: {
        ...SAMPLE_RADAR.latest_signal,
        session: 'morning',
        smart_money_overlay: {
          seat_sync_degraded: true,
          by_instrument: {
            FG: { ...row, tier: 'RESONANCE_BOOST' },
            JM: { ...row, tier: 'UNLOAD_TRIM' },
            LH: { ...row, tier: 'OBSERVE_ONLY', net_grp: 123 },
            SA: { ...row, tier: 'CONFLICT_TRIM' },
          },
        },
      },
      forward_score: {
        ...SAMPLE_RADAR.forward_score,
        strategies: {
          ...SAMPLE_RADAR.forward_score.strategies,
          'V03-M1-SeatTiered-Shadow': {
            matured_trades: 2, cum_5bps: 0.0123, cum_5bps_raw: 0.01, sharpe_5bps: 1.12,
            max_drawdown_5bps: -0.005, weighted_trades: 1, fallback_unit_trades: 1,
          },
        },
      },
      ledger_history: SAMPLE_RADAR.ledger_history.map(entry => ({
        ...entry,
        m1: {
          ...entry.m1,
          SA: { ...entry.m1.SA, seat_tier: 'RESONANCE_BOOST', seat_suggested_weight: 1.25 },
          LH: { ...entry.m1.LH, seat_tier: 'OBSERVE_ONLY', seat_suggested_weight: null },
        },
      })),
    }
    vi.stubGlobal('fetch', vi.fn(async () => ({ ok: true, json: async () => payload }) as Response))
    const w = mountRadar()
    await flushPromises()
    const m3 = w.get('#ai-radar-m3')
    expect(m3.get('h3').text()).toMatch(/M3\s+聪明钱策略/)
    expect(m3.findAll('.seat-overlay')).toHaveLength(4)
    expect(w.findAll('.seat-overlay')).toHaveLength(4)
    expect(w.get('.RESONANCE_BOOST').text()).toContain('共振确认 · 建议 1.25x')
    expect(w.get('.UNLOAD_TRIM').text()).toContain('高位卸仓 · 建议 0.50x')
    expect(w.get('.CONFLICT_TRIM').text()).toContain('方向分歧 · 建议 0.50x')
    expect(w.get('.OBSERVE_ONLY').text()).toContain('观望 · 净多 123 手')
    expect(w.text()).toContain('早盘仅用前一交易日及以前')
    expect(w.text()).toContain('同步降级')
    const score = w.get('.seat-score-compare').text()
    expect(score).toContain('主策略 M1（等权 1.0x）')
    expect(score).toContain('辅策略 M2（情绪反手）')
    expect(score).toContain('M3 · 聪明钱策略')
    expect(score).toContain('归一化净收益 +1.23%')
    expect(score).toContain('缺权重按 1.0x 1 笔')
    expect(w.findAll('.m3-history').map(tag => tag.text())).toEqual(['M3 未记录', 'M3 未记录', 'M3 观察', 'M3 1.25x'])
    w.unmount()
  })

  it('正确展示收盘后发出平仓/反手信号的次日开盘文案及已平仓结算明细', async () => {
    const payload = {
      ...SAMPLE_RADAR,
      latest_signal: {
        ...SAMPLE_RADAR.latest_signal,
        strategies: {
          'V03-M1-FundTrend-H10': {
            ...SAMPLE_RADAR.latest_signal.strategies['V03-M1-FundTrend-H10'],
            SA: {
              ...SAMPLE_RADAR.latest_signal.strategies['V03-M1-FundTrend-H10'].SA,
              action: 'SHORT+EXIT_REVERSE_STRONG_FACT(F_dedup=-2.00)',
              side: -1,
              score: -2.0,
            }
          },
          'V03-M2-CrowdRev-H5': {
            ...SAMPLE_RADAR.latest_signal.strategies['V03-M2-CrowdRev-H5'],
            LH: {
              ...SAMPLE_RADAR.latest_signal.strategies['V03-M2-CrowdRev-H5'].LH,
              action: 'EXIT_MATURED_NEXT_OPEN(H=5)',
              side: 0,
              score: 0,
            }
          }
        }
      },
      forward_score: {
        start_date: '2026-12-01',
        trading_days_available: 5,
        strategies: {
          'V03-M1-FundTrend-H10': {
            matured_trades: 1, pending_unmatured: 1, late_invalid_rejected: 0,
            close_stop_triggered: 0, exec_constrained_count: 0, skip_rate: 0.5,
            win_rate_5bps: 1.0, cum_5bps: 0.0113, worst_trade_5bps: 0.0113, sharpe_5bps: 5.2,
            trades_sample: [],
            trades: [
              {
                signal_date: '2026-12-01', session: 'evening', entry_date: '2026-12-02',
                trigger_date: '2026-12-03', exit_date: '2026-12-04', instrument: 'SA',
                contract: 'SA2705', side: 1, entry_price: 1020.0, exit_price: 1032.0,
                stop_pct: 0.0414, exit_reason: 'REVERSE_STRONG_FACT', execution_flag: 'OK',
                gross: 0.0118, net5: 0.0113
              }
            ]
          },
          'V03-M2-CrowdRev-H5': SAMPLE_RADAR.forward_score.strategies['V03-M2-CrowdRev-H5']
        }
      }
    }
    vi.stubGlobal('fetch', vi.fn(async () => ({ ok: true, json: async () => payload }) as Response))
    const w = mountRadar()
    await flushPromises()
    const t = w.text()
    expect(t).toContain('平多反手做空 · 次日开盘')
    expect(t).toContain('满期平仓信号 · 次日开盘离场')
    expect(t).toContain('下一交易日开盘价离场')
    expect(t).toContain('当晚 21:00 夜盘开盘平仓')
    expect(t).toContain('次一交易日 09:00 早盘开盘平仓')
    expect(t).toContain('10 个交易日（当晚 21:00 夜盘开盘平）')
    expect(t).toContain('5 个交易日（次日 09:00 早盘开盘平）')
    expect(t).toContain('已平仓结算交易明细')
    expect(t).toContain('反向强干货 · 当晚 21:00 夜盘开盘平仓')
    expect(t).toContain('2026-12-02 @ 1020')
    expect(t).toContain('2026-12-04 @ 1032')
    w.unmount()
  })

  it('旧版四品种信号没有 JD 卡片或未采集的概率和协方差字段', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => ({ ok: true, json: async () => SAMPLE_RADAR }) as Response))
    const w = mountRadar()
    await flushPromises()
    expect(w.findAll('.sig-grid .sig-card')).toHaveLength(4)
    expect(w.find('[aria-label="滚动收缩相关性矩阵"]').exists()).toBe(false)
    expect(w.text()).not.toContain('前瞻 Brier Score')
    w.unmount()
  })

  it('五品种 P2C 同时展示 JD 早盘时间、相关矩阵、C1 权重及前瞻概率', async () => {
    const instruments = ['FG', 'JM', 'LH', 'SA', 'JD']
    const probability = {
      p_prior: 0.55, p_post_entry: 0.63, p_post_current: 0.52, qkelly_ref_weight: 0.7,
      n_history: 28, smooth_exit_advisory: false, posterior_trace: [{ date: '2026-12-08', p_post_t: 0.52 }],
    }
    const m1 = 'V03-M1-FundTrend-H10'
    const payload = {
      ...SAMPLE_RADAR,
      protocol_version: 'V03-LIVE-P2C',
      latest_signal: {
        ...SAMPLE_RADAR.latest_signal,
        strategies: {
          ...SAMPLE_RADAR.latest_signal.strategies,
          [m1]: { ...SAMPLE_RADAR.latest_signal.strategies[m1],
            JD: { ...SAMPLE_RADAR.latest_signal.strategies[m1].LH, action: 'LONG', locked_contract: 'JD2703' } },
        },
        portfolio_risk_overlay: {
          status: 'OK', cov_date: '2026-12-08', instruments,
          corr_matrix_5var: instruments.map((_, i) => instruments.map((_, j) => i === j ? 1 : 0.12)),
          industrial_cluster_exposure_raw: 3, industrial_cluster_exposure_c1: 2.45,
          by_instrument: { JD: { c1_scale: 0.96, c1_weight_on_m1: 0.96, c1_weight_on_m3: 1.20 } },
        },
        bayes_probability_overlay: { by_instrument: { JD: probability } },
      },
      open_positions: {
        ...SAMPLE_RADAR.open_positions,
        [m1]: [{ ...SAMPLE_RADAR.open_positions[m1][0], instrument: 'JD', name: '鸡蛋 JD',
          locked_contract: 'JD2703', bayes_probability: probability }],
      },
      forward_score: {
        ...SAMPLE_RADAR.forward_score,
        bayes_brier_scoreboard: { eligible_trades: 1, settled_m1_trades: 2,
          scores: { p50: 0.25, p_prior: 0.2025, p_post_entry: 0.1369 } },
      },
    }
    vi.stubGlobal('fetch', vi.fn(async () => ({ ok: true, json: async () => payload }) as Response))
    const w = mountRadar()
    await flushPromises()
    expect(w.findAll('.sig-grid .sig-card')).toHaveLength(5)
    const matrix = w.get('[aria-label="滚动收缩相关性矩阵"]')
    expect(matrix.findAll('tbody td')).toHaveLength(25)
    expect(matrix.text()).toContain('0.12')
    expect(w.text()).toContain('3.00x → C1 2.45x')
    expect(w.text()).toContain('C1 参考 M1 0.96x')
    expect(w.text()).toContain('10 个交易日（次日 09:00 早盘开盘平）')
    expect(w.text()).toContain('先验 55.0% → 入场后验 63.0% → 当前 52.0%')
    expect(w.get('[data-testid="open-pos-inst"]').text()).toBe('鸡蛋 JD')
    expect(w.get('[data-testid="open-pos-prob"]').text()).toContain('先验 55.0% → 入场后验 63.0% → 当前 52.0%')
    expect(w.get('[data-testid="open-pos-prob"]').text()).toContain('更新 2026-12-08')
    expect(w.text()).toContain('封存概率覆盖 1 / 2 笔')
    expect(w.text()).toContain('0.1369')
    w.unmount()
  })

  it('在途表展示已发平仓信号等待次日开盘成交的 M2 持仓', async () => {
    const m2 = 'V03-M2-CrowdRev-H5'
    const payload = {
      ...SAMPLE_RADAR,
      open_positions: {
        ...SAMPLE_RADAR.open_positions,
        [m2]: [
          {
            instrument: 'LH', name: '生猪 LH', signal_date: '2026-12-17', session: 'evening',
            side: 'LONG', locked_contract: 'LH2703', entry_ref_price: 8780, entry_open_price: 8780,
            entry_date: '2026-12-18', latest_price_date: '2026-12-24', latest_close: 8615,
            held_days: 5, unrealized_net5: -0.0193, pending_state: 'EXIT_SIGNALED_WAIT_NEXT_OPEN',
            stop_pct: 0.0421, stop_close_price: 8410.36, horizon_trading_days: 5,
            sealed_at_bjt: '2026-12-17T20:06:05+08:00',
          },
        ],
      },
    }
    vi.stubGlobal('fetch', vi.fn(async () => ({ ok: true, json: async () => payload }) as Response))
    const w = mountRadar()
    await flushPromises()
    const table = w.get('[data-testid="open-positions-table"]').text()
    expect(table).toContain('LH2703')
    expect(table).toContain('已发平仓信号·待次日开盘')
    expect(w.get('[data-testid="m2-open-summary"]').text()).toContain('M2 做多 · 已发平仓信号')
    w.unmount()
  })

  it('在途卡片清晰展示方向、大号浮盈亏、进场时间与价格、最新收盘及持有进度', async () => {
    const m1 = 'V03-M1-FundTrend-H10'
    const m2 = 'V03-M2-CrowdRev-H5'
    const payload = {
      ...SAMPLE_RADAR,
      open_positions: {
        [m1]: [
          {
            instrument: 'FG', name: '玻璃 FG', signal_date: '2026-12-04', session: 'evening',
            side: 'SHORT', locked_contract: 'FG2703', entry_ref_price: 885, entry_open_price: 885,
            entry_date: '2026-12-07', latest_price_date: '2026-12-08', latest_close: 863,
            held_days: 2, unrealized_net5: 0.02435875, pending_state: 'HOLDING',
            stop_pct: 0.0468, stop_close_price: 926.42, horizon_trading_days: 10,
            sealed_at_bjt: '2026-12-04T20:06:02+08:00',
          },
        ],
        [m2]: [
          {
            instrument: 'LH', name: '生猪 LH', signal_date: '2026-12-08', session: 'evening',
            side: 'SHORT', locked_contract: 'LH2703', entry_ref_price: 9055, entry_open_price: null,
            entry_date: null, latest_price_date: null, latest_close: null,
            held_days: null, unrealized_net5: null, pending_state: 'AWAITING_NEXT_OPEN',
            stop_pct: 0.05, stop_close_price: 9507.75, horizon_trading_days: 5,
            sealed_at_bjt: '2026-12-08T20:06:02+08:00',
          },
        ],
      },
    }
    vi.stubGlobal('fetch', vi.fn(async () => ({ ok: true, json: async () => payload }) as Response))
    const w = mountRadar()
    await flushPromises()
    const m1Box = w.get('[data-testid="m1-open-summary"]')
    expect(m1Box.text()).toContain('M1 在途 — 做空中')
    expect(m1Box.text()).toContain('+2.44%')
    expect(m1Box.text()).toContain('2026-12-07 @ 885')
    expect(m1Box.text()).toContain('863 · FG2703')
    expect(m1Box.text()).toContain('已持 2 个交易日 · 还剩 8 日')
    expect(m1Box.text()).toContain('涨破 926.42 触发平仓')

    const m2Box = w.get('[data-testid="m2-open-summary"]')
    expect(m2Box.text()).toContain('M2 预约 — 待开盘做空')
    expect(m2Box.text()).toContain('待开盘成交')
    expect(m2Box.text()).toContain('信号 2026-12-08 · 参考 @ 9,055')
    w.unmount()
  })

  it('分页展示快讯，切换筛选或每页条数后回到第一页', async () => {
    const hardFacts = Array.from({ length: 9 }, (_, i) => ({
      ...SAMPLE_RADAR.latest_signal.labeled_items[2],
      id: `fact-${i}`,
      inst: i < 7 ? 'LH' : 'SA',
      title: `供需干货 ${i + 1}`,
    }))
    const opinions = Array.from({ length: 3 }, (_, i) => ({
      ...SAMPLE_RADAR.latest_signal.labeled_items[0],
      id: `opinion-${i}`,
      title: `宏观快讯 ${i + 1}`,
    }))
    const items = reactive([...hardFacts, ...opinions])
    const payload = {
      ...SAMPLE_RADAR,
      latest_signal: { ...SAMPLE_RADAR.latest_signal, labeled_items: items },
    }
    vi.stubGlobal('fetch', vi.fn(async () => ({ ok: true, json: async () => payload }) as Response))

    const w = mountRadar(document.body)
    try {
      await flushPromises()
      const pager = w.get('[data-testid="news-pager"]')
      const allButton = w.get('[data-testid="btn-all-items"]')
      const hardButton = w.get('[data-testid="btn-hard-only"]')
      const titles = () => w.findAll('.news-card .news-title').map(card => card.text())
      const allTitles = items.map(item => item.title)

      expect(hardButton.text()).toContain('(9)')
      expect(allButton.text()).toContain('(12)')
      expect(pager.get('.el-pagination__total').text()).toContain('9')
      expect(titles()).toEqual(allTitles.slice(0, 5))
      await pager.get('.btn-next').trigger('click')
      expect(titles()).toEqual(allTitles.slice(5, 9))

      await allButton.trigger('click')
      expect(pager.get('.el-pagination__total').text()).toContain('12')
      expect(titles()).toEqual(allTitles.slice(0, 5))
      await pager.get('.btn-next').trigger('click')
      await hardButton.trigger('click')
      expect(titles()).toEqual(allTitles.slice(0, 5))

      await allButton.trigger('click')
      await pager.get('.btn-next').trigger('click')
      const hogButton = w.findAll('.filter-group .seg-btn').find(button => button.text() === '生猪 LH')!
      await hogButton.trigger('click')
      expect(titles()).toEqual(allTitles.slice(0, 5))
      expect(pager.get('.el-pagination__total').text()).toContain('10')
      expect(hardButton.text()).toContain('(9)')
      expect(allButton.text()).toContain('(12)')

      await w.get('.filter-group .seg-bar:nth-child(2) button').trigger('click')
      await pager.get('.btn-next').trigger('click')
      await selectPageSize(pager, 10)
      expect(titles()).toEqual(allTitles.slice(0, 10))
      await pager.get('.btn-next').trigger('click')
      expect(titles()).toEqual(allTitles.slice(10))

      items.splice(8)
      await nextTick()
      expect(titles()).toEqual(allTitles.slice(0, 8))
      items.splice(0)
      await nextTick()
      expect(w.find('[data-testid="news-pager"]').exists()).toBe(false)
    } finally {
      w.unmount()
    }
  })

  it('分页展示盘前锁定记录，调整条数回到第一页且数据缩减时保留有效页', async () => {
    const history = reactive(Array.from({ length: 12 }, (_, i) => ({
      ...SAMPLE_RADAR.ledger_history[0],
      signal_date: `2026-12-${String(12 - i).padStart(2, '0')}`,
    })))
    const payload = { ...SAMPLE_RADAR, ledger_history: history, ledger_total_entries: 19 }
    vi.stubGlobal('fetch', vi.fn(async () => ({ ok: true, json: async () => payload }) as Response))

    const w = mountRadar(document.body)
    try {
      await flushPromises()
      const pager = w.get('[data-testid="ledger-pager"]')
      const dates = () => w.findAll('[data-testid="sealed-ledger"] tbody tr').map(row => row.get('td').text())
      const allDates = history.map(entry => entry.signal_date)

      expect(pager.get('.el-pagination__total').text()).toContain('12')
      expect(dates()).toEqual(allDates.slice(0, 5))
      await pager.get('.btn-next').trigger('click')
      expect(dates()).toEqual(allDates.slice(5, 10))
      await selectPageSize(pager, 10)
      expect(dates()).toEqual(allDates.slice(0, 10))
      await pager.get('.btn-next').trigger('click')
      expect(dates()).toEqual(allDates.slice(10))

      await selectPageSize(pager, 5)
      await pager.get('.btn-next').trigger('click')
      await pager.get('.btn-next').trigger('click')
      expect(dates()).toEqual(allDates.slice(10))
      history.splice(8)
      await nextTick()
      expect(dates()).toEqual(allDates.slice(5, 8))
      history.splice(0)
      await nextTick()
      expect(w.find('[data-testid="ledger-pager"]').exists()).toBe(false)
      expect(dates()).toEqual([])
    } finally {
      w.unmount()
    }
  })

  it('静态 JSON 读取失败时显示明确错误提示而非白屏', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => ({ ok: false, status: 404 }) as Response))
    const w = mountRadar()
    await flushPromises()
    expect(w.find('.err').exists()).toBe(true)
    expect(w.text()).toContain('HTTP 404')
    w.unmount()
  })
})
