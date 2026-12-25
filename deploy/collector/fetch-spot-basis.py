#!/usr/bin/env python3
"""现货价与基差采集(DEC-074 / DEC-273)。直接解析生意社期货现货页面。

写出 CSV 给 `load-spot-basis.sql` 装载。跑在 collector 镜像里。

用法:
    python fetch-spot-basis.py --out /tmp/load/spot_basis.csv [--date 20260818]
                               [--since 20260801]   # 回看窗,逐日补齐

设计取舍:
- **不依赖 akshare.futures_spot_price**: akshare 内部的 `_check_information`
  会对页面上的所有品种查硬编码映射表,生意社一旦新增品种(如 2026-11-27 起的
  `'瓦楞原纸'`)就抛 ValueError,重试 5 次后吞错返回空表,导致近一个月静默停更。
  这里直接拉取 HTML 并只提取 `CHINESE_TO_SYMBOL` 中监控的六个品种,未知品种直接跳过。
- **失败不写空文件、也不静默成功**: 网络/解析异常计入 `failures`,区间内 ≥5 个
  工作日仍无任何数据也视为异常返回非零退出码。
"""

from __future__ import annotations

import argparse
import csv
import re
import sys
from datetime import date, datetime, timedelta
from io import StringIO

import pandas as pd
import requests

# 监控中的六个品种中文名映射。AP 在源里长期没有现货报价,保留映射无害。
CHINESE_TO_SYMBOL = {
    "鸡蛋": "JD",
    "焦煤": "JM",
    "生猪": "LH",
    "苹果": "AP",
    "玻璃": "FG",
    "纯碱": "SA",
}

# 与历史 spot_basis_history 口径完全一致的现货单位换算系数(元/公斤或元/平米 → 期货计价单位)。
SPOT_UNIT_MULTIPLIER = {
    "JD": 500.0,   # 元/公斤 → 元/500千克
    "FG": 80.0,    # 元/平方米 → 元/吨
    "LH": 1000.0,  # 元/公斤 → 元/吨
}

FIELDS = [
    "trade_date",
    "instrument",
    "spot_price",
    "near_contract",
    "near_price",
    "near_basis",
    "near_basis_rate",
    "dominant_contract",
    "dominant_price",
    "dominant_basis",
    "dominant_basis_rate",
]

REQUEST_HEADERS = {
    "Accept": (
        "text/html,application/xhtml+xml,application/xml;q=0.9,"
        "image/avif,image/webp,image/apng,*/*;q=0.8"
    ),
    "User-Agent": (
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 "
        "(KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
    ),
}
REQUEST_TIMEOUT_SECONDS = 20
DATE_RE = re.compile(r"(\d{4})年(\d{1,2})月(\d{1,2})日")
CN_RE = re.compile(r"[\u4e00-\u9fa5]+")
DIGITS_RE = re.compile(r"(\d+)$")


def normalize_contract(raw: str, anchor_year: int | None = None) -> str:
    """郑商所在源里是三位年月(FG609),库里是四位(FG2609)。

    三位年月只给了年份个位,补世纪必须按目标交易日锚定而不是按品种上市年。
    """
    raw = (raw or "").strip()
    if not raw:
        return ""
    head = "".join(ch for ch in raw if ch.isalpha()).upper()
    digits = "".join(ch for ch in raw if ch.isdigit())
    if len(digits) == 4:
        return f"{head}{digits}"
    if len(digits) == 3:
        this_year = anchor_year if anchor_year is not None else date.today().year
        decade, _ = divmod(this_year % 100, 10)
        yy = decade * 10 + int(digits[0])
        if yy < this_year % 100 - 1:
            yy += 10
        return f"{head}{yy:02d}{digits[1:]}"
    return f"{head}{digits}"


def num(value) -> float | None:
    """空值或 0 视为无报价(DEC-073)。"""
    try:
        if value is None:
            return None
        text = str(value).strip()
        if text in {"", "nan", "None", "--", "-"}:
            return None
        parsed = float(text)
        if parsed != parsed:  # NaN
            return None
        return parsed
    except (TypeError, ValueError):
        return None


def fmt_num(value: float | None) -> str:
    if value is None:
        return ""
    return f"{value:.8f}".rstrip("0").rstrip(".")


def extract_page_date(meta_table: pd.DataFrame) -> date | None:
    """从页面首张表的标题行提取发布日期 YYYY年MM月DD日。"""
    if meta_table.shape[0] < 2 or meta_table.shape[1] < 2:
        return None
    text = str(meta_table.iloc[1, 1])
    match = DATE_RE.search(text)
    if not match:
        return None
    return date(int(match.group(1)), int(match.group(2)), int(match.group(3)))


def parse_basis_html(html: str, target_day: date) -> tuple[bool, list[dict[str, str]]]:
    """解析生意社现货基差 HTML 页面。

    返回 (date_matched, rows):
    - 若页面标题日期与 `target_day` 不一致(节假日/当日尚未发布),返回 (False, []);
    - 若结构缺失(tables < 2 或无表格),直接抛 ValueError 触发外层告警,不再静默吞错。
    """
    tables = pd.read_html(StringIO(html))
    if len(tables) < 2:
        raise ValueError(f"unexpected table count: {len(tables)}")
    page_date = extract_page_date(tables[0])
    if page_date != target_day:
        return False, []

    df = tables[1]
    rows: list[dict[str, str]] = []
    for _, raw_row in df.iterrows():
        if len(raw_row) < 7:
            continue
        cn_name = "".join(CN_RE.findall(str(raw_row.iloc[0])))
        symbol = CHINESE_TO_SYMBOL.get(cn_name)
        if not symbol:
            continue  # 跳过未监控或新增品种(如 '瓦楞原纸')

        raw_spot = num(raw_row.iloc[1])
        if raw_spot is None or raw_spot <= 0:
            continue
        spot = raw_spot * SPOT_UNIT_MULTIPLIER.get(symbol, 1.0)

        near_match = DIGITS_RE.search(str(raw_row.iloc[2]).strip())
        dom_match = DIGITS_RE.search(str(raw_row.iloc[5]).strip())
        near_contract = normalize_contract(
            f"{symbol}{near_match.group(1)}" if near_match else "", target_day.year
        )
        dom_contract = normalize_contract(
            f"{symbol}{dom_match.group(1)}" if dom_match else "", target_day.year
        )
        near_price = num(raw_row.iloc[3])
        dom_price = num(raw_row.iloc[6])

        near_basis = near_price - spot if near_price is not None else None
        near_basis_rate = (near_price / spot - 1.0) if near_price is not None else None
        dom_basis = dom_price - spot if dom_price is not None else None
        dom_basis_rate = (dom_price / spot - 1.0) if dom_price is not None else None

        rows.append(
            {
                "trade_date": target_day.isoformat(),
                "instrument": symbol,
                "spot_price": fmt_num(spot),
                "near_contract": near_contract,
                "near_price": fmt_num(near_price),
                "near_basis": fmt_num(near_basis),
                "near_basis_rate": fmt_num(near_basis_rate),
                "dominant_contract": dom_contract,
                "dominant_price": fmt_num(dom_price),
                "dominant_basis": fmt_num(dom_basis),
                "dominant_basis_rate": fmt_num(dom_basis_rate),
            }
        )
    return True, rows


def fetch_html(url: str) -> str:
    resp = requests.get(url, headers=REQUEST_HEADERS, timeout=REQUEST_TIMEOUT_SECONDS)
    resp.raise_for_status()
    resp.encoding = resp.apparent_encoding or "utf-8"
    return resp.text


def fetch_day(day: date) -> list[dict[str, str]]:
    urls = [f"https://www.100ppi.com/sf/day-{day.isoformat()}.html"]
    if day == date.today():
        urls.append("https://www.100ppi.com/sf/")
    last_error: Exception | None = None
    for url in urls:
        try:
            html = fetch_html(url)
            matched, rows = parse_basis_html(html, day)
            if matched:
                return rows
        except Exception as error:  # noqa: BLE001 - 保留最后一次异常供上层计数与告警
            last_error = error
    if last_error is not None:
        raise last_error
    return []


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", required=True)
    parser.add_argument("--date", help="YYYYMMDD,缺省为今天")
    parser.add_argument("--since", help="YYYYMMDD,从该日逐日采到 --date")
    args = parser.parse_args()

    end = datetime.strptime(args.date, "%Y%m%d").date() if args.date else date.today()
    start = datetime.strptime(args.since, "%Y%m%d").date() if args.since else end

    rows: list[dict[str, str]] = []
    failures = 0
    weekdays = 0
    day = start
    while day <= end:
        if day.weekday() < 5:  # 周末源上没有数据,不必请求
            weekdays += 1
            try:
                rows.extend(fetch_day(day))
            except Exception as error:  # noqa: BLE001 —— 逐日隔离,一天失败不毁整轮
                failures += 1
                print(
                    f"SPOT_BASIS_DAY_FAILED {day} {type(error).__name__}: {error}",
                    file=sys.stderr,
                )
        day += timedelta(days=1)

    if not rows:
        # 不写空 CSV:装载脚本会把空文件当成「今天一行都没有」照单全收。
        print(
            f"SPOT_BASIS_EMPTY start={start} end={end} weekdays={weekdays} failures={failures}",
            file=sys.stderr,
        )
        if failures > 0 or weekdays >= 5:
            print(
                "SPOT_BASIS_ALERT 连续多日或采集异常导致零行入库,请立即排查上游页面结构或网络",
                file=sys.stderr,
            )
            return 1
        return 0

    with open(args.out, "w", newline="", encoding="utf-8") as handle:
        writer = csv.DictWriter(handle, fieldnames=FIELDS)
        writer.writeheader()
        writer.writerows(rows)
    print(f"SPOT_BASIS_OK rows={len(rows)} days={start}..{end} failures={failures}")
    return 1 if failures else 0


if __name__ == "__main__":
    raise SystemExit(main())
