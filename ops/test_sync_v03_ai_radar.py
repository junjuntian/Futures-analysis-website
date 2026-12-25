from __future__ import annotations

import importlib.util
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "sync_v03_ai_radar.py"


def load_module():
    spec = importlib.util.spec_from_file_location("sync_v03_ai_radar", SCRIPT)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def test_enrich_open_positions_includes_exit_signaled_pending_position():
    mod = load_module()
    open_ledger = {"V03-M2-CrowdRev-H5": {}}
    scorer = {
        "strategies": {
            "V03-M2-CrowdRev-H5": {
                "pending_positions": [
                    {
                        "signal_date": "2026-12-17",
                        "session": "evening",
                        "entry_date": "2026-12-18",
                        "instrument": "LH",
                        "contract": "LH2703",
                        "side": 1,
                        "entry_price": 8780.0,
                        "latest_price_date": "2026-12-24",
                        "latest_close": 8615.0,
                        "held_days": 5,
                        "horizon": 5,
                        "stop_pct": 0.0421,
                        "pending_state": "EXIT_SIGNALED_WAIT_NEXT_OPEN",
                        "unrealized_net5": -0.0193,
                    }
                ]
            }
        }
    }
    ledger_rows = [
        {
            "signal_date": "2026-12-17",
            "session": "evening",
            "sealed_at_bjt": "2026-12-17T20:06:05+08:00",
        }
    ]
    out = mod.enrich_open_positions(open_ledger, scorer, ledger_rows)
    items = out["V03-M2-CrowdRev-H5"]
    assert len(items) == 1
    assert items[0]["instrument"] == "LH"
    assert items[0]["locked_contract"] == "LH2703"
    assert items[0]["side"] == "LONG"
    assert items[0]["pending_state"] == "EXIT_SIGNALED_WAIT_NEXT_OPEN"
    assert items[0]["stop_close_price"] == round(8780.0 * (1.0 - 0.0421), 2)
    assert items[0]["sealed_at_bjt"] == "2026-12-17T20:06:05+08:00"


def test_enrich_open_positions_does_not_duplicate_existing_open_ledger_entry():
    mod = load_module()
    open_ledger = {
        "V03-M2-CrowdRev-H5": {
            "LH": {
                "signal_date": "2026-12-17",
                "session": "evening",
                "side": 1,
                "locked_contract": "LH2703",
                "entry_ref_price": 8780.0,
                "stop_pct": 0.0421,
                "horizon_trading_days": 5,
                "sealed_at_bjt": "2026-12-17T20:06:05+08:00",
            }
        }
    }
    scorer = {
        "strategies": {
            "V03-M2-CrowdRev-H5": {
                "pending_positions": [
                    {
                        "signal_date": "2026-12-17",
                        "session": "evening",
                        "instrument": "LH",
                        "contract": "LH2703",
                        "side": 1,
                        "entry_price": 8780.0,
                        "pending_state": "EXIT_SIGNALED_WAIT_NEXT_OPEN",
                    }
                ]
            }
        }
    }
    out = mod.enrich_open_positions(open_ledger, scorer, [])
    assert len(out["V03-M2-CrowdRev-H5"]) == 1
    assert out["V03-M2-CrowdRev-H5"][0]["pending_state"] == "EXIT_SIGNALED_WAIT_NEXT_OPEN"


def test_compact_forward_score_drops_duplicate_trades_sample():
    mod = load_module()
    scorer = {
        "strategies": {
            "V03-M1-FundTrend-H10": {
                "trades": [{"id": 1}],
                "trades_sample": [{"id": 1}],
            },
            "V03-M2-CrowdRev-H5": {
                "trades_sample": [{"id": 2}],
            },
        }
    }
    out = mod.compact_forward_score(scorer)
    assert out is not None
    assert "trades_sample" not in out["strategies"]["V03-M1-FundTrend-H10"]
    assert out["strategies"]["V03-M1-FundTrend-H10"]["trades"] == [{"id": 1}]
    assert out["strategies"]["V03-M2-CrowdRev-H5"]["trades_sample"] == [{"id": 2}]
