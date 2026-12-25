#!/usr/bin/env python3
"""
只读聚合本机 WSL `futures-ai` (V03-LIVE-P2) 每日封存产物为网站静态 JSON `v03_ai_radar.json`，
并支持通过受限单文件 SSH 密钥原子推送到生产机 `qh`。

铁律：
- 严禁向 `futures-ai` 仓库的 `data/`、`runs/` 或任何文件执行写/改/删操作；
- 调用 `v03_forward_scorer.py` 时不传 `--out-json` 写回原目录，仅捕获其只读 stdout JSON；
- 自动过滤 `_dryrun_` 测试目录，只读取正式封存记录。
"""
from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import subprocess
import sys
from pathlib import Path

INSTRUMENTS = ["FG", "JM", "LH", "SA", "JD"]
INST_NAMES = {
    "FG": "玻璃 FG",
    "JM": "焦煤 JM",
    "LH": "生猪 LH",
    "SA": "纯碱 SA",
    "JD": "鸡蛋 JD",
}

# 研发验证期基线（出自 website_integration_spec.md 第 4 节，固定披露，不随前瞻期混算）
VALIDATION_BASELINE = {
    "window": "2026-06-01 ~ 2026-11-27",
    "trading_days": 123,
    "friction_bps": 5,
    "trades": 27,
    "long_trades": 6,
    "short_trades": 21,
    "win_rate": 0.7407,
    "cum_net_return": 0.1755,
    "sharpe": 3.90,
    "max_drawdown": -0.0174,
    "worst_trade": -0.0593,
    "by_instrument": {
        "FG": 0.1380,
        "JM": 0.1593,
        "LH": 0.1852,
        "SA": 0.2195,
    },
    "r1_drop20": {"pct_pos": 1.0, "sharpe_p10": 2.67},
    "r1_drop30": {"pct_pos": 1.0, "sharpe_p10": 2.29},
    "r2_ci95": [-0.0115, 0.0327],
    "forward_blind_start": "2026-12-01",
    "seat_overlay_pilot": {
        "method": "S_EFF", "k": 4, "pit": "PIT_REAL", "friction_bps": 5,
        "g0": {"trades": 27, "win_rate": 0.7407, "cum_5bps": 0.1755, "sharpe_5bps": 3.895},
        "g2a": {"trades": 13, "win_rate": 0.8462, "sharpe_5bps": 4.507},
        "g2b": {"trades": 27, "cum_5bps_raw": 0.1866, "cum_5bps": 0.2143, "sharpe_5bps": 4.001},
        "note": "27 笔历史小样本。只读仓位分级参考，不改变 M1/M2 开平仓。",
    },
    "v03_exp_8var_r1_admission": {
        "JD": {"tier":"A","trades":3,"net_5bps":0.1258,"m3_net_5bps":0.1572,
               "note":"仅 3 笔，R2 区间跨零"},
        "excluded": {"AU":"C","AG":"C","AP":"B"},
    },
    "disclaimer": "历史验证仅基于 2026-06~11 共 6 个月 27 笔样本；自 2026-12-01 起进入零后视镜真实未来前瞻盲测期。本页面仅作产业硬事实语义解读与量化科研纸面跟踪，不构成任何投资建议。",
}


def bjt_now_iso() -> str:
    tz = dt.timezone(dt.timedelta(hours=8))
    return dt.datetime.now(tz).isoformat(timespec="seconds")


def resolve_v03_root(explicit: str) -> Path:
    if explicit:
        p = Path(explicit)
        if p.exists():
            return p
    candidates = [
        Path("/home/a6366/projects/futures-ai"),
        Path(r"\\wsl.localhost\Ubuntu-24.04\home\a6366\projects\futures-ai"),
    ]
    for c in candidates:
        if c.exists():
            return c
    raise FileNotFoundError("找不到 futures-ai 根目录，请通过 --v03-root 指定")


def read_json(path: Path):
    return json.loads(path.read_text(encoding="utf-8"))


def load_ledger(ledger_root: Path, *, rehearsal: bool = False) -> list[dict]:
    ledger_path = ledger_root / "signal_ledger.jsonl"
    if not ledger_path.exists():
        return []
    rows = []
    for line in ledger_path.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if not line:
            continue
        obj = json.loads(line)
        # 防御性跳过任何带 dryrun 标记的记录
        if "_dryrun" in str(obj.get("signal_date", "")) or (obj.get("rehearsal") and not rehearsal):
            continue
        rows.append(obj)
    return rows


def is_meaningful_timely_morning(row: dict, *, rehearsal: bool = False) -> bool:
    """仅当早盘准点封存(<08:50 BJT)且无夜盘品种 LH 出现实质开平仓信号时才允许早盘覆盖主看板。"""
    d = str(row.get("signal_date", ""))
    sealed = str((row.get("replay_effective_at_bjt") if rehearsal else None) or row.get("sealed_at_bjt", ""))
    if not d or not sealed or sealed >= f"{d}T08:50:00+08:00":
        return False
    strats = row.get("strategies", {})
    for sk in ("V03-M1-FundTrend-H10", "V03-M2-CrowdRev-H5"):
        for inst in ("LH","JD"):
            act = str((strats.get(sk) or {}).get(inst, {}).get("action", ""))
            if act.split("+",1)[0] in ("LONG","SHORT") or act.startswith("EXIT_"):
                return True
    return False


def find_latest_signal_file(sig_base: Path, ledger_rows: list[dict], *, rehearsal: bool = False) -> Path:
    prefix = "_dryrun_p2c_" if rehearsal else ""
    for row in reversed(ledger_rows):
        d = row["signal_date"]
        sess = row.get("session", "evening")
        if sess == "morning" and not is_meaningful_timely_morning(row,rehearsal=rehearsal):
            continue
        cand = sig_base / f"{prefix}{d}{'_morning' if sess=='morning' else ''}" / "signal.json"
        if cand.exists():
            return cand
    if ledger_rows:
        last = ledger_rows[-1]
        d = last["signal_date"]
        sess = last.get("session", "evening")
        cand = sig_base / f"{prefix}{d}{'_morning' if sess=='morning' else ''}" / "signal.json"
        if cand.exists():
            return cand
    # 兜底：扫描所有非隐藏/非 dryrun 子目录（优先选 evening 主档目录）
    dirs = [
        p for p in sig_base.iterdir()
        if p.is_dir() and (p.name.startswith(prefix) if rehearsal else not p.name.startswith(("_",".")))
        and (p / "signal.json").exists()
    ]
    if not dirs:
        raise FileNotFoundError(f"在 {sig_base} 下未找到任何正式 signal.json")
    evening_dirs = [p for p in dirs if not p.name.endswith("_morning")]
    pick_pool = evening_dirs or dirs
    pick_pool.sort(key=lambda p: p.name)
    return pick_pool[-1] / "signal.json"


def run_forward_scorer_readonly(v03_root: Path, rehearsal_root: Path | None = None) -> dict | None:
    """只读运行 v03_forward_scorer.py，捕获 stdout JSON，不向 futures-ai 写任何文件。"""
    extra=[]
    if rehearsal_root is not None:
        base=rehearsal_root.relative_to(v03_root)
        extra=["--ledger",(base/"ledger/signal_ledger.jsonl").as_posix(),
               "--price-dir",(base/"prices").as_posix(),"--allow-replay"]
    if sys.platform.startswith("win"):
        cmd = [
            "wsl.exe",
            "--distribution",
            "Ubuntu-24.04",
            "--cd",
            "/home/a6366/projects/futures-ai",
            "--",
            "python3",
            "-B",
            "scripts/v03_forward_scorer.py",
        ]
        res = subprocess.run(cmd+extra, capture_output=True, timeout=60, check=False)
    else:
        cmd = [sys.executable, "-B", "scripts/v03_forward_scorer.py"]
        res = subprocess.run(cmd+extra, cwd=str(v03_root), capture_output=True, timeout=60, check=False)
    out_txt = (res.stdout or b"").decode("utf-8", errors="replace").strip()
    if res.returncode != 0 or not out_txt:
        return None
    return json.loads(out_txt)


def seat_fields(record: dict) -> dict:
    return {key: record[key] for key in ("seat_tier", "seat_suggested_weight", "seat_data_date")
            if key in record}


def enrich_open_positions(
    open_ledger: dict,
    scorer: dict | None = None,
    ledger_rows: list[dict] | None = None,
) -> dict:
    """为当前在途锁仓合并真实进场开盘价、最新收盘盯市浮盈及只看收盘价的精确止损触发价。

    同时补全仅存在于 scorer.pending_positions 中的 `EXIT_SIGNALED_WAIT_NEXT_OPEN` 待平仓单,
    避免刚发出平仓信号但尚未到次日开盘成交的持仓在页面上短暂消失。
    """
    mtm_by_strat: dict[str, dict[tuple[str, str], dict]] = {}
    for strat_key, s_obj in ((scorer or {}).get("strategies") or {}).items():
        by_key = {}
        for p_item in (s_obj.get("pending_positions") or []):
            inst = p_item.get("instrument")
            sig_d = str(p_item.get("signal_date") or "")
            if inst and sig_d:
                by_key[(sig_d, inst)] = p_item
        mtm_by_strat[strat_key] = by_key

    sealed_lookup: dict[tuple[str, str], str] = {}
    for row in (ledger_rows or []):
        d = str(row.get("signal_date") or "")
        sess = str(row.get("session") or "")
        if d and sess and row.get("sealed_at_bjt"):
            sealed_lookup[(d, sess)] = str(row["sealed_at_bjt"])

    out: dict[str, list[dict]] = {}
    seen_by_strat: dict[str, set[tuple[str, str]]] = {}
    for strat, by_inst in (open_ledger or {}).items():
        items = []
        seen: set[tuple[str, str]] = set()
        mtm_map = mtm_by_strat.get(strat, {})
        if isinstance(by_inst, dict):
            for inst in INSTRUMENTS:
                pos = by_inst.get(inst)
                if not pos:
                    continue
                sig_d = str(pos.get("signal_date") or "")
                mtm = mtm_map.get((sig_d, inst), {})
                side = int(pos.get("side", 0))
                entry_ref = float(pos.get("entry_ref_price", 0.0))
                entry_open = float(mtm.get("entry_price") or pos.get("entry_open_price") or 0.0)
                base_px = entry_open if entry_open > 0 else entry_ref
                stop_pct = min(float(pos.get("stop_pct", 0.05)), 0.05)
                stop_close_px = None
                if base_px > 0 and side != 0:
                    stop_close_px = round(
                        base_px * (1.0 - stop_pct) if side > 0 else base_px * (1.0 + stop_pct),
                        2,
                    )
                pending_state = mtm.get("pending_state") or (None if mtm else "AWAITING_NEXT_OPEN")
                item_out = {
                    "instrument": inst,
                    "name": INST_NAMES.get(inst, inst),
                    "signal_date": pos.get("signal_date"),
                    "session": pos.get("session"),
                    "side": "LONG" if side > 0 else "SHORT",
                    "locked_contract": pos.get("locked_contract"),
                    "entry_ref_price": base_px if base_px > 0 else entry_ref,
                    "entry_open_price": entry_open if entry_open > 0 else None,
                    "entry_date": mtm.get("entry_date"),
                    "latest_price_date": mtm.get("latest_price_date"),
                    "latest_close": mtm.get("latest_close"),
                    "held_days": mtm.get("held_days"),
                    "unrealized_net5": mtm.get("unrealized_net5"),
                    "pending_state": pending_state,
                    "stop_pct": stop_pct,
                    "stop_close_price": stop_close_px,
                    "horizon_trading_days": pos.get("horizon_trading_days"),
                    "sealed_at_bjt": pos.get("sealed_at_bjt"),
                    **seat_fields(pos),
                    **({"bayes_probability":pos["bayes_probability"]} if "bayes_probability" in pos else {}),
                }
                items.append(item_out)
                if sig_d:
                    seen.add((sig_d, inst))
        out[strat] = items
        seen_by_strat[strat] = seen

    inst_order = {code: idx for idx, code in enumerate(INSTRUMENTS)}
    for strat_key, mtm_map in mtm_by_strat.items():
        if not mtm_map:
            continue
        items = out.setdefault(strat_key, [])
        seen = seen_by_strat.setdefault(strat_key, set())
        added = False
        for (sig_d, inst), p_item in mtm_map.items():
            if (sig_d, inst) in seen:
                continue
            state_str = str(p_item.get("pending_state") or "")
            if state_str != "EXIT_SIGNALED_WAIT_NEXT_OPEN":
                continue
            side = int(p_item.get("side", 0))
            entry_open = float(p_item.get("entry_price") or 0.0)
            stop_pct = min(float(p_item.get("stop_pct") or 0.05), 0.05)
            stop_close_px = None
            if entry_open > 0 and side != 0:
                stop_close_px = round(
                    entry_open * (1.0 - stop_pct) if side > 0 else entry_open * (1.0 + stop_pct),
                    2,
                )
            sess = str(p_item.get("session") or "")
            items.append({
                "instrument": inst,
                "name": INST_NAMES.get(inst, inst),
                "signal_date": sig_d,
                "session": sess,
                "side": "LONG" if side > 0 else "SHORT",
                "locked_contract": p_item.get("contract"),
                "entry_ref_price": entry_open if entry_open > 0 else 0.0,
                "entry_open_price": entry_open if entry_open > 0 else None,
                "entry_date": p_item.get("entry_date"),
                "latest_price_date": p_item.get("latest_price_date"),
                "latest_close": p_item.get("latest_close"),
                "held_days": p_item.get("held_days"),
                "unrealized_net5": p_item.get("unrealized_net5"),
                "pending_state": state_str,
                "stop_pct": stop_pct,
                "stop_close_price": stop_close_px,
                "horizon_trading_days": p_item.get("horizon"),
                "sealed_at_bjt": sealed_lookup.get((sig_d, sess), ""),
            })
            seen.add((sig_d, inst))
            added = True
        if added:
            items.sort(key=lambda x: inst_order.get(x["instrument"], 999))
    return out


def compact_forward_score(scorer: dict | None) -> dict | None:
    """剔除与 `trades` 重复的 `trades_sample` 数组以减小静态 JSON 体积。"""
    if not isinstance(scorer, dict):
        return scorer
    strategies = scorer.get("strategies")
    if isinstance(strategies, dict):
        for s_obj in strategies.values():
            if isinstance(s_obj, dict) and "trades" in s_obj and "trades_sample" in s_obj:
                s_obj.pop("trades_sample", None)
    return scorer


def summarize_ledger_row(row: dict) -> dict:
    strats = row.get("strategies", {})
    m1 = strats.get("V03-M1-FundTrend-H10", {})
    m2 = strats.get("V03-M2-CrowdRev-H5", {})
    seat = (row.get("smart_money_overlay") or {}).get("by_instrument", {})
    return {
        "signal_date": row.get("signal_date"),
        "session": row.get("session"),
        "sealed_at_bjt": row.get("sealed_at_bjt"),
        "protocol_version": row.get("protocol_version"),
        "signal_dir_sha256sums": row.get("signal_dir_sha256sums"),
        "m1": {
            inst: {
                "action": m1.get(inst, {}).get("action", "SKIP_NOISE"),
                "locked_contract": m1.get(inst, {}).get("locked_contract"),
                "score": m1.get(inst, {}).get("score", 0.0),
                "stop_pct_close_only": m1.get(inst, {}).get("stop_pct_close_only"),
                **seat_fields(seat.get(inst, {})),
            }
            for inst in INSTRUMENTS if inst in m1
        },
        "m2": {
            inst: {
                "action": m2.get(inst, {}).get("action", "SKIP_NOISE"),
                "locked_contract": m2.get(inst, {}).get("locked_contract"),
                "score": m2.get(inst, {}).get("score", 0.0),
                "stop_pct_close_only": m2.get(inst, {}).get("stop_pct_close_only"),
            }
            for inst in INSTRUMENTS if inst in m2
        },
    }


def build_payload(v03_root: Path, rehearsal_root: Path | None = None) -> dict:
    formal = v03_root / "data/forward_signals"
    ledger_root = rehearsal_root/"ledger" if rehearsal_root else formal
    signal_root = rehearsal_root/"signals" if rehearsal_root else formal
    ledger_rows = load_ledger(ledger_root,rehearsal=rehearsal_root is not None)
    sig_file = find_latest_signal_file(signal_root, ledger_rows,rehearsal=rehearsal_root is not None)
    sig = read_json(sig_file)

    open_path = ledger_root / "open_positions_ledger.json"
    open_raw = read_json(open_path) if open_path.exists() else {}

    status_path = v03_root / "runs" / "v03_auto_logs" / "latest_status.json"
    raw_status = read_json(status_path) if rehearsal_root is None and status_path.exists() else {}
    # 若 latest_status 指向 _dryrun_ 测试日志或未被选为主看板的迟到早盘，则与当前展示的有效主档保持一致
    use_sig_status = (
        "_dryrun" in str(raw_status.get("signal_dir", ""))
        or (raw_status.get("date"), raw_status.get("session")) != (sig.get("signal_date"), sig.get("session"))
    )
    runner_status = {
        "status": "SEALED_OK" if use_sig_status else raw_status.get("status", "SEALED_OK"),
        "date": sig.get("signal_date") if use_sig_status else raw_status.get("date", sig.get("signal_date")),
        "session": sig.get("session") if use_sig_status else raw_status.get("session", sig.get("session")),
        "updated_at_bjt": sig.get("sealed_at_bjt") if use_sig_status else raw_status.get("updated_at_bjt", sig.get("sealed_at_bjt")),
    }

    scorer = compact_forward_score(run_forward_scorer_readonly(v03_root,rehearsal_root))

    return {
        "schema": "v03_website_radar_v1",
        "generated_at_bjt": bjt_now_iso(),
        "protocol_version": sig.get("protocol_version", "V03-LIVE-P2"),
        "protocol_sha256": sig.get("protocol_sha256"),
        "runner_status": runner_status,
        "latest_signal": {
            "signal_date": sig.get("signal_date"),
            "session": sig.get("session"),
            "seal_deadline_bjt": sig.get("seal_deadline_bjt"),
            "sealed_at_bjt": sig.get("sealed_at_bjt"),
            "archive_sha256sums_hash": sig.get("archive_sha256sums_hash"),
            "labeled_item_count": sig.get("labeled_item_count", len(sig.get("labeled_items", []))),
            "strategies": sig.get("strategies", {}),
            "smart_money_overlay": sig.get("smart_money_overlay"),
            **{k:sig[k] for k in ("portfolio_risk_overlay","bayes_probability_overlay") if k in sig},
            **({"rehearsal":True,"replay_effective_at_bjt":sig.get("replay_effective_at_bjt")} if rehearsal_root else {}),
            "labeled_items": sig.get("labeled_items", []),
        },
        "open_positions": enrich_open_positions(open_raw, scorer, ledger_rows),
        "forward_score": scorer,
        "ledger_history": [summarize_ledger_row(r) for r in reversed(ledger_rows[-120:])],
        "ledger_total_entries": len(ledger_rows),
        "validation_baseline": VALIDATION_BASELINE,
    }


def push_over_ssh(payload_bytes: bytes, ssh_key: str, target: str) -> None:
    cmd = [
        "ssh",
        "-i", ssh_key,
        "-o", "BatchMode=yes",
        "-o", "StrictHostKeyChecking=accept-new",
        "-o", "ConnectTimeout=15",
        target,
    ]
    res = subprocess.run(cmd, input=payload_bytes, capture_output=True, timeout=30, check=False)
    if res.returncode != 0:
        err = res.stderr.decode("utf-8", errors="replace")
        raise RuntimeError(f"SSH 推送失败 (rc={res.returncode}): {err}")


def stage_to_host(local_file: Path, host_alias: str, remote_path: str = "/var/tmp/v03_ai_radar.json") -> None:
    """通过本机既有免密 SSH Host 别名（如 SSP）原子上传中转文件，供 qh 定时拉取。"""
    tmp_remote = f"{remote_path}.tmp.{os.getpid()}"
    r1 = subprocess.run(
        ["scp", "-q", "-o", "BatchMode=yes", "-o", "ConnectTimeout=15", str(local_file), f"{host_alias}:{tmp_remote}"],
        capture_output=True,
        timeout=30,
        check=False,
    )
    if r1.returncode != 0:
        err = (r1.stderr or b"").decode("utf-8", errors="replace")
        raise RuntimeError(f"scp 上传 {host_alias} 失败 (rc={r1.returncode}): {err}")
    r2 = subprocess.run(
        ["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=15", host_alias, f"chmod 644 '{tmp_remote}' && mv -f '{tmp_remote}' '{remote_path}'"],
        capture_output=True,
        timeout=20,
        check=False,
    )
    if r2.returncode != 0:
        err = (r2.stderr or b"").decode("utf-8", errors="replace")
        raise RuntimeError(f"远端原子替换失败 (rc={r2.returncode}): {err}")


def main() -> None:
    ap = argparse.ArgumentParser(description="Build and stage v03_ai_radar.json")
    ap.add_argument("--v03-root", default="", help="Path to futures-ai root")
    ap.add_argument("--out", default="", help="Output JSON file path")
    ap.add_argument("--rehearsal-root", default="", help="P2C local rehearsal under futures-ai/runs")
    ap.add_argument("--stage-host", default="", help="SSH host alias in ~/.ssh/config for atomic staging (e.g. SSP)")
    ap.add_argument("--push-ssh-key", default="", help="Optional direct SSH private key path")
    ap.add_argument("--push-target", default="root@172.238.18.206", help="SSH target user@host")
    args = ap.parse_args()

    v03_root = resolve_v03_root(args.v03_root).resolve()
    rehearsal = None
    if args.rehearsal_root:
        rehearsal = (v03_root / args.rehearsal_root).resolve()
        if (not rehearsal.is_relative_to(v03_root/"runs") or not args.out or
                args.stage_host or args.push_ssh_key):
            ap.error("Rehearsal requires --out and a futures-ai/runs directory; external sync is disabled")
    payload = build_payload(v03_root,rehearsal)
    encoded = (json.dumps(payload, ensure_ascii=False, separators=(",", ":")) + "\n").encode("utf-8")

    import tempfile
    out_path = Path(args.out) if args.out else Path(tempfile.gettempdir()) / "v03_ai_radar.json"
    out_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_path = out_path.with_name(f"{out_path.name}.tmp.{os.getpid()}")
    tmp_path.write_bytes(encoded)
    tmp_path.replace(out_path)

    if args.stage_host:
        stage_to_host(out_path, args.stage_host)

    if args.push_ssh_key:
        push_over_ssh(encoded, args.push_ssh_key, args.push_target)

    print(
        f"V03_RADAR_OK date={payload['latest_signal']['signal_date']} "
        f"session={payload['latest_signal']['session']} "
        f"items={payload['latest_signal']['labeled_item_count']} "
        f"ledger={payload['ledger_total_entries']} "
        f"bytes={len(encoded)}"
    )


if __name__ == "__main__":
    main()
