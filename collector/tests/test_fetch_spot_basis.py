from __future__ import annotations

import importlib.util
from datetime import date
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[2] / "deploy" / "collector" / "fetch-spot-basis.py"


def load_module():
    spec = importlib.util.spec_from_file_location("fetch_spot_basis", SCRIPT)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


SAMPLE_HTML = """
<html><body>
<table>
  <tr><td>标题</td><td>生意社基差表</td></tr>
  <tr><td>发布</td><td>https://www.100ppi.com 2026年12月24日 16:30 来源：生意社</td></tr>
</table>
<table>
  <tr><th>商品</th><th>现货价格</th><th>最近交割月</th><th>收盘价</th><th>基差</th><th>主力合约</th><th>收盘价</th><th>基差</th></tr>
  <tr><td>瓦楞原纸</td><td>3200</td><td>2701</td><td>3100</td><td>-100</td><td>2705</td><td>3050</td><td>-150</td></tr>
  <tr><td>玻璃</td><td>12.25</td><td>2701</td><td>892</td><td>888.98%</td><td>2703</td><td>903</td><td>777.86%</td></tr>
  <tr><td>纯碱</td><td>1053.33</td><td>2701</td><td>994</td><td>595.60%</td><td>2705</td><td>1027</td><td>262.47%</td></tr>
  <tr><td>焦煤</td><td>2106.25</td><td>2701</td><td>1520.5</td><td>58527.77%</td><td>2705</td><td>1391</td><td>71533.95%</td></tr>
  <tr><td>鸡蛋</td><td>8.25</td><td>2612</td><td>3598</td><td>52712.78%</td><td>2702</td><td>2871</td><td>125430.40%</td></tr>
  <tr><td>生猪</td><td>9.82</td><td>2701</td><td>8825</td><td>99510.13%</td><td>2703</td><td>8615</td><td>120512.27%</td></tr>
</table>
</body></html>
"""


def test_parse_basis_html_skips_unknown_items_and_applies_unit_multipliers():
    mod = load_module()
    matched, rows = mod.parse_basis_html(SAMPLE_HTML, date(2026, 12, 24))
    assert matched is True
    by_inst = {r["instrument"]: r for r in rows}
    assert set(by_inst.keys()) == {"FG", "SA", "JM", "JD", "LH"}

    # 玻璃: 12.25 * 80 = 980
    assert float(by_inst["FG"]["spot_price"]) == pytest.approx(980.0)
    assert by_inst["FG"]["near_contract"] == "FG2701"
    assert by_inst["FG"]["dominant_contract"] == "FG2703"
    assert float(by_inst["FG"]["dominant_basis"]) == pytest.approx(903.0 - 980.0)

    # 鸡蛋: 8.25 * 500 = 4125
    assert float(by_inst["JD"]["spot_price"]) == pytest.approx(4125.0)
    assert float(by_inst["JD"]["dominant_basis_rate"]) == pytest.approx(2871.0 / 4125.0 - 1.0)

    # 生猪: 9.82 * 1000 = 9820
    assert float(by_inst["LH"]["spot_price"]) == pytest.approx(9820.0)

    # 纯碱/焦煤: 不换算
    assert float(by_inst["SA"]["spot_price"]) == pytest.approx(1053.33)
    assert float(by_inst["JM"]["spot_price"]) == pytest.approx(2106.25)


def test_parse_basis_html_returns_unmatched_when_date_differs():
    mod = load_module()
    matched, rows = mod.parse_basis_html(SAMPLE_HTML, date(2026, 12, 25))
    assert matched is False
    assert rows == []


def test_parse_basis_html_raises_on_missing_tables():
    mod = load_module()
    with pytest.raises(ValueError, match="No tables found|unexpected table count"):
        mod.parse_basis_html("<html><body><p>blocked</p></body></html>", date(2026, 12, 24))


def test_main_alerts_and_exits_nonzero_when_five_weekdays_return_empty(monkeypatch, tmp_path):
    mod = load_module()
    monkeypatch.setattr(mod, "fetch_day", lambda _day: [])
    out = tmp_path / "spot_basis.csv"
    monkeypatch.setattr(
        "sys.argv",
        ["fetch-spot-basis.py", "--out", str(out), "--since", "20261214", "--date", "20261218"],
    )
    assert mod.main() == 1
    assert not out.exists()


def test_main_exits_nonzero_on_fetch_failure(monkeypatch, tmp_path):
    mod = load_module()

    def boom(_day):
        raise RuntimeError("boom")

    monkeypatch.setattr(mod, "fetch_day", boom)
    out = tmp_path / "spot_basis.csv"
    monkeypatch.setattr(
        "sys.argv",
        ["fetch-spot-basis.py", "--out", str(out), "--date", "20261224"],
    )
    assert mod.main() == 1
    assert not out.exists()
