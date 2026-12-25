#!/usr/bin/env python3
"""套利监控独立前瞻纸面记账闭环引擎（DEC-274）。

零外部依赖（仅用 Python 标准库），严格点时零前视：
- 输入：由 PostgreSQL 导出的 `monitor.csv`（`spread_monitor_daily`）与 `prices.csv`（`price_history` 去重后日结算价）；
- 输出：`paper_trades.csv` 供 `load-spread-paper-ledger.sql` 原子装载进 `spread_paper_trades`；
- 平行维护两本账本：
  1. `S_GUARDED`：5 个观察池（SC / FG-SA / LH / I / JD）+ 不可滚仓负价差正套硬拦截
     + 同品种同向跨月当日只留 1 组最优代表合约 + 1% 单笔 / 6% 并发风险帽；
  2. `S_RAW_ALL`：全 12 池无护栏对照组，用于直接检验护栏真实前瞻增量。

统一成交与出场口径（运营者 2026-12-25 拍板）：
- T 日收盘出 `⚡` 进场信号 → T+1 交易日双腿结算价成交（扣双边 5 bps = 0.0005）；
- S1 缓冲止损（当年极值外扩 0.5 × 历年常态 MAE，止损距离地板 1.5% 腿价）；
- 回归当年区间中线（pair_position 穿过 0.50）止盈；
- 距先到期腿可交易窗口止点剩余 <=15 个工作日触发交割红线强平，杜绝僵尸持仓。
"""

from __future__ import annotations

import argparse
import csv
import datetime as dt
import re
from collections import defaultdict
from dataclasses import dataclass

WATCH_POOLS = {"SC", "FG-SA", "LH", "I", "JD"}
FRICTION_5BPS = 0.0005
RISK_BUDGET_PER_TRADE = 0.01
RISK_CAP_TOTAL = 0.06
STOP_DIST_FLOOR_PCT = 0.015
REDLINE_DAYS = 15
TURN_BAND = 0.03

# 与 rust/apps/api/src/spread_analytics/monitor.rs 保持逐字一致的回撤档位
RETREAT_BY_POOL = {
    "JM": 0.20,
    "JD": 0.05,
    "FU": 0.05,
    "FG-SA": 0.08,
}
DEFAULT_RETREAT = 0.10

# 官方交易所集中注销月（与 frontend/src/spreadRiskGuard.ts 一致）
CANCEL_MONTHS = {
    "MA": {5, 11},
    "I": {3, 9},
    "FG": {1, 3, 5, 7, 9, 11},
    "SA": {1, 3, 5, 7, 9, 11},
}

CONTRACT_YM_RE = re.compile(r"(\d{2})(\d{2})$")

OUT_FIELDS = [
    "workspace_id",
    "book",
    "signal_date",
    "pool",
    "instrument_1",
    "contract_1",
    "instrument_2",
    "contract_2",
    "is_cross_variety",
    "direction",
    "status",
    "risk_budget_pct",
    "position_weight",
    "signal_spread",
    "s1_stop_level",
    "target_mid_level",
    "stop_distance_pts",
    "entry_date",
    "entry_spread",
    "entry_leg_ref_price",
    "latest_date",
    "latest_spread",
    "latest_days_left",
    "held_days",
    "exit_trigger_date",
    "exit_reason",
    "exit_date",
    "exit_spread",
    "pnl_points",
    "gross_return",
    "net_return_5bps",
    "weighted_net_return",
    "note",
]


def parse_float(val: str | None) -> float | None:
    if val is None:
        return None
    s = val.strip()
    if not s or s.lower() in {"nan", "none", "null"}:
        return None
    return float(s)


def parse_int(val: str | None) -> int | None:
    if val is None:
        return None
    s = val.strip()
    if not s:
        return None
    return int(float(s))


def parse_bool(val: str | None) -> bool:
    return str(val or "").strip().lower() in {"t", "true", "1", "yes"}


def parse_contract_ym(contract: str) -> tuple[int, int] | None:
    m = CONTRACT_YM_RE.search(contract.strip())
    if not m:
        return None
    yy, mm = int(m.group(1)), int(m.group(2))
    if not (1 <= mm <= 12):
        return None
    return 2000 + yy, mm


def last_weekday_of_prev_month(year: int, month: int) -> dt.date:
    """与 rust/crates/database/src/spread_analytics.rs 窗口止点一致：交割月前一月最后一个工作日。"""
    first_of_delivery = dt.date(year, month, 1)
    day = first_of_delivery - dt.timedelta(days=1)
    while day.weekday() >= 5:
        day -= dt.timedelta(days=1)
    return day


def weekdays_between(start: dt.date, end: dt.date) -> int:
    if end <= start:
        return 0
    days = 0
    cur = start + dt.timedelta(days=1)
    while cur <= end:
        if cur.weekday() < 5:
            days += 1
        cur += dt.timedelta(days=1)
    return days


def days_left_for_pair(trade_date: dt.date, c1: str, c2: str) -> int | None:
    ends: list[dt.date] = []
    for code in (c1, c2):
        ym = parse_contract_ym(code)
        if ym is None:
            return None
        ends.append(last_weekday_of_prev_month(ym[0], ym[1]))
    window_end = min(ends)
    return weekdays_between(trade_date, window_end)


def pool_of(inst1: str, inst2: str, is_cross: bool) -> str:
    return f"{inst1}-{inst2}" if is_cross else inst1


def is_rollable(inst: str, c1: str, c2: str, is_cross: bool) -> bool:
    """严格对齐 frontend/src/spreadRiskGuard.ts 的官方仓单滚仓制度。"""
    if is_cross:
        return False
    if inst == "SC":
        return True
    if inst == "FU":
        a, b = parse_contract_ym(c1), parse_contract_ym(c2)
        if a is None or b is None:
            return False
        gap = (b[0] - a[0]) * 12 + (b[1] - a[1])
        return 0 < gap <= 12
    if inst in CANCEL_MONTHS:
        a, b = parse_contract_ym(c1), parse_contract_ym(c2)
        if a is None or b is None:
            return False
        start = a[0] * 12 + (a[1] - 1)
        end = b[0] * 12 + (b[1] - 1)
        if end <= start:
            return False
        cancels = CANCEL_MONTHS[inst]
        for idx in range(start, end):
            if (idx % 12) + 1 in cancels:
                return False
        return True
    # JM(逐月注销), LH/JD/AP(生鲜不可储), IH(现金交割) 均不可滚仓
    return False


def is_non_rollable_neg_long(
    inst1: str, c1: str, c2: str, is_cross: bool, direction: str, spread: float
) -> bool:
    if is_cross or direction != "LONG_SPREAD" or spread >= 0:
        return False
    if inst1 in {"IH"}:
        return False
    return not is_rollable(inst1, c1, c2, is_cross)


def detect_qualified_entry(row: dict) -> tuple[str, float | None, float | None, float | None] | None:
    """判定该行是否满足正规 `⚡ 进场`（今日刚拐头 × 首次穿线 × 合格门 drift>0 × 未进红线）。

    返回 (direction, s1_stop_level, target_mid_level, stop_distance_pts) 或 None。
    """
    pos = row["pair_position"]
    prev_pos = row["prev_pair_position"]
    lo20 = row["pair_pos_lo20"]
    hi20 = row["pair_pos_hi20"]
    if pos is None or prev_pos is None:
        return None
    days_left = row["days_left"]
    if days_left is None or days_left <= REDLINE_DAYS:
        return None

    pool = pool_of(row["instrument_1"], row["instrument_2"], row["is_cross_variety"])
    retreat = RETREAT_BY_POOL.get(pool, DEFAULT_RETREAT)
    spread = row["spread"]
    pair_low = row["pair_low"]
    pair_high = row["pair_high"]
    mid_level = 0.5 * (pair_low + pair_high)

    # 低位拐头 → 做多价差 (LONG_SPREAD)
    low_turn = (
        lo20 is not None
        and lo20 <= TURN_BAND
        and pos >= lo20 + retreat
        and prev_pos < lo20 + retreat
        and row["turn_crosses_low_20"] == 1
    )
    # 高位拐头 → 做空价差 (SHORT_SPREAD)
    high_turn = (
        hi20 is not None
        and hi20 >= 1.0 - TURN_BAND
        and pos <= hi20 - retreat
        and prev_pos > hi20 - retreat
        and row["turn_crosses_high_20"] == 1
    )

    candidates: list[tuple[str, float | None, float | None]] = []
    if low_turn:
        drift = row["revert_low_drift"]
        mae = row["revert_low_mae"]
        n_samp = row["revert_low_n"] or 0
        if drift is not None and drift > 0 and n_samp > 0:
            candidates.append(("LONG_SPREAD", pair_low, mae))
    if high_turn:
        drift = row["revert_high_drift"]
        mae = row["revert_high_mae"]
        n_samp = row["revert_high_n"] or 0
        if drift is not None and drift > 0 and n_samp > 0:
            candidates.append(("SHORT_SPREAD", pair_high, mae))

    if not candidates:
        return None

    direction, extreme, mae = candidates[0]
    buffer = 0.5 * abs(mae) if mae is not None else 0.0
    if direction == "LONG_SPREAD":
        s1_stop = extreme - buffer
        stop_dist = max(0.0, spread - s1_stop)
    else:
        s1_stop = extreme + buffer
        stop_dist = max(0.0, s1_stop - spread)
    return direction, s1_stop, mid_level, stop_dist


@dataclass
class PaperTrade:
    workspace_id: str
    book: str
    signal_date: dt.date
    pool: str
    instrument_1: str
    contract_1: str
    instrument_2: str
    contract_2: str
    is_cross_variety: bool
    direction: str
    status: str
    risk_budget_pct: float
    position_weight: float | None
    signal_spread: float
    s1_stop_level: float | None
    target_mid_level: float | None
    stop_distance_pts: float | None
    entry_date: dt.date | None = None
    entry_spread: float | None = None
    entry_leg_ref_price: float | None = None
    latest_date: dt.date | None = None
    latest_spread: float | None = None
    latest_days_left: int | None = None
    held_days: int = 0
    exit_trigger_date: dt.date | None = None
    exit_reason: str | None = None
    exit_date: dt.date | None = None
    exit_spread: float | None = None
    pnl_points: float | None = None
    gross_return: float | None = None
    net_return_5bps: float | None = None
    weighted_net_return: float | None = None
    note: str = ""

    @property
    def pair_key(self) -> tuple[str, str]:
        return self.contract_1, self.contract_2

    @property
    def side_sign(self) -> float:
        return 1.0 if self.direction == "LONG_SPREAD" else -1.0

    def is_active(self) -> bool:
        return self.status in {"PENDING_ENTRY", "OPEN", "PENDING_EXIT"}

    def to_csv_row(self) -> dict[str, str]:
        def f(v: float | None) -> str:
            return "" if v is None else f"{v:.8f}".rstrip("0").rstrip(".")

        def d(v: dt.date | None) -> str:
            return "" if v is None else v.isoformat()

        return {
            "workspace_id": self.workspace_id,
            "book": self.book,
            "signal_date": self.signal_date.isoformat(),
            "pool": self.pool,
            "instrument_1": self.instrument_1,
            "contract_1": self.contract_1,
            "instrument_2": self.instrument_2,
            "contract_2": self.contract_2,
            "is_cross_variety": "true" if self.is_cross_variety else "false",
            "direction": self.direction,
            "status": self.status,
            "risk_budget_pct": f(self.risk_budget_pct),
            "position_weight": f(self.position_weight),
            "signal_spread": f(self.signal_spread),
            "s1_stop_level": f(self.s1_stop_level),
            "target_mid_level": f(self.target_mid_level),
            "stop_distance_pts": f(self.stop_distance_pts),
            "entry_date": d(self.entry_date),
            "entry_spread": f(self.entry_spread),
            "entry_leg_ref_price": f(self.entry_leg_ref_price),
            "latest_date": d(self.latest_date),
            "latest_spread": f(self.latest_spread),
            "latest_days_left": "" if self.latest_days_left is None else str(self.latest_days_left),
            "held_days": str(self.held_days),
            "exit_trigger_date": d(self.exit_trigger_date),
            "exit_reason": self.exit_reason or "",
            "exit_date": d(self.exit_date),
            "exit_spread": f(self.exit_spread),
            "pnl_points": f(self.pnl_points),
            "gross_return": f(self.gross_return),
            "net_return_5bps": f(self.net_return_5bps),
            "weighted_net_return": f(self.weighted_net_return),
            "note": self.note,
        }


def compute_returns(trade: PaperTrade, cur_spread: float) -> tuple[float, float, float, float]:
    pnl_pts = trade.side_sign * (cur_spread - (trade.entry_spread or 0.0))
    ref_px = trade.entry_leg_ref_price or 0.0
    gross = (pnl_pts / ref_px) if ref_px > 0 else 0.0
    net5 = gross - FRICTION_5BPS
    weight = trade.position_weight if trade.position_weight is not None else 1.0
    return pnl_pts, gross, net5, weight * net5


def compute_weight(stop_dist_pts: float | None, leg_ref_px: float) -> float:
    if leg_ref_px <= 0:
        return 1.0
    stop_pct = (
        stop_dist_pts / leg_ref_px
        if (stop_dist_pts is not None and stop_dist_pts > 0)
        else STOP_DIST_FLOOR_PCT
    )
    eff_stop = max(stop_pct, STOP_DIST_FLOOR_PCT)
    return min(1.0, RISK_BUDGET_PER_TRADE / eff_stop)


def simulate_book(
    workspace_id: str,
    book: str,
    monitor_by_date: dict[dt.date, list[dict]],
    prices: dict[tuple[dt.date, str], float],
    start_date: dt.date,
) -> list[PaperTrade]:
    """按交易日严格顺序模拟单本账本（`S_GUARDED` 或 `S_RAW_ALL`）。"""
    guarded = book == "S_GUARDED"
    all_dates = sorted(d for d in monitor_by_date.keys() if d >= start_date)
    trades: list[PaperTrade] = []

    for today in all_dates:
        today_rows = monitor_by_date.get(today, [])
        row_by_pair = {(r["contract_1"], r["contract_2"]): r for r in today_rows}

        # 1. 先执行昨日挂出的 PENDING_EXIT（以今日双腿结算价离场）
        for tr in trades:
            if tr.status != "PENDING_EXIT":
                continue
            p1 = prices.get((today, tr.contract_1))
            p2 = prices.get((today, tr.contract_2))
            if p1 is not None and p2 is not None:
                exit_sp = p1 - p2
                tr.exit_date = today
                tr.exit_spread = exit_sp
                tr.latest_date = today
                tr.latest_spread = exit_sp
                tr.held_days += 1
                tr.latest_days_left = days_left_for_pair(today, tr.contract_1, tr.contract_2)
                tr.pnl_points, tr.gross_return, tr.net_return_5bps, tr.weighted_net_return = (
                    compute_returns(tr, exit_sp)
                )
                tr.status = "CLOSED"
            elif tr.latest_spread is not None:
                # 若合约已停止交易/无当日行情，按最后可用结算价封账，绝不留僵尸单
                tr.exit_date = tr.latest_date or today
                tr.exit_spread = tr.latest_spread
                tr.exit_reason = tr.exit_reason or "CONTRACT_ENDED"
                tr.pnl_points, tr.gross_return, tr.net_return_5bps, tr.weighted_net_return = (
                    compute_returns(tr, tr.latest_spread)
                )
                tr.status = "CLOSED"

        # 2. 执行昨日挂出的 PENDING_ENTRY（以今日双腿结算价进场）
        for tr in trades:
            if tr.status != "PENDING_ENTRY":
                continue
            p1 = prices.get((today, tr.contract_1))
            p2 = prices.get((today, tr.contract_2))
            if p1 is None or p2 is None or p1 <= 0 or p2 <= 0:
                continue
            entry_sp = p1 - p2
            ref_px = 0.5 * (abs(p1) + abs(p2))
            tr.entry_date = today
            tr.entry_spread = entry_sp
            tr.entry_leg_ref_price = ref_px
            if tr.s1_stop_level is not None:
                dist = (
                    max(0.0, entry_sp - tr.s1_stop_level)
                    if tr.direction == "LONG_SPREAD"
                    else max(0.0, tr.s1_stop_level - entry_sp)
                )
                tr.stop_distance_pts = dist
            tr.position_weight = compute_weight(tr.stop_distance_pts, ref_px)
            tr.latest_date = today
            tr.latest_spread = entry_sp
            tr.latest_days_left = days_left_for_pair(today, tr.contract_1, tr.contract_2)
            tr.held_days = 1
            tr.pnl_points, tr.gross_return, tr.net_return_5bps, tr.weighted_net_return = (
                compute_returns(tr, entry_sp)
            )
            tr.status = "OPEN"

        # 3. 对所有在途 OPEN 持仓做当日收盘盯市与离场判定
        for tr in trades:
            if tr.status != "OPEN":
                continue
            p1 = prices.get((today, tr.contract_1))
            p2 = prices.get((today, tr.contract_2))
            if p1 is not None and p2 is not None:
                cur_sp = p1 - p2
                if tr.latest_date != today:
                    tr.held_days += 1
                tr.latest_date = today
                tr.latest_spread = cur_sp
                tr.pnl_points, tr.gross_return, tr.net_return_5bps, tr.weighted_net_return = (
                    compute_returns(tr, cur_sp)
                )
            else:
                dleft = days_left_for_pair(today, tr.contract_1, tr.contract_2)
                if dleft is not None and dleft <= 0 and tr.latest_spread is not None:
                    tr.exit_trigger_date = today
                    tr.exit_date = tr.latest_date or today
                    tr.exit_spread = tr.latest_spread
                    tr.exit_reason = "CONTRACT_ENDED"
                    tr.status = "CLOSED"
                continue

            dleft = days_left_for_pair(today, tr.contract_1, tr.contract_2)
            tr.latest_days_left = dleft
            mon = row_by_pair.get(tr.pair_key)
            pair_pos = mon["pair_position"] if mon else None

            reason: str | None = None
            if dleft is not None and dleft <= REDLINE_DAYS:
                reason = "REDLINE_15D"
            elif tr.s1_stop_level is not None and (
                (tr.direction == "LONG_SPREAD" and tr.latest_spread <= tr.s1_stop_level)
                or (tr.direction == "SHORT_SPREAD" and tr.latest_spread >= tr.s1_stop_level)
            ):
                reason = "STOP_S1"
            elif pair_pos is not None and (
                (tr.direction == "LONG_SPREAD" and pair_pos >= 0.50)
                or (tr.direction == "SHORT_SPREAD" and pair_pos <= 0.50)
            ):
                reason = "TARGET_MID_50"

            if reason is not None:
                tr.exit_trigger_date = today
                tr.exit_reason = reason
                tr.status = "PENDING_EXIT"

        # 4. 扫描当日新信号（严格点时，信号日盘后挂出，T+1 日结算价进场）
        active_pairs = {tr.pair_key for tr in trades if tr.is_active()}
        active_inst_dirs = {
            (tr.instrument_1, tr.direction)
            for tr in trades
            if tr.is_active() and not tr.is_cross_variety
        }

        day_candidates: list[tuple[dict, str, float | None, float | None, float | None]] = []
        for r in today_rows:
            pair_key = (r["contract_1"], r["contract_2"])
            if pair_key in active_pairs:
                continue
            entry = detect_qualified_entry(r)
            if entry is None:
                continue
            direction, s1_stop, target_mid, stop_dist = entry
            pool = pool_of(r["instrument_1"], r["instrument_2"], r["is_cross_variety"])
            if guarded:
                if pool not in WATCH_POOLS:
                    continue
                if is_non_rollable_neg_long(
                    r["instrument_1"],
                    r["contract_1"],
                    r["contract_2"],
                    r["is_cross_variety"],
                    direction,
                    r["spread"],
                ):
                    continue
                if not r["is_cross_variety"] and (r["instrument_1"], direction) in active_inst_dirs:
                    continue
            day_candidates.append((r, direction, s1_stop, target_mid, stop_dist))

        # S_GUARDED 同品种同方向当日去重：只选离交割红线最远的 1 组代表合约
        if guarded and day_candidates:
            selected: list[tuple[dict, str, float | None, float | None, float | None]] = []
            by_inst_dir: dict[tuple[str, str], list[tuple[dict, str, float | None, float | None, float | None]]] = defaultdict(list)
            for cand in day_candidates:
                r, direction, *_ = cand
                if r["is_cross_variety"]:
                    selected.append(cand)
                else:
                    by_inst_dir[(r["instrument_1"], direction)].append(cand)
            for group in by_inst_dir.values():
                group.sort(
                    key=lambda x: (
                        -(x[0]["days_left"] or 0),
                        x[0]["contract_1"],
                        x[0]["contract_2"],
                    )
                )
                selected.append(group[0])
            selected.sort(
                key=lambda x: (x[0]["instrument_1"], x[0]["contract_1"], x[0]["contract_2"])
            )
            day_candidates = selected

        for r, direction, s1_stop, target_mid, stop_dist in day_candidates:
            pool = pool_of(r["instrument_1"], r["instrument_2"], r["is_cross_variety"])
            active_risk = sum(tr.risk_budget_pct for tr in trades if tr.is_active())
            if guarded and active_risk + RISK_BUDGET_PER_TRADE > RISK_CAP_TOTAL + 1e-9:
                trades.append(
                    PaperTrade(
                        workspace_id=workspace_id,
                        book=book,
                        signal_date=today,
                        pool=pool,
                        instrument_1=r["instrument_1"],
                        contract_1=r["contract_1"],
                        instrument_2=r["instrument_2"],
                        contract_2=r["contract_2"],
                        is_cross_variety=r["is_cross_variety"],
                        direction=direction,
                        status="SKIPPED_RISK_CAP",
                        risk_budget_pct=0.0,
                        position_weight=0.0,
                        signal_spread=r["spread"],
                        s1_stop_level=s1_stop,
                        target_mid_level=target_mid,
                        stop_distance_pts=stop_dist,
                        latest_date=today,
                        latest_spread=r["spread"],
                        latest_days_left=r["days_left"],
                        exit_reason="RISK_CAP_6PCT",
                        note=f"并发在途风险已达 {active_risk * 100:.0f}%（上限 6%），按纪律跳过",
                    )
                )
                continue

            trades.append(
                PaperTrade(
                    workspace_id=workspace_id,
                    book=book,
                    signal_date=today,
                    pool=pool,
                    instrument_1=r["instrument_1"],
                    contract_1=r["contract_1"],
                    instrument_2=r["instrument_2"],
                    contract_2=r["contract_2"],
                    is_cross_variety=r["is_cross_variety"],
                    direction=direction,
                    status="PENDING_ENTRY",
                    risk_budget_pct=RISK_BUDGET_PER_TRADE,
                    position_weight=None,
                    signal_spread=r["spread"],
                    s1_stop_level=s1_stop,
                    target_mid_level=target_mid,
                    stop_distance_pts=stop_dist,
                    latest_date=today,
                    latest_spread=r["spread"],
                    latest_days_left=r["days_left"],
                    note="护栏精选代表单" if guarded else "全池无护栏对照",
                )
            )
            active_pairs.add((r["contract_1"], r["contract_2"]))
            if not r["is_cross_variety"]:
                active_inst_dirs.add((r["instrument_1"], direction))

    return trades


def load_monitor_csv(path: str) -> dict[str, dict[dt.date, list[dict]]]:
    by_ws: dict[str, dict[dt.date, list[dict]]] = defaultdict(lambda: defaultdict(list))
    with open(path, encoding="utf-8", newline="") as fh:
        for raw in csv.DictReader(fh):
            ws = raw["workspace_id"].strip()
            td = dt.date.fromisoformat(raw["trade_date"].strip())
            c1 = raw["contract_1"].strip()
            c2 = raw["contract_2"].strip()
            by_ws[ws][td].append(
                {
                    "trade_date": td,
                    "instrument_1": raw["instrument_1"].strip(),
                    "contract_1": c1,
                    "instrument_2": raw["instrument_2"].strip(),
                    "contract_2": c2,
                    "is_cross_variety": parse_bool(raw["is_cross_variety"]),
                    "spread": float(raw["spread"]),
                    "pair_low": float(raw["pair_low"]),
                    "pair_high": float(raw["pair_high"]),
                    "pair_position": parse_float(raw.get("pair_position")),
                    "prev_pair_position": parse_float(raw.get("prev_pair_position")),
                    "pair_pos_lo20": parse_float(raw.get("pair_pos_lo20")),
                    "pair_pos_hi20": parse_float(raw.get("pair_pos_hi20")),
                    "turn_crosses_low_20": parse_int(raw.get("turn_crosses_low_20")),
                    "turn_crosses_high_20": parse_int(raw.get("turn_crosses_high_20")),
                    "revert_low_n": parse_int(raw.get("revert_low_n")),
                    "revert_low_drift": parse_float(raw.get("revert_low_drift")),
                    "revert_low_mae": parse_float(raw.get("revert_low_mae")),
                    "revert_high_n": parse_int(raw.get("revert_high_n")),
                    "revert_high_drift": parse_float(raw.get("revert_high_drift")),
                    "revert_high_mae": parse_float(raw.get("revert_high_mae")),
                    "days_left": days_left_for_pair(td, c1, c2),
                }
            )
    return by_ws


def load_prices_csv(path: str) -> dict[str, dict[tuple[dt.date, str], float]]:
    by_ws: dict[str, dict[tuple[dt.date, str], float]] = defaultdict(dict)
    with open(path, encoding="utf-8", newline="") as fh:
        for raw in csv.DictReader(fh):
            ws = raw["workspace_id"].strip()
            td = dt.date.fromisoformat(raw["trade_date"].strip())
            contract = raw["contract"].strip()
            px = parse_float(raw.get("settlement_price"))
            if px is not None and px > 0:
                by_ws[ws][(td, contract)] = px
    return by_ws


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--monitor-csv", required=True)
    parser.add_argument("--prices-csv", required=True)
    parser.add_argument("--out", required=True)
    parser.add_argument("--start-date", default="2026-12-01")
    args = parser.parse_args()

    start = dt.date.fromisoformat(args.start_date)
    monitor_by_ws = load_monitor_csv(args.monitor_csv)
    prices_by_ws = load_prices_csv(args.prices_csv)

    all_trades: list[PaperTrade] = []
    for ws, mon_by_date in monitor_by_ws.items():
        ws_prices = prices_by_ws.get(ws, {})
        for book in ("S_GUARDED", "S_RAW_ALL"):
            all_trades.extend(simulate_book(ws, book, mon_by_date, ws_prices, start))

    with open(args.out, "w", encoding="utf-8", newline="") as fh:
        writer = csv.DictWriter(fh, fieldnames=OUT_FIELDS)
        writer.writeheader()
        for tr in all_trades:
            writer.writerow(tr.to_csv_row())

    guarded_cnt = sum(1 for t in all_trades if t.book == "S_GUARDED")
    raw_cnt = sum(1 for t in all_trades if t.book == "S_RAW_ALL")
    print(f"SPREAD_PAPER_LEDGER_OK start={start} S_GUARDED={guarded_cnt} S_RAW_ALL={raw_cnt}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
