from __future__ import annotations

import datetime as dt
import importlib.util
import sys
from pathlib import Path

import pytest

SCRIPT = (
    Path(__file__).resolve().parents[2] / "deploy" / "collector" / "update-spread-paper-ledger.py"
)


def load_module():
    spec = importlib.util.spec_from_file_location("update_spread_paper_ledger", SCRIPT)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def make_row(
    mod,
    td: dt.date,
    inst1: str,
    c1: str,
    inst2: str,
    c2: str,
    spread: float,
    pair_low: float,
    pair_high: float,
    pair_pos: float,
    prev_pos: float,
    *,
    is_cross: bool = False,
    lo20: float | None = None,
    hi20: float | None = None,
    cross_lo: int = 0,
    cross_hi: int = 0,
    drift_lo: float | None = 10.0,
    mae_lo: float | None = 20.0,
    drift_hi: float | None = 10.0,
    mae_hi: float | None = 20.0,
):
    return {
        "trade_date": td,
        "instrument_1": inst1,
        "contract_1": c1,
        "instrument_2": inst2,
        "contract_2": c2,
        "is_cross_variety": is_cross,
        "spread": spread,
        "pair_low": pair_low,
        "pair_high": pair_high,
        "pair_position": pair_pos,
        "prev_pair_position": prev_pos,
        "pair_pos_lo20": lo20,
        "pair_pos_hi20": hi20,
        "turn_crosses_low_20": cross_lo,
        "turn_crosses_high_20": cross_hi,
        "revert_low_n": 5,
        "revert_low_drift": drift_lo,
        "revert_low_mae": mae_lo,
        "revert_high_n": 5,
        "revert_high_drift": drift_hi,
        "revert_high_mae": mae_hi,
        "days_left": mod.days_left_for_pair(td, c1, c2),
    }


def test_t_plus_1_entry_and_midline_take_profit():
    mod = load_module()
    d1 = dt.date(2026, 12, 1)
    d2 = dt.date(2026, 12, 2)
    d3 = dt.date(2026, 12, 3)
    d4 = dt.date(2026, 12, 4)
    mon = {
        d1: [
            make_row(
                mod,
                d1,
                "SC",
                "SC2703",
                "SC",
                "SC2704",
                -10,
                -20,
                20,
                0.25,
                0.08,
                lo20=0.0,
                cross_lo=1,
            )
        ],
        d2: [
            make_row(
                mod,
                d2,
                "SC",
                "SC2703",
                "SC",
                "SC2704",
                -8,
                -20,
                20,
                0.30,
                0.25,
                lo20=0.0,
                cross_lo=0,
            )
        ],
        d3: [
            make_row(
                mod,
                d3,
                "SC",
                "SC2703",
                "SC",
                "SC2704",
                2,
                -20,
                20,
                0.55,
                0.30,
                lo20=0.0,
                cross_lo=0,
            )
        ],
        d4: [
            make_row(
                mod,
                d4,
                "SC",
                "SC2703",
                "SC",
                "SC2704",
                4,
                -20,
                20,
                0.60,
                0.55,
                lo20=0.0,
                cross_lo=0,
            )
        ],
    }
    prices = {
        (d2, "SC2703"): 500.0,
        (d2, "SC2704"): 508.0,
        (d3, "SC2703"): 510.0,
        (d3, "SC2704"): 508.0,
        (d4, "SC2703"): 512.0,
        (d4, "SC2704"): 508.0,
    }
    trades = mod.simulate_book("ws", "S_GUARDED", mon, prices, d1)
    assert len(trades) == 1
    tr = trades[0]
    assert tr.status == "CLOSED"
    assert tr.entry_date == d2
    assert tr.entry_spread == pytest.approx(-8.0)
    assert tr.exit_trigger_date == d3
    assert tr.exit_reason == "TARGET_MID_50"
    assert tr.exit_date == d4
    assert tr.exit_spread == pytest.approx(4.0)
    assert tr.pnl_points == pytest.approx(12.0)
    assert tr.net_return_5bps > 0


def test_s1_stop_loss_triggers_next_day_exit():
    mod = load_module()
    d1 = dt.date(2026, 12, 1)
    d2 = dt.date(2026, 12, 2)
    d3 = dt.date(2026, 12, 3)
    d4 = dt.date(2026, 12, 4)
    # 极端位 -20，MAE=20 => S1 缓冲止损 = -30
    mon = {
        d1: [
            make_row(
                mod,
                d1,
                "SC",
                "SC2703",
                "SC",
                "SC2704",
                -10,
                -20,
                20,
                0.25,
                0.08,
                lo20=0.0,
                cross_lo=1,
                mae_lo=20.0,
            )
        ],
        d2: [make_row(mod, d2, "SC", "SC2703", "SC", "SC2704", -12, -20, 20, 0.20, 0.25)],
        d3: [make_row(mod, d3, "SC", "SC2703", "SC", "SC2704", -32, -32, 20, 0.0, 0.20)],
        d4: [make_row(mod, d4, "SC", "SC2703", "SC", "SC2704", -35, -35, 20, 0.0, 0.0)],
    }
    prices = {
        (d2, "SC2703"): 500.0,
        (d2, "SC2704"): 512.0,
        (d3, "SC2703"): 480.0,
        (d3, "SC2704"): 512.0,
        (d4, "SC2703"): 477.0,
        (d4, "SC2704"): 512.0,
    }
    trades = mod.simulate_book("ws", "S_GUARDED", mon, prices, d1)
    assert len(trades) == 1
    assert trades[0].status == "CLOSED"
    assert trades[0].exit_reason == "STOP_S1"
    assert trades[0].exit_date == d4
    assert trades[0].pnl_points == pytest.approx(-23.0)


def test_guarded_filters_reject_pool_neg_non_rollable_and_dedups_same_curve():
    mod = load_module()
    d1 = dt.date(2026, 12, 1)
    mon = {
        d1: [
            # REJECT 池 JM -> 仅进 S_RAW_ALL
            make_row(
                mod,
                d1,
                "JM",
                "JM2705",
                "JM",
                "JM2709",
                50,
                0,
                100,
                0.75,
                0.92,
                hi20=1.0,
                cross_hi=1,
            ),
            # 不可滚仓生鲜负价差正套 LH -> 仅进 S_RAW_ALL
            make_row(
                mod,
                d1,
                "LH",
                "LH2703",
                "LH",
                "LH2707",
                -1200,
                -1500,
                -500,
                0.30,
                0.05,
                lo20=0.0,
                cross_lo=1,
            ),
            # SC 同向两组 -> S_GUARDED 仅选交割更远的 SC2705-SC2706
            make_row(
                mod,
                d1,
                "SC",
                "SC2703",
                "SC",
                "SC2704",
                -5,
                -10,
                10,
                0.25,
                0.05,
                lo20=0.0,
                cross_lo=1,
            ),
            make_row(
                mod,
                d1,
                "SC",
                "SC2705",
                "SC",
                "SC2706",
                -5,
                -10,
                10,
                0.25,
                0.05,
                lo20=0.0,
                cross_lo=1,
            ),
        ]
    }
    guarded = mod.simulate_book("ws", "S_GUARDED", mon, {}, d1)
    raw = mod.simulate_book("ws", "S_RAW_ALL", mon, {}, d1)
    assert len(guarded) == 1
    assert guarded[0].contract_1 == "SC2705"
    assert guarded[0].contract_2 == "SC2706"
    assert len(raw) == 4


def test_guarded_enforces_6pct_risk_cap():
    mod = load_module()
    d1 = dt.date(2026, 12, 1)
    # 7 组独立允许的信号（FG-SA + 6 组不同品种/方向）检查并发 6% 上限
    rows = [
        make_row(
            mod,
            d1,
            "SC",
            "SC2703",
            "SC",
            "SC2704",
            -5,
            -10,
            10,
            0.25,
            0.05,
            lo20=0.0,
            cross_lo=1,
        ),
        make_row(
            mod,
            d1,
            "SC",
            "SC2705",
            "SC",
            "SC2706",
            5,
            -10,
            10,
            0.75,
            0.95,
            hi20=1.0,
            cross_hi=1,
        ),
        make_row(
            mod,
            d1,
            "I",
            "I2705",
            "I",
            "I2709",
            -5,
            -10,
            10,
            0.25,
            0.05,
            lo20=0.0,
            cross_lo=1,
        ),
        make_row(
            mod,
            d1,
            "I",
            "I2705",
            "I",
            "I2710",
            5,
            -10,
            10,
            0.75,
            0.95,
            hi20=1.0,
            cross_hi=1,
        ),
        make_row(
            mod,
            d1,
            "LH",
            "LH2703",
            "LH",
            "LH2705",
            50,
            -100,
            100,
            0.75,
            0.95,
            hi20=1.0,
            cross_hi=1,
        ),
        make_row(
            mod,
            d1,
            "JD",
            "JD2703",
            "JD",
            "JD2705",
            50,
            -100,
            100,
            0.75,
            0.98,
            hi20=1.0,
            cross_hi=1,
        ),
        make_row(
            mod,
            d1,
            "FG",
            "FG2705",
            "SA",
            "SA2705",
            50,
            -100,
            100,
            0.75,
            0.95,
            hi20=1.0,
            cross_hi=1,
            is_cross=True,
        ),
    ]
    trades = mod.simulate_book("ws", "S_GUARDED", {d1: rows}, {}, d1)
    pending = [t for t in trades if t.status == "PENDING_ENTRY"]
    skipped = [t for t in trades if t.status == "SKIPPED_RISK_CAP"]
    assert len(pending) == 6
    assert len(skipped) == 1
    assert skipped[0].exit_reason == "RISK_CAP_6PCT"


def test_redline_15d_forces_exit():
    mod = load_module()
    d1 = dt.date(2026, 12, 1)
    d2 = dt.date(2026, 12, 2)
    # 2702 窗口止点 = 2027-01-29；2027-01-11 剩余工作日 <= 15
    d_red = dt.date(2027, 1, 11)
    d_exit = dt.date(2027, 1, 12)
    mon = {
        d1: [
            make_row(
                mod,
                d1,
                "SC",
                "SC2702",
                "SC",
                "SC2703",
                -5,
                -20,
                20,
                0.25,
                0.05,
                lo20=0.0,
                cross_lo=1,
            )
        ],
        d2: [make_row(mod, d2, "SC", "SC2702", "SC", "SC2703", -5, -20, 20, 0.25, 0.25)],
        d_red: [make_row(mod, d_red, "SC", "SC2702", "SC", "SC2703", -4, -20, 20, 0.30, 0.25)],
        d_exit: [make_row(mod, d_exit, "SC", "SC2702", "SC", "SC2703", -3, -20, 20, 0.32, 0.30)],
    }
    prices = {
        (d2, "SC2702"): 500.0,
        (d2, "SC2703"): 505.0,
        (d_red, "SC2702"): 501.0,
        (d_red, "SC2703"): 505.0,
        (d_exit, "SC2702"): 502.0,
        (d_exit, "SC2703"): 505.0,
    }
    trades = mod.simulate_book("ws", "S_GUARDED", mon, prices, d1)
    assert len(trades) == 1
    assert trades[0].status == "CLOSED"
    assert trades[0].exit_reason == "REDLINE_15D"
    assert trades[0].exit_date == d_exit
