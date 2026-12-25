-- 原子装载套利监控前瞻纸面账本（DEC-274）。
-- 由 deploy/collector/run-collector.sh 在 update-spread-paper-ledger.py 生成
-- `/tmp/spread_paper_trades.csv` 后执行。

begin;

create temp table stage_spread_paper_trades (
    workspace_id uuid not null,
    book text not null,
    signal_date date not null,
    pool text not null,
    instrument_1 text not null,
    contract_1 text not null,
    instrument_2 text not null,
    contract_2 text not null,
    is_cross_variety boolean not null,
    direction text not null,
    status text not null,
    risk_budget_pct numeric(10, 6) not null,
    position_weight numeric(10, 6),
    signal_spread numeric(20, 8) not null,
    s1_stop_level numeric(20, 8),
    target_mid_level numeric(20, 8),
    stop_distance_pts numeric(20, 8),
    entry_date date,
    entry_spread numeric(20, 8),
    entry_leg_ref_price numeric(20, 8),
    latest_date date,
    latest_spread numeric(20, 8),
    latest_days_left integer,
    held_days integer not null,
    exit_trigger_date date,
    exit_reason text,
    exit_date date,
    exit_spread numeric(20, 8),
    pnl_points numeric(20, 8),
    gross_return numeric(14, 8),
    net_return_5bps numeric(14, 8),
    weighted_net_return numeric(14, 8),
    note text
) on commit drop;

\copy stage_spread_paper_trades from '/tmp/spread_paper_trades.csv' with (format csv, header true, null '')

delete from spread_paper_trades
 where signal_date >= date '2026-12-01';

insert into spread_paper_trades (
    workspace_id, book, signal_date, pool,
    instrument_1, contract_1, instrument_2, contract_2, is_cross_variety,
    direction, status, risk_budget_pct, position_weight,
    signal_spread, s1_stop_level, target_mid_level, stop_distance_pts,
    entry_date, entry_spread, entry_leg_ref_price,
    latest_date, latest_spread, latest_days_left, held_days,
    exit_trigger_date, exit_reason, exit_date, exit_spread,
    pnl_points, gross_return, net_return_5bps, weighted_net_return, note,
    updated_at
)
select
    workspace_id, book, signal_date, pool,
    instrument_1, contract_1, instrument_2, contract_2, is_cross_variety,
    direction, status, risk_budget_pct, position_weight,
    signal_spread, s1_stop_level, target_mid_level, stop_distance_pts,
    entry_date, entry_spread, entry_leg_ref_price,
    latest_date, latest_spread, latest_days_left, held_days,
    exit_trigger_date, exit_reason, exit_date, exit_spread,
    pnl_points, gross_return, net_return_5bps, weighted_net_return, note,
    now()
  from stage_spread_paper_trades
on conflict (workspace_id, book, signal_date, contract_1, contract_2)
do update set
    status = excluded.status,
    risk_budget_pct = excluded.risk_budget_pct,
    position_weight = excluded.position_weight,
    s1_stop_level = excluded.s1_stop_level,
    target_mid_level = excluded.target_mid_level,
    stop_distance_pts = excluded.stop_distance_pts,
    entry_date = excluded.entry_date,
    entry_spread = excluded.entry_spread,
    entry_leg_ref_price = excluded.entry_leg_ref_price,
    latest_date = excluded.latest_date,
    latest_spread = excluded.latest_spread,
    latest_days_left = excluded.latest_days_left,
    held_days = excluded.held_days,
    exit_trigger_date = excluded.exit_trigger_date,
    exit_reason = excluded.exit_reason,
    exit_date = excluded.exit_date,
    exit_spread = excluded.exit_spread,
    pnl_points = excluded.pnl_points,
    gross_return = excluded.gross_return,
    net_return_5bps = excluded.net_return_5bps,
    weighted_net_return = excluded.weighted_net_return,
    note = excluded.note,
    updated_at = now();

select 'SPREAD_PAPER_LOADED' as tag, book, count(*) as rows
  from spread_paper_trades
 group by book
 order by book;

commit;
