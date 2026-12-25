use crate::auth::{self, AuthError, AuthState, Permission};
use application::spread_analytics::{
    ProviderContractMonths, ProviderEndpoint, ProviderResultKind, ProviderSeries, ProviderVariety,
    SANHE_PROVIDER_ALGORITHM_VERSION, SANHE_PROVIDER_CODE, SANHE_SOURCE_CODE,
    SANHE_SOURCE_DISPLAY_NAME, SpreadProviderError, SpreadProviderErrorKind, SpreadSeriesProvider,
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use common::ApiResponse;
use database::spread_analytics::{
    FavoriteLeg, NewFavorite, NewProviderCache, SeriesPersistence, SpreadRepositoryError,
};
use domain::seat_cost::{CostPoint, DailyPosition, build_cost_series, build_variety_series};
use domain::seat_net_position::{
    SeatContractDay, as_of_day, build_net_position_series, mark_unpublished_and_extend_tail,
};
use domain::spread_analytics::{
    ContinuousPoint, DEFAULT_RULE_VERSION, RawSpreadPoint, STATISTICS_ALGORITHM_VERSION,
    SegmentBoundary, WINDOW_ALGORITHM_VERSION, WindowQuality, WindowSegment,
    WindowedSpreadAnalytics, calculate_windowed_analytics,
};
use infrastructure::sanhe_spread::SanheSpreadSeriesProvider;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
    time::{Duration, Instant},
};
use time::{Date, OffsetDateTime, UtcOffset};
use tracing::warn;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

#[derive(Clone)]
pub struct SpreadAnalyticsState {
    pub auth: Arc<AuthState>,
    pub provider: Arc<dyn SpreadSeriesProvider>,
    /// 总览报告表响应缓存,键=(工作区, 交易日),值=(**数据版本**, 已序列化响应)。
    ///
    /// 报告表下半的筹码列每次要对七家席位×金银跑全历史成本推算(实测十几秒,
    /// 这是"与席位页同引擎、不落表"设计的物理成本)。
    ///
    /// **失效由数据变化驱动,不由时间驱动**(2026-08-18 运营者纠正):
    /// 原先 15 分钟 TTL,意味着隔一会儿再打开就必然撞上重算,而空闲时段又在
    /// 反复重算一模一样的东西。现在缓存里存下算这份时的
    /// `report_data_version`(该交易日席位与行情的最近装载时刻),命中判断只比
    /// 版本:**数据没变就一直用这份,不管过了多久**;采集写了新数,版本一变,
    /// 后台预热(3 分钟内)就把它算好,用户命中的仍是算好的。
    ///
    /// 手工改的东西(压力位、席位组)不体现在数据版本里,由写端点保存后
    /// `.clear()` 整体失效兜住。缓存的是 serde_json::Value 而不是响应结构体,
    /// 免去给整棵响应类型树加 Clone。
    pub report_cache: ReportCache,
    /// 净持仓查询缓存(DEC-148,2026-08-25 运营者:「刷新一遍就要重新计算…应该跟
    /// 总览的那个图一样,每天数据采集完成之后算完一遍,后续采集数据之前不用重算」)。
    /// 与 report_cache 同一设计(DEC-078):版本查询毫秒级,保护的是逐「席位×合约」
    /// 的成本推算。键含完整查询参数——五窗/品种页每天敲的是同一批键,天然全命中。
    pub net_position_cache: NetPositionCache,
    /// 席位「下拉选项」缓存(2026-09-09)。**保护的不是成本推算,是两条元数据查询**:
    /// `seat_members`(全部会员,跳跃扫描)与 `seat_member_contracts`(某家持有过的合约)。
    ///
    /// 为什么单独加:2026-09-09 生产日志实测,机构资金页的逐合约小窗一次开五个窗、
    /// 并发打同一个端点,慢查询告警里满屏是这两条 —— `seat_members` **2.19~2.27 秒**
    /// (代码注释里记的「生产实测 235 毫秒」是 2026-08 的事,席位表这半个月长了
    /// 燃油等新品种,会员数到 307),`select distinct contract` 1.53 秒,
    /// 再叠上连接池等待 2.2 秒。**这两条与成本一点关系都没有,纯粹是喂下拉框的**,
    /// 却在每次未命中时按「每家一条」重跑。
    ///
    /// 口径与另外两个缓存一致:**版本一变就失效,版本没变就一直用**。
    pub seat_meta_cache: SeatMetaCache,
    /// `seat_meta_cache` 的并发合并锁（singleflight），防止多小窗同时穿透打爆 DB。
    pub seat_meta_inflight: SeatMetaInflight,
}

const REPORT_CACHE_MAX_ENTRIES: usize = 8;
const NET_POSITION_CACHE_MAX_ENTRIES: usize = 160;
const SEAT_META_CACHE_MAX_ENTRIES: usize = 512;

/// 报告表缓存的类型拆名(clippy type-complexity):键=(工作区, 交易日),
/// 值=(算这份时的数据版本, 已序列化响应)。版本见 `report_data_version`。
type ReportCache =
    Arc<tokio::sync::RwLock<HashMap<(Uuid, Date), (Option<OffsetDateTime>, serde_json::Value)>>>;

/// 净持仓缓存:键=(工作区, 规范化查询串 instrument|members|contract|trade_date),
/// 值=(算这份时的数据版本, 写入时刻, 已序列化响应)。带上限淘汰，防止长期运行撑爆 Swap。
type NetPositionCache = Arc<
    tokio::sync::RwLock<
        HashMap<(Uuid, String), (Option<OffsetDateTime>, Instant, serde_json::Value)>,
    >,
>;

/// 席位元数据缓存:键=(工作区, "members|品种" 或 "contracts|品种|会员"),
/// 值=(算这份时的数据版本, 写入时刻, 结果列表)。带上限淘汰，防止长期运行膨胀。
type SeatMetaCache = Arc<
    tokio::sync::RwLock<HashMap<(Uuid, String), (Option<OffsetDateTime>, Instant, Vec<String>)>>,
>;

type SeatMetaInflight =
    Arc<tokio::sync::Mutex<HashMap<(Uuid, String), Arc<tokio::sync::Mutex<()>>>>>;

fn insert_report_cache(
    cache: &mut HashMap<(Uuid, Date), (Option<OffsetDateTime>, serde_json::Value)>,
    key: (Uuid, Date),
    version: Option<OffsetDateTime>,
    value: serde_json::Value,
) {
    if !cache.contains_key(&key) {
        while cache.len() >= REPORT_CACHE_MAX_ENTRIES {
            if let Some(oldest_key) = cache.keys().min_by_key(|(_, d)| *d).copied() {
                cache.remove(&oldest_key);
            } else {
                break;
            }
        }
    }
    cache.insert(key, (version, value));
}

fn insert_bounded_timed_cache<V>(
    cache: &mut HashMap<(Uuid, String), (Option<OffsetDateTime>, Instant, V)>,
    key: (Uuid, String),
    version: Option<OffsetDateTime>,
    value: V,
    max_entries: usize,
) {
    if !cache.contains_key(&key) && cache.len() >= max_entries {
        if version.is_some() {
            cache.retain(|_, (cached_ver, _, _)| *cached_ver == version);
        }
        while cache.len() >= max_entries {
            if let Some(oldest_key) = cache
                .iter()
                .min_by_key(|(_, (_, ts, _))| *ts)
                .map(|(k, _)| k.clone())
            {
                cache.remove(&oldest_key);
            } else {
                break;
            }
        }
    }
    cache.insert(key, (version, Instant::now(), value));
}

async fn singleflight_seat_meta<F, Fut>(
    cache: &SeatMetaCache,
    inflight: &SeatMetaInflight,
    key: (Uuid, String),
    version: Option<OffsetDateTime>,
    loader: F,
) -> Result<Vec<String>, sqlx::Error>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<Vec<String>, sqlx::Error>>,
{
    if version.is_some()
        && let Some((cached, _, value)) = cache.read().await.get(&key)
        && *cached == version
    {
        return Ok(value.clone());
    }
    let key_lock = {
        let mut map = inflight.lock().await;
        map.entry(key.clone())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    };
    let _guard = key_lock.lock().await;
    if version.is_some()
        && let Some((cached, _, value)) = cache.read().await.get(&key)
        && *cached == version
    {
        return Ok(value.clone());
    }
    let fresh = loader().await?;
    {
        let mut map = cache.write().await;
        insert_bounded_timed_cache(
            &mut map,
            key.clone(),
            version,
            fresh.clone(),
            SEAT_META_CACHE_MAX_ENTRIES,
        );
    }
    drop(_guard);
    let mut inflight_map = inflight.lock().await;
    if inflight_map
        .get(&key)
        .is_some_and(|entry| Arc::ptr_eq(entry, &key_lock) && Arc::strong_count(entry) == 2)
    {
        inflight_map.remove(&key);
    }
    Ok(fresh)
}

/// 后台预热的巡检间隔。每次只做一条 `report_data_version` 轻查询,
/// **版本没变就什么都不做**——所以间隔短不等于费 CPU。
const REPORT_WARM_INTERVAL: Duration = Duration::from_secs(180);

/// 带版本缓存与并发合并（singleflight）的「全部会员」。见 `SeatMetaCache` 的说明:
/// 它喂的是下拉框,与成本推算无关,但在生产上是逐合约小窗最慢的一条(2.2 秒)。
async fn cached_seat_members(
    state: &Arc<SpreadAnalyticsState>,
    workspace: Uuid,
    instrument: &str,
    version: Option<OffsetDateTime>,
) -> Result<Vec<String>, sqlx::Error> {
    let key = (workspace, format!("members|{instrument}"));
    let pool = state.auth.pool.clone();
    let inst = instrument.to_string();
    singleflight_seat_meta(
        &state.seat_meta_cache,
        &state.seat_meta_inflight,
        key,
        version,
        move || async move {
            database::spread_analytics::seat_members(&pool, workspace, Some(&inst)).await
        },
    )
    .await
}

/// 带版本缓存与并发合并（singleflight）的「某家持有过的合约」。
async fn cached_seat_member_contracts(
    state: &Arc<SpreadAnalyticsState>,
    workspace: Uuid,
    member: &str,
    instrument: &str,
    version: Option<OffsetDateTime>,
) -> Result<Vec<String>, sqlx::Error> {
    let key = (workspace, format!("contracts|{instrument}|{member}"));
    let pool = state.auth.pool.clone();
    let mem = member.to_string();
    let inst = instrument.to_string();
    singleflight_seat_meta(
        &state.seat_meta_cache,
        &state.seat_meta_inflight,
        key,
        version,
        move || async move {
            database::spread_analytics::seat_member_contracts(&pool, workspace, &mem, &inst).await
        },
    )
    .await
}

/// 报告表后台预热:让「打开就是算好的」成为常态。
///
/// 它做的事很窄:每 3 分钟查一次数据版本,**变了才算**。所以采集落库之后
/// 最多 3 分钟,页面上就是算好的新数;数据没动的时段它一次重算都不做。
///
/// 为什么放在 API 进程里而不是像价差预热那样做成一条 cron:**报告表的缓存在
/// 进程内存里**,外部进程(compose run 起的临时容器)算完写进的是它自己的内存,
/// 对正在服务的这个进程毫无影响。要么把缓存落库,要么就由这个进程自己算——
/// 单人面板选后者,省一张表和一次失效设计。
///
/// 失败只记日志不重试:下一轮巡检自然会再试,而报告表算不出来时页面仍能按
/// 原路径实时算(只是慢),不该因为预热失败就让服务起不来。
pub fn spawn_report_warmer(state: Arc<SpreadAnalyticsState>) {
    tokio::spawn(async move {
        // 启动后先等一会:让迁移、健康检查、首批请求先过去,别一上来就占十几秒 CPU。
        tokio::time::sleep(Duration::from_secs(45)).await;
        loop {
            if let Err(error) = warm_latest_report(&state).await {
                tracing::warn!(%error, "report warm failed; will retry next tick");
            }
            tokio::time::sleep(REPORT_WARM_INTERVAL).await;
        }
    });
}

async fn warm_latest_report(state: &Arc<SpreadAnalyticsState>) -> anyhow::Result<()> {
    // 单人面板只有一个工作区;真有多个也该每个都预热,所以照实遍历。
    let workspaces: Vec<Uuid> = sqlx::query_scalar("select id from workspaces")
        .fetch_all(&state.auth.pool)
        .await?;
    for workspace in workspaces {
        let Some(trade_date) =
            database::spread_analytics::seat_trade_dates(&state.auth.pool, workspace, None, 1)
                .await?
                .into_iter()
                .next()
        else {
            continue; // 这个工作区还没有席位数据,没什么可预热的
        };
        let version = database::spread_analytics::report_data_version(
            &state.auth.pool,
            workspace,
            trade_date,
        )
        .await?;
        let current = state
            .report_cache
            .read()
            .await
            .get(&(workspace, trade_date))
            .is_some_and(|(cached_version, _)| *cached_version == version);
        if current {
            continue; // 数据没动过,这份缓存还是对的
        }
        let started = Instant::now();
        compute_overview_report(state, workspace, trade_date, version, Uuid::now_v7())
            .await
            .map_err(|_| anyhow::anyhow!("compute_overview_report failed"))?;
        tracing::info!(
            %workspace, %trade_date, elapsed_ms = started.elapsed().as_millis(),
            "report cache warmed"
        );
    }
    Ok(())
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SpreadErrorBody {
    pub code: String,
    pub message: &'static str,
    pub retry_after_seconds: Option<u64>,
}

#[derive(Debug)]
pub enum SpreadApiError {
    Validation(&'static str, Uuid),
    Auth(AuthError, Uuid),
    Provider(SpreadProviderErrorKind, Option<u64>, Uuid),
    Conflict(&'static str, Uuid),
    NotFound(&'static str, Uuid),
    Internal(Uuid),
}

impl SpreadApiError {
    fn request_id(&self) -> Uuid {
        match self {
            Self::Validation(_, id)
            | Self::Auth(_, id)
            | Self::Provider(_, _, id)
            | Self::Conflict(_, id)
            | Self::NotFound(_, id)
            | Self::Internal(id) => *id,
        }
    }

    fn code(&self) -> String {
        match self {
            Self::Validation(code, _) | Self::Conflict(code, _) | Self::NotFound(code, _) => {
                (*code).to_string()
            }
            Self::Auth(error, _) => error.code().to_string(),
            Self::Provider(kind, _, _) => kind.stable_code().to_string(),
            Self::Internal(_) => "internal_error".to_string(),
        }
    }

    fn status(&self) -> StatusCode {
        match self {
            Self::Validation(_, _) => StatusCode::BAD_REQUEST,
            Self::Auth(error, _) => error.status(),
            Self::Provider(SpreadProviderErrorKind::ContractChanged, _, _) => {
                StatusCode::BAD_GATEWAY
            }
            Self::Provider(_, _, _) => StatusCode::SERVICE_UNAVAILABLE,
            Self::Conflict(_, _) => StatusCode::CONFLICT,
            Self::NotFound(_, _) => StatusCode::NOT_FOUND,
            Self::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    fn message(&self) -> &'static str {
        match self {
            Self::Validation(_, _) => "request is invalid",
            Self::Auth(error, _) => error.message(),
            Self::Provider(_, _, _) => "spread data provider is unavailable",
            Self::Conflict(_, _) => "request conflicts with current state",
            Self::NotFound(_, _) => "resource is not visible",
            Self::Internal(_) => "internal error",
        }
    }

    fn retry_after_seconds(&self) -> Option<u64> {
        match self {
            Self::Provider(_, retry_after, _) => *retry_after,
            _ => None,
        }
    }
}

impl IntoResponse for SpreadApiError {
    fn into_response(self) -> Response {
        let request_id = self.request_id();
        let status = self.status();
        let body = SpreadErrorBody {
            code: self.code(),
            message: self.message(),
            retry_after_seconds: self.retry_after_seconds(),
        };
        (status, Json(ApiResponse::new(body, request_id))).into_response()
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct SourceMetadata {
    pub provider: String,
    pub source_code: String,
    pub source_display_name: String,
    pub source_type: String,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub fetched_at: OffsetDateTime,
    #[serde(serialize_with = "domain::spread_analytics::date_serde::option::serialize")]
    #[schema(value_type = Option<String>, format = Date)]
    pub data_cutoff_at: Option<Date>,
    pub price_basis: String,
    pub raw_leg_prices_available: bool,
    pub provider_algorithm_version: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct VarietiesResponse {
    pub source: SourceMetadata,
    pub items: Vec<ProviderVariety>,
    pub result_kind: ProviderResultKind,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MonthsResponse {
    pub source: SourceMetadata,
    pub variety: String,
    pub months: Vec<String>,
    pub basis: Option<i64>,
    pub basis_semantics_confirmed: bool,
    pub result_kind: ProviderResultKind,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FreeSpreadLeg {
    pub variety: String,
    pub symbol: String,
    pub month: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct FreeSpreadQueryRequest {
    pub provider: String,
    pub leg1: FreeSpreadLeg,
    pub leg2: FreeSpreadLeg,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AlgorithmVersions {
    pub provider: String,
    pub window: String,
    pub statistics: String,
    pub rule: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ContinuousSeriesResponse {
    pub trace: AnalysisTrace,
    pub points: Vec<ContinuousPoint>,
    pub segment_boundaries: Vec<SegmentBoundary>,
    #[schema(value_type = Option<f64>)]
    pub current_value: Option<Decimal>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AnalysisTrace {
    pub provider: String,
    pub source_code: String,
    #[serde(serialize_with = "domain::spread_analytics::date_serde::option::serialize")]
    #[schema(value_type = Option<String>, format = Date)]
    pub data_cutoff_at: Option<Date>,
    pub price_basis: String,
    #[serde(serialize_with = "domain::spread_analytics::date_serde::option::serialize")]
    #[schema(value_type = Option<String>, format = Date)]
    pub sample_start: Option<Date>,
    #[serde(serialize_with = "domain::spread_analytics::date_serde::option::serialize")]
    #[schema(value_type = Option<String>, format = Date)]
    pub sample_end: Option<Date>,
    pub sample_count: u32,
    pub excluded_point_count: u32,
    pub calendar_version_ids: Vec<Uuid>,
    pub window_algorithm_version: String,
    pub statistics_algorithm_version: String,
    pub rule_version: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SeasonalSeriesResponse {
    pub trace: AnalysisTrace,
    pub axis: Vec<String>,
    pub years: Vec<domain::spread_analytics::SeasonalYearSeries>,
    pub current_year: Option<i32>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MonthlyMatrixResponse {
    pub trace: AnalysisTrace,
    pub years: Vec<domain::spread_analytics::MonthlyYearRow>,
    pub up_ratios: Vec<domain::spread_analytics::MonthlyUpRatio>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct FreeSpreadQueryResponse {
    pub series_id: Uuid,
    pub source: SourceMetadata,
    pub query: FreeSpreadQueryEcho,
    pub quality: WindowQuality,
    pub algorithm_versions: AlgorithmVersions,
    pub continuous_series: ContinuousSeriesResponse,
    pub seasonal_series: SeasonalSeriesResponse,
    pub monthly_matrix: MonthlyMatrixResponse,
    pub segments: Vec<WindowSegment>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct FreeSpreadQueryEcho {
    pub provider: String,
    pub leg1: FreeSpreadLeg,
    pub leg2: FreeSpreadLeg,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateFavoriteRequest {
    pub name: String,
    pub provider: String,
    pub leg1: FreeSpreadLeg,
    pub leg2: FreeSpreadLeg,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct FavoriteResponse {
    pub id: Uuid,
    pub name: String,
    pub provider: String,
    pub leg1: FreeSpreadLeg,
    pub leg2: FreeSpreadLeg,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub created_at: OffsetDateTime,
}

#[derive(Debug)]
struct CachedFetch<T> {
    data: T,
    fetched_at: OffsetDateTime,
    result_kind: ProviderResultKind,
    payload_hash: String,
}

#[utoipa::path(
    get,
    path = "/api/v1/spread-analytics/providers/sanhe/varieties",
    security(("session_cookie" = [])),
    responses(
        (status = 200, body = VarietiesResponse),
        (status = 401, body = SpreadErrorBody),
        (status = 403, body = SpreadErrorBody),
        (status = 502, body = SpreadErrorBody),
        (status = 503, body = SpreadErrorBody)
    )
)]
pub async fn list_varieties(
    State(state): State<Arc<SpreadAnalyticsState>>,
    headers: HeaderMap,
) -> Result<Response, SpreadApiError> {
    let request_id = Uuid::now_v7();
    let _context = read_context(&state, &headers, request_id).await?;
    let fetched = load_varieties(&state, request_id).await?;
    Ok(Json(ApiResponse::new(
        VarietiesResponse {
            source: source_metadata(fetched.fetched_at, None, false),
            items: fetched.data,
            result_kind: fetched.result_kind,
        },
        request_id,
    ))
    .into_response())
}

#[utoipa::path(
    get,
    path = "/api/v1/spread-analytics/providers/sanhe/varieties/{variety}/months",
    params(("variety" = String, Path)),
    security(("session_cookie" = [])),
    responses(
        (status = 200, body = MonthsResponse),
        (status = 400, body = SpreadErrorBody),
        (status = 401, body = SpreadErrorBody),
        (status = 403, body = SpreadErrorBody),
        (status = 502, body = SpreadErrorBody),
        (status = 503, body = SpreadErrorBody)
    )
)]
pub async fn list_months(
    State(state): State<Arc<SpreadAnalyticsState>>,
    headers: HeaderMap,
    Path(variety): Path<String>,
) -> Result<Response, SpreadApiError> {
    let request_id = Uuid::now_v7();
    let _context = read_context(&state, &headers, request_id).await?;
    validate_text(&variety, 1, 40).map_err(|code| SpreadApiError::Validation(code, request_id))?;
    let known = load_varieties(&state, request_id).await?.data;
    if !known.iter().any(|item| item.name == variety.trim()) {
        return Err(SpreadApiError::Validation(
            "provider_selection_invalid",
            request_id,
        ));
    }
    let fetched = load_months(&state, variety.trim(), request_id).await?;
    Ok(Json(ApiResponse::new(
        MonthsResponse {
            source: source_metadata(fetched.fetched_at, None, false),
            variety: fetched.data.variety,
            months: fetched.data.months,
            basis: fetched.data.basis,
            basis_semantics_confirmed: false,
            result_kind: fetched.result_kind,
        },
        request_id,
    ))
    .into_response())
}

#[utoipa::path(
    get,
    path = "/api/v1/spread-analytics/providers/self/varieties",
    security(("session_cookie" = [])),
    responses(
        (status = 200, body = VarietiesResponse),
        (status = 401, body = SpreadErrorBody),
        (status = 403, body = SpreadErrorBody)
    )
)]
pub async fn list_own_varieties(
    State(state): State<Arc<SpreadAnalyticsState>>,
    headers: HeaderMap,
) -> Result<Response, SpreadApiError> {
    let request_id = Uuid::now_v7();
    let context = read_context(&state, &headers, request_id).await?;
    let items = database::spread_analytics::own_varieties(&state.auth.pool, context.workspace_id())
        .await
        .map_err(|_| SpreadApiError::Internal(request_id))?;
    // 这条读的是我们自己的库，没有上游可以不可用，所以不存在 502/503。
    let result_kind = if items.is_empty() {
        ProviderResultKind::Empty
    } else {
        ProviderResultKind::Ok
    };
    Ok(Json(ApiResponse::new(
        VarietiesResponse {
            source: source_metadata(OffsetDateTime::now_utc(), None, true),
            items: items
                .into_iter()
                .map(|item| ProviderVariety {
                    market: item.market,
                    name: item.name,
                    symbol: item.symbol,
                })
                .collect(),
            result_kind,
        },
        request_id,
    ))
    .into_response())
}

#[utoipa::path(
    get,
    path = "/api/v1/spread-analytics/providers/self/varieties/{variety}/months",
    params(("variety" = String, Path)),
    security(("session_cookie" = [])),
    responses(
        (status = 200, body = MonthsResponse),
        (status = 400, body = SpreadErrorBody),
        (status = 401, body = SpreadErrorBody),
        (status = 403, body = SpreadErrorBody)
    )
)]
pub async fn list_own_months(
    State(state): State<Arc<SpreadAnalyticsState>>,
    headers: HeaderMap,
    Path(variety): Path<String>,
) -> Result<Response, SpreadApiError> {
    let request_id = Uuid::now_v7();
    let context = read_context(&state, &headers, request_id).await?;
    validate_text(&variety, 1, 40).map_err(|code| SpreadApiError::Validation(code, request_id))?;
    let wanted = variety.trim();
    // 路径上给的是中文名，库里按代码存，所以先在自己的品种表里认一遍——
    // 顺带挡掉不认识的名字，免得把任意字符串当成代码去查。
    let known = database::spread_analytics::own_varieties(&state.auth.pool, context.workspace_id())
        .await
        .map_err(|_| SpreadApiError::Internal(request_id))?;
    let matched = known
        .into_iter()
        .find(|item| item.name == wanted || item.symbol == wanted.to_ascii_uppercase())
        .ok_or(SpreadApiError::Validation(
            "provider_selection_invalid",
            request_id,
        ))?;
    let months = database::spread_analytics::own_contract_months(
        &state.auth.pool,
        context.workspace_id(),
        &matched.symbol,
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?;
    let result_kind = if months.is_empty() {
        ProviderResultKind::Empty
    } else {
        ProviderResultKind::Ok
    };
    Ok(Json(ApiResponse::new(
        MonthsResponse {
            source: source_metadata(OffsetDateTime::now_utc(), None, true),
            variety: matched.name,
            months,
            // 基差是三禾自己算的一个数，我们这条没有对应物，不编一个填进去。
            basis: None,
            basis_semantics_confirmed: false,
            result_kind,
        },
        request_id,
    ))
    .into_response())
}

/// 自研来源下，一条腿是否成立：品种要在我们自己有数据的列表里，
/// 月份要是该品种当前挂牌的月份之一。
async fn validate_own_selection(
    state: &SpreadAnalyticsState,
    workspace_id: Uuid,
    leg: &FreeSpreadLeg,
    request_id: Uuid,
) -> Result<(), SpreadApiError> {
    let known = database::spread_analytics::own_varieties(&state.auth.pool, workspace_id)
        .await
        .map_err(|_| SpreadApiError::Internal(request_id))?;
    let wanted = leg.variety.trim();
    let matched = known
        .into_iter()
        .find(|item| item.name == wanted || item.symbol == leg.symbol.trim().to_ascii_uppercase())
        .ok_or(SpreadApiError::Validation(
            "provider_selection_invalid",
            request_id,
        ))?;
    let months = database::spread_analytics::own_contract_months(
        &state.auth.pool,
        workspace_id,
        &matched.symbol,
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?;
    if !months.iter().any(|month| month == leg.month.trim()) {
        return Err(SpreadApiError::Validation(
            "provider_selection_invalid",
            request_id,
        ));
    }
    Ok(())
}

/// 自建价差引擎的来源标识。与三禾并存而不是取代：切换只是请求里的一个字符串，
/// 出了问题可以立刻切回去，也便于把两边的数字摆在一起比。
/// 席位日期选择器能列出的交易日上限。这不是分页，是防跑飞的兜底——
/// 全库 2008 年至今也只有 4516 个交易日，6000 留了约六年的余量。
///
/// 原值是 400。它在会员更名合并之前不显眼（高盛期货本来就只有更名后的 55 天），
/// 合并出 691 天之后立刻成了新的天花板：运营者仍然翻不到 2024-12 以前。
///
/// 生产实测（必须用 futures_runtime + RLS，超级用户测出来的数字不作数，
/// 见 database 侧 MEMBER_KEY 上的教训）：带会员过滤 691 天 8.5 毫秒；
/// 不带会员过滤（首次加载、还没选席位）4516 天 827 毫秒。
/// 试过把会员那套递归跳跃扫描搬来做日期，反而更慢（1397 毫秒）——
/// `trade_date` 没有可用的前导索引，普通 distinct 才是这里的最优解，别再搬。
const SEAT_DATE_LIMIT: i64 = 6000;

const SELF_PROVIDER_CODE: &str = "self";
const SELF_SOURCE_CODE: &str = "own_price_history";
const SELF_SOURCE_NAME: &str = "自建价差引擎（交易所行情）";

/// 席位每日持仓：选品种、选日期，看当天谁持了多少。
#[derive(Debug, Deserialize, ToSchema)]
pub struct SeatPositionsQuery {
    /// 会员简称。这一页以席位为主轴：选一个会员，看它在**全部品种**上的持仓，
    /// 而不是先选品种——先选品种就得为每个品种各看一遍同一个会员。
    pub member: Option<String>,
    /// 只看某个品种，可选。不给就是全部品种。
    pub instrument: Option<String>,
    /// 交易日；不给就用最近一个有数据的交易日。
    pub trade_date: Option<String>,
}

/// OpenAPI 用的形状，与 `database::spread_analytics::SeatPositionRow` 一一对应。
/// 数据库结构不直接暴给接口契约，免得改一处存储就动一次对外承诺。
#[derive(Debug, Serialize, ToSchema)]
pub struct SeatPositionItem {
    pub exchange: String,
    pub instrument: String,
    pub contract: Option<String>,
    pub is_variety_total: bool,
    pub variety_total_is_computed: bool,
    pub rank_type: String,
    pub rank: Option<i32>,
    pub member: String,
    pub quantity: String,
    pub change: Option<String>,
    pub source: String,
}

/// 某席位在某合约于所选交易日的**净持仓成本(推算)**。席位持仓表每个合约后面那个数。
///
/// 与净持仓子页同一个引擎(`build_cost_series`)算出的同一个数:该合约从有记录起
/// 逐日推到所选交易日。净持仓计价,多空不分开 —— 所以一个合约一个成本,
/// 不是多头一个、空头一个(口径见 `domain::seat_cost`)。
#[derive(Debug, Serialize, ToSchema)]
pub struct SeatContractCostItem {
    pub instrument: String,
    pub contract: String,
    /// 当日净持仓(持买减持卖)。`None` = 那天不在榜上,持仓未知。
    pub net_position: Option<String>,
    /// 净持仓成本(推算)。仓位为零、建仓当日无结算价、或不在榜时为空。
    pub cost: Option<String>,
    pub cost_unknown_reason: Option<String>,
}

/// 建仓日 → 成本引擎的输入。建仓接口与席位持仓表的成本列**共用这一处**,
/// 「两边都没有行 = 不在榜」「只缺一边按 0」这两条口径只写一次。
fn daily_positions_from(raw: &[database::spread_analytics::BuildingDay]) -> Vec<DailyPosition> {
    raw.iter()
        .map(|row| DailyPosition {
            trade_date: row.trade_date,
            // 两边都没有行 = 那天他不在榜上,持仓未知。
            // 只缺一边(例如只上了多头榜)沿用旧口径按 0 计:那是「不在空头
            // 前二十」,对这些主力席位而言与无空仓接近,且历来如此。
            net_position: match (&row.long_position, &row.short_position) {
                (None, None) => None,
                (long, short) => Some(
                    long.as_deref().map(parse_decimal).unwrap_or(Decimal::ZERO)
                        - short.as_deref().map(parse_decimal).unwrap_or(Decimal::ZERO),
                ),
            },
            settlement: row.settlement_price.as_deref().and_then(|v| v.parse().ok()),
        })
        .collect()
}

/// 从一条合约的成本序列里取所选交易日那一点。序列按日升序,没有那天 = 那天没记录。
fn cost_on(costs: &[CostPoint], day: Date) -> Option<&CostPoint> {
    costs.iter().find(|point| point.trade_date == day)
}

fn cost_item(
    instrument: String,
    contract: String,
    point: Option<&CostPoint>,
) -> SeatContractCostItem {
    SeatContractCostItem {
        instrument,
        contract,
        net_position: point.and_then(|p| p.net_position.map(|v| v.to_string())),
        cost: point.and_then(|p| p.cost.map(|v| v.round_dp(4).to_string())),
        cost_unknown_reason: match point {
            None => Some("no_record_that_day".to_string()),
            Some(p) => p.cost_unknown_reason.map(str::to_string),
        },
    }
}

/// 席位持仓表里出现的每个(品种, 合约)各跑一遍成本引擎,取所选交易日那一点。
/// 一个会员一天通常几个到几十个合约,逐个查对自用面板可接受;换来的是不在
/// positions 的 SQL 里再拼一套成本逻辑。
async fn contract_costs(
    pool: &sqlx::PgPool,
    workspace_id: Uuid,
    member: &str,
    rows: &[database::spread_analytics::SeatPositionRow],
    day: Date,
    request_id: Uuid,
) -> Result<Vec<SeatContractCostItem>, SpreadApiError> {
    let mut pairs: Vec<(String, String)> = rows
        .iter()
        .filter(|row| !row.is_variety_total && row.rank_type != "volume")
        .filter_map(|row| row.contract.clone().map(|c| (row.instrument.clone(), c)))
        .collect();
    pairs.sort();
    pairs.dedup();
    let mut factors: HashMap<String, Decimal> = HashMap::new();
    let mut out = Vec::with_capacity(pairs.len());
    for (instrument, contract) in pairs {
        let factor = match factors.get(&instrument) {
            Some(f) => *f,
            None => {
                let multiplier = database::spread_analytics::instrument_price_multiplier(
                    pool,
                    workspace_id,
                    &instrument,
                )
                .await
                .map_err(|_| SpreadApiError::Internal(request_id))?;
                let f: Decimal = multiplier
                    .as_deref()
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(Decimal::ZERO);
                factors.insert(instrument.clone(), f);
                f
            }
        };
        let raw = database::spread_analytics::load_building_days(
            pool,
            workspace_id,
            &instrument,
            member,
            Some(contract.as_str()),
        )
        .await
        .map_err(|_| SpreadApiError::Internal(request_id))?;
        let series = build_cost_series(&daily_positions_from(&raw), factor);
        out.push(cost_item(instrument, contract, cost_on(&series, day)));
    }
    Ok(out)
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SeatPositionsResponse {
    pub member: Option<String>,
    pub instrument: Option<String>,
    /// 有过持仓的会员名录，供顶部选择器使用。
    pub members: Vec<String>,
    #[serde(serialize_with = "domain::spread_analytics::date_serde::option::serialize")]
    #[schema(value_type = Option<String>, format = Date)]
    pub trade_date: Option<Date>,
    /// 该品种有数据的交易日，最新在前，供界面做日期选择。
    #[schema(value_type = Vec<String>)]
    pub available_dates: Vec<String>,
    /// 这个品种的席位数据最早从哪天起。五个品种有十几年、大商所三个只有三年，
    /// 不说清楚的话，一张空图看起来像"这个席位没持仓"，而不是"这段没有数据"。
    #[serde(serialize_with = "domain::spread_analytics::date_serde::option::serialize")]
    #[schema(value_type = Option<String>, format = Date)]
    pub coverage_start: Option<Date>,
    #[schema(value_type = Vec<SeatPositionItem>)]
    pub rows: Vec<database::spread_analytics::SeatPositionRow>,
    /// `rows` 里每个合约在所选交易日的净持仓成本(推算),运营者 2026-08-22 要求
    /// 摆在多头/空头持仓后面。没选会员时为空(与 rows 同步)。
    pub costs: Vec<SeatContractCostItem>,
}

#[utoipa::path(
    get,
    path = "/api/v1/spread-analytics/seats/positions",
    params(
        ("instrument" = String, Query),
        ("trade_date" = Option<String>, Query)
    ),
    security(("session_cookie" = [])),
    responses(
        (status = 200, body = SeatPositionsResponse),
        (status = 400, body = SpreadErrorBody),
        (status = 401, body = SpreadErrorBody),
        (status = 403, body = SpreadErrorBody)
    )
)]
pub async fn query_seat_positions(
    State(state): State<Arc<SpreadAnalyticsState>>,
    headers: HeaderMap,
    Query(query): Query<SeatPositionsQuery>,
) -> Result<Response, SpreadApiError> {
    let request_id = Uuid::now_v7();
    let context = read_context(&state, &headers, request_id).await?;
    let instrument = query
        .instrument
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_ascii_uppercase);
    if instrument
        .as_deref()
        .is_some_and(|value| !value.chars().all(|c| c.is_ascii_uppercase()))
    {
        return Err(SpreadApiError::Validation("invalid_instrument", request_id));
    }
    let member = query
        .member
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let members = database::spread_analytics::seat_members(
        &state.auth.pool,
        context.workspace_id(),
        instrument.as_deref(),
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?;
    let dates = database::spread_analytics::seat_trade_dates(
        &state.auth.pool,
        context.workspace_id(),
        member.as_deref(),
        SEAT_DATE_LIMIT,
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?;
    // 明确要哪天就用哪天；没说就用最近有数据的一天，而不是今天——
    // 今天很可能还没收盘，给一张空表不如给最近一张真表。
    let trade_date = match query.trade_date.as_deref().map(str::trim) {
        Some(raw) if !raw.is_empty() => Some(
            Date::parse(raw, &time::format_description::well_known::Iso8601::DATE)
                .map_err(|_| SpreadApiError::Validation("invalid_trade_date", request_id))?,
        ),
        _ => dates.first().copied(),
    };
    // 没选会员就不出行：全市场一天上万行，一次全给既慢又没人看得完。
    let rows = match (trade_date, member.as_deref()) {
        (Some(day), Some(_)) => database::spread_analytics::load_seat_positions(
            &state.auth.pool,
            context.workspace_id(),
            member.as_deref(),
            instrument.as_deref(),
            day,
        )
        .await
        .map_err(|_| SpreadApiError::Internal(request_id))?,
        _ => Vec::new(),
    };
    let costs = match (trade_date, member.as_deref()) {
        (Some(day), Some(name)) => {
            contract_costs(
                &state.auth.pool,
                context.workspace_id(),
                name,
                &rows,
                day,
                request_id,
            )
            .await?
        }
        _ => Vec::new(),
    };
    Ok(Json(ApiResponse::new(
        SeatPositionsResponse {
            member,
            instrument,
            members,
            trade_date,
            available_dates: dates.iter().map(ToString::to_string).collect(),
            coverage_start: dates.last().copied(),
            rows,
            costs,
        },
        request_id,
    ))
    .into_response())
}

/// 建仓过程：一个席位在一个合约（或整个品种）上，逐日的持仓、成本与盈亏。
#[derive(Debug, Deserialize, ToSchema)]
pub struct SeatBuildingQuery {
    pub instrument: String,
    pub member: String,
    /// 不给就是品种汇总。运营者要求两个视图都有：单合约会因掉出前 20 而中断，
    /// 品种汇总几乎不会。
    pub contract: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct BuildingDayItem {
    pub trade_date: String,
    pub open_price: Option<String>,
    pub high_price: Option<String>,
    pub low_price: Option<String>,
    pub close_price: Option<String>,
    pub settlement_price: Option<String>,
    /// 三者皆可为 `None`：那天该席位掉出了前二十，持仓未知——**不是零**。
    /// 界面据此断开曲线并标注，而不是画一条穿过零的线。
    pub long_position: Option<String>,
    pub short_position: Option<String>,
    pub net_position: Option<String>,
    /// 净持仓成本（推算），不是成交均价——我们看不到成交明细。
    pub cost: Option<String>,
    pub daily_pnl: Option<String>,
    /// 自序列开头至今的当日盈亏累计。不可知的天按 0 计入，累计线不断开。
    pub cumulative_pnl: String,
    pub open_pnl: Option<String>,
    pub cost_unknown_reason: Option<String>,
    /// 品种汇总档才有：当日的多空两腿。单合约档为空。
    pub legs: Option<VarietyLegs>,
    /// 该日持仓含**回榜反推**成分:他实际未上榜,数字由回榜日的增减倒推
    /// (运营者 2026-08-17:所有席位的推算持仓都要打标)。
    pub inferred: bool,
}

/// 品种汇总当日的两腿。**这里的多空是按合约的净方向分的组**——净多的那些合约算
/// 「多单」，净空的算「空单」，两者相减才是净持仓。与多头榜/空头榜不是一回事：
/// 同一个合约上他既可能在多头榜也可能在空头榜，那两个数相减之后才进这里。
#[derive(Debug, Serialize, ToSchema)]
pub struct VarietyLegs {
    /// 净多的那些合约，手数相加。
    pub long_lots: String,
    /// 上面那些合约的净持仓成本，按手数加权。
    pub long_cost: Option<String>,
    /// `long_cost` 实际覆盖到的手数。小于 `long_lots` 说明有合约成本不可知，
    /// 那个均价只是已知部分的均价——界面要如实说明，不能让人当成全部持仓的成本。
    pub long_cost_lots: String,
    pub short_lots: String,
    pub short_cost: Option<String>,
    pub short_cost_lots: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SeatBuildingResponse {
    pub instrument: String,
    pub member: String,
    pub contract: Option<String>,
    pub is_variety_total: bool,
    /// 该品种的点值。鸡蛋是 10 而不是合约单位 5，用错盈亏正好差一倍。
    pub price_multiplier: Option<String>,
    /// 该品种有过持仓的会员，供界面选择。
    pub members: Vec<String>,
    /// 该会员在该品种上**历史持有过的全部合约**，新月份在前。
    /// 不随所选交易日变化：某个合约今天不在榜，不代表它的建仓过程不值得看。
    pub contracts: Vec<String>,
    /// 汇总档 K 线的口径：`open_interest_weighted` 或 `dominant_unadjusted`。
    /// 单合约档为 `None`——那是合约自己的真实行情，没有「口径」可言。
    ///
    /// 必须透出：图上那根 K 线是算出来的，不是任何一个合约的真实成交。界面不写明
    /// 是哪一种，看的人会当成真实价位去定止损。
    pub price_series_kind: Option<String>,
    pub days: Vec<BuildingDayItem>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct SaveTemplateNoteRequest {
    pub instrument_1: String,
    pub month_1: i32,
    pub instrument_2: String,
    pub month_2: i32,
    /// 空串 = 删除该模板的备注。
    pub note: String,
}

#[utoipa::path(
    put,
    path = "/api/v1/spread-analytics/monitor/template-note",
    security(("session_cookie" = [])),
    responses((status = 204), (status = 400), (status = 401), (status = 403))
)]
pub async fn save_template_note(
    State(state): State<Arc<SpreadAnalyticsState>>,
    headers: HeaderMap,
    Json(request): Json<SaveTemplateNoteRequest>,
) -> Result<Response, SpreadApiError> {
    let request_id = Uuid::now_v7();
    let context = write_context(
        &state,
        &headers,
        Permission::ManageOverviewReport,
        request_id,
    )
    .await?;
    let ok_inst =
        |s: &str| !s.is_empty() && s.len() <= 2 && s.chars().all(|c| c.is_ascii_uppercase());
    let note = request.note.trim();
    if !ok_inst(&request.instrument_1)
        || !ok_inst(&request.instrument_2)
        || !(1..=12).contains(&request.month_1)
        || !(1..=12).contains(&request.month_2)
        || note.chars().count() > 2000
    {
        return Err(SpreadApiError::Validation("invalid_note", request_id));
    }
    database::spread_analytics::save_template_note(
        &state.auth.pool,
        context.workspace_id(),
        &request.instrument_1,
        request.month_1,
        &request.instrument_2,
        request.month_2,
        note,
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?;
    Ok(axum::http::StatusCode::NO_CONTENT.into_response())
}

#[derive(Debug, Deserialize)]
pub struct MemberInstrumentsQuery {
    pub member: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MemberInstrumentsResponse {
    pub member: String,
    /// 该席位历史上持有过的全部品种。建仓过程的品种下拉用它,不随所选日期变化。
    pub instruments: Vec<String>,
}

#[utoipa::path(
    get,
    path = "/api/v1/spread-analytics/seats/member-instruments",
    params(("member" = String, Query)),
    security(("session_cookie" = [])),
    responses((status = 200, body = MemberInstrumentsResponse), (status = 401), (status = 403))
)]
pub async fn query_member_instruments(
    State(state): State<Arc<SpreadAnalyticsState>>,
    headers: HeaderMap,
    Query(query): Query<MemberInstrumentsQuery>,
) -> Result<Response, SpreadApiError> {
    let request_id = Uuid::now_v7();
    let context = read_context(&state, &headers, request_id).await?;
    let member = query.member.trim().to_string();
    if member.is_empty() || member.chars().count() > 40 {
        return Err(SpreadApiError::Validation("invalid_member", request_id));
    }
    let instruments = database::spread_analytics::load_member_instruments(
        &state.auth.pool,
        context.workspace_id(),
        &member,
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?;
    Ok(Json(ApiResponse::new(
        MemberInstrumentsResponse {
            member,
            instruments,
        },
        request_id,
    ))
    .into_response())
}

#[utoipa::path(
    get,
    path = "/api/v1/spread-analytics/seats/building",
    params(
        ("instrument" = String, Query),
        ("member" = String, Query),
        ("contract" = Option<String>, Query)
    ),
    security(("session_cookie" = [])),
    responses(
        (status = 200, body = SeatBuildingResponse),
        (status = 400, body = SpreadErrorBody),
        (status = 401, body = SpreadErrorBody),
        (status = 403, body = SpreadErrorBody)
    )
)]
pub async fn query_seat_building(
    State(state): State<Arc<SpreadAnalyticsState>>,
    headers: HeaderMap,
    Query(query): Query<SeatBuildingQuery>,
) -> Result<Response, SpreadApiError> {
    let request_id = Uuid::now_v7();
    let context = read_context(&state, &headers, request_id).await?;
    let instrument = query.instrument.trim().to_ascii_uppercase();
    if instrument.is_empty() || !instrument.chars().all(|c| c.is_ascii_uppercase()) {
        return Err(SpreadApiError::Validation("invalid_instrument", request_id));
    }
    let member = query.member.trim().to_string();
    let contract = query
        .contract
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_ascii_uppercase);

    let members = database::spread_analytics::seat_members(
        &state.auth.pool,
        context.workspace_id(),
        Some(instrument.as_str()),
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?;
    let multiplier = database::spread_analytics::instrument_price_multiplier(
        &state.auth.pool,
        context.workspace_id(),
        &instrument,
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?;

    // 合约列表按会员取全历史，与所选交易日无关——见 seat_member_contracts 的注释。
    // 没选会员时留空：合约选择器本来就要先有会员才有意义。
    let contracts = if member.is_empty() {
        Vec::new()
    } else {
        database::spread_analytics::seat_member_contracts(
            &state.auth.pool,
            context.workspace_id(),
            &member,
            &instrument,
        )
        .await
        .map_err(|_| SpreadApiError::Internal(request_id))?
    };

    // 没有点值就不算盈亏：宁可少一条曲线，也不要一条乘错倍数的曲线。
    let factor: Decimal = multiplier
        .as_deref()
        .and_then(|value| value.parse().ok())
        .unwrap_or(Decimal::ZERO);

    let mut days = Vec::new();
    if member.is_empty() {
        // 没选会员，下面两条路都没有意义。
    } else if contract.is_none() {
        days = variety_building_days(&state, &context, &instrument, &member, factor, request_id)
            .await?;
    } else {
        let raw = database::spread_analytics::load_building_days(
            &state.auth.pool,
            context.workspace_id(),
            &instrument,
            &member,
            contract.as_deref(),
        )
        .await
        .map_err(|_| SpreadApiError::Internal(request_id))?;
        // 映射口径与席位持仓表的成本列共用 daily_positions_from,只写一处。
        let positions = daily_positions_from(&raw);
        let costs = build_cost_series(&positions, factor);
        days = raw
            .into_iter()
            .zip(costs)
            .map(|(row, cost)| BuildingDayItem {
                trade_date: row.trade_date.to_string(),
                open_price: row.open_price,
                high_price: row.high_price,
                low_price: row.low_price,
                close_price: row.close_price,
                settlement_price: row.settlement_price,
                long_position: row.long_position,
                short_position: row.short_position,
                net_position: cost.net_position.map(|value| value.to_string()),
                cost: cost.cost.map(|value| value.round_dp(4).to_string()),
                daily_pnl: cost.daily_pnl.map(|value| value.round_dp(2).to_string()),
                cumulative_pnl: cost.cumulative_pnl.round_dp(2).to_string(),
                open_pnl: cost.open_pnl.map(|value| value.round_dp(2).to_string()),
                cost_unknown_reason: cost.cost_unknown_reason.map(str::to_string),
                legs: None,
                inferred: row.inferred,
            })
            .collect();
    }

    let is_variety_total = contract.is_none();
    // 口径跟着 load_variety_candles 用的同一个判定走，不在这里另写一遍。
    let price_series_kind = is_variety_total.then(|| {
        database::spread_analytics::VarietyCandleMode::for_instrument(&instrument)
            .as_str()
            .to_string()
    });

    Ok(Json(ApiResponse::new(
        SeatBuildingResponse {
            instrument,
            member,
            is_variety_total,
            contract,
            price_multiplier: multiplier,
            members,
            contracts,
            price_series_kind,
            days,
        },
        request_id,
    ))
    .into_response())
}

/// 品种汇总档的逐日序列：先把每个合约各自的成本序列算出来，再按交易日合并。
///
/// 为什么不走交易所的品种汇总榜：那一行只有一个总手数，推不出成本，也分不出净多的
/// 合约与净空的合约。原来正是走的那条路，连结算价都没取（取数 SQL 里行情被
/// `contract` 限死），于是品种汇总下成本线、当日盈亏、累计盈亏三张图全是空的。
async fn variety_building_days(
    state: &SpreadAnalyticsState,
    context: &auth::AuthContext,
    instrument: &str,
    member: &str,
    factor: Decimal,
    request_id: Uuid,
) -> Result<Vec<BuildingDayItem>, SpreadApiError> {
    let rows = database::spread_analytics::load_variety_building_days(
        &state.auth.pool,
        context.workspace_id(),
        instrument,
        member,
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?;

    // SQL 已按 (contract, trade_date) 排序，顺序扫一遍切段即可。
    let mut per_contract: Vec<Vec<DailyPosition>> = Vec::new();
    let mut inferred_dates: std::collections::HashSet<Date> = std::collections::HashSet::new();
    let mut current: Option<String> = None;
    for row in rows {
        if row.inferred {
            inferred_dates.insert(row.trade_date);
        }
        if current.as_deref() != Some(row.contract.as_str()) {
            current = Some(row.contract.clone());
            per_contract.push(Vec::new());
        }
        per_contract
            .last_mut()
            .expect("上面刚推过一段")
            .push(DailyPosition {
                trade_date: row.trade_date,
                // 汇总口径下没有「掉榜」这一档：某合约某天没有行就不会出现在这里。
                // 只上了一边榜（例如只进了多头前二十）沿用单合约页的口径按 0 计。
                net_position: Some(
                    row.long_position
                        .as_deref()
                        .map(parse_decimal)
                        .unwrap_or(Decimal::ZERO)
                        - row
                            .short_position
                            .as_deref()
                            .map(parse_decimal)
                            .unwrap_or(Decimal::ZERO),
                ),
                settlement: row.settlement_price.as_deref().and_then(|v| v.parse().ok()),
            });
    }

    // 合成行情：金银按持仓量加权，其余取当日主力合约（不复权）。**只画图**——
    // 下面 cost / daily_pnl / cumulative_pnl 全部仍由 build_variety_series 从各合约
    // 自己的结算价算出，没有一个数经过这里。他持的是具体合约，不是加权指数。
    let candles = database::spread_analytics::load_variety_candles(
        &state.auth.pool,
        context.workspace_id(),
        instrument,
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?;
    let candle_dates: Vec<Date> = candles.iter().map(|candle| candle.trade_date).collect();
    let candle_by_date: HashMap<Date, _> = candles
        .into_iter()
        .map(|candle| (candle.trade_date, candle))
        .collect();

    // 掉榜日补轴(2026-08-16 运营者拍板,高盛 2026-01-29 实例):席位行驱动的
    // 日期轴在「全部合约同日掉榜」时整天消失,K 线与三张折线一起断。以合成
    // 行情的完整交易日历为外轴,把席位序列首尾之间缺失的交易日补回来:
    // 持仓留 None(前端按掉榜口径画 0 并标注)、当日盈亏留 None、累计盈亏
    // 沿用前值(与「不可知的天按 0 计入、累计线不断开」同一条既有口径)、
    // legs/成本一概留空——**这些补行绝不进成本引擎**(0 进成本链的假盈亏
    // 事故见 building_days_sql 内注释)。
    let series = build_variety_series(&per_contract, factor);
    let series_by_date: HashMap<Date, usize> = series
        .iter()
        .enumerate()
        .map(|(index, day)| (day.trade_date, index))
        .collect();
    let (first, last) = match (series.first(), series.last()) {
        (Some(first), Some(last)) => (first.trade_date, last.trade_date),
        _ => return Ok(Vec::new()),
    };
    let mut merged: Vec<(Date, Option<usize>)> = Vec::new();
    for date in candle_dates {
        if date < first || date > last {
            continue;
        }
        merged.push((date, series_by_date.get(&date).copied()));
    }
    // 行情缺席位有的日子(理论上不该有,但两表来源不同)不能反过来丢席位行。
    let merged_dates: BTreeSet<Date> = merged.iter().map(|(date, _)| *date).collect();
    for (index, day) in series.iter().enumerate() {
        if !merged_dates.contains(&day.trade_date) {
            merged.push((day.trade_date, Some(index)));
        }
    }
    merged.sort_by_key(|(date, _)| *date);

    let mut last_cumulative = String::from("0");
    Ok(merged
        .into_iter()
        .map(|(date, series_index)| {
            let candle = candle_by_date.get(&date);
            let Some(index) = series_index else {
                // 补回来的掉榜日:只有行情,没有任何席位与盈亏数字。
                return BuildingDayItem {
                    trade_date: date.to_string(),
                    open_price: candle.map(|c| c.open_price.clone()),
                    high_price: candle.map(|c| c.high_price.clone()),
                    low_price: candle.map(|c| c.low_price.clone()),
                    close_price: candle.map(|c| c.close_price.clone()),
                    settlement_price: None,
                    long_position: None,
                    short_position: None,
                    net_position: None,
                    cost: None,
                    daily_pnl: None,
                    cumulative_pnl: last_cumulative.clone(),
                    open_pnl: None,
                    cost_unknown_reason: Some("seat_off_the_board".to_string()),
                    legs: None,
                    inferred: false,
                };
            };
            let day = &series[index];
            last_cumulative = day.cumulative_pnl.round_dp(2).to_string();
            BuildingDayItem {
                trade_date: day.trade_date.to_string(),
                open_price: candle.map(|c| c.open_price.clone()),
                high_price: candle.map(|c| c.high_price.clone()),
                low_price: candle.map(|c| c.low_price.clone()),
                close_price: candle.map(|c| c.close_price.clone()),
                // 结算价留空：汇总档的结算价没有单一取值，成本引擎用的是各合约自己的那个。
                settlement_price: None,
                // 汇总档不给多头榜/空头榜的原始手数：`legs` 里的多空是按**合约净方向**
                // 分的组，与那两张榜不是一回事，共用字段名只会让人读错。
                long_position: None,
                short_position: None,
                net_position: Some(day.net_position.to_string()),
                // 多空混持时没有一个有意义的「净持仓成本」——净多两千手与净空一千手
                // 不是同一笔仓位的两部分。两腿各自的均价在 `legs` 里。
                cost: None,
                daily_pnl: day.daily_pnl.map(|value| value.round_dp(2).to_string()),
                cumulative_pnl: day.cumulative_pnl.round_dp(2).to_string(),
                open_pnl: None,
                cost_unknown_reason: None,
                legs: Some(VarietyLegs {
                    long_lots: day.long_lots.to_string(),
                    long_cost: day.long_cost.map(|value| value.round_dp(4).to_string()),
                    long_cost_lots: day.long_cost_lots.to_string(),
                    short_lots: day.short_lots.to_string(),
                    short_cost: day.short_cost.map(|value| value.round_dp(4).to_string()),
                    short_cost_lots: day.short_cost_lots.to_string(),
                }),
                inferred: inferred_dates.contains(&date),
            }
        })
        .collect())
}

// ---------------------------------------------------------------------------
// 席位净持仓：几家席位合起来看
// ---------------------------------------------------------------------------
//
// 与建仓过程那条路的区别只有一处：一次看好几家，把它们的持仓加到一起。**不算成本、
// 不算盈亏**——五家机构的仓不是同一笔仓，给它们算一个「平均成本」会得出一个不对应
// 任何真实仓位的数字。

/// 一次最多合并多少家席位。
///
/// 十家是运营者定的。这个上限不只是为了界面好看：每多一家就多一次变体展开，而合起来
/// 看二十家的意义本来也不大——那已经接近「全市场」，该看的是另一张图。
const MAX_NET_POSITION_MEMBERS: usize = 10;

#[derive(Debug, Deserialize, ToSchema)]
pub struct SeatNetPositionQuery {
    pub instrument: String,
    /// 逗号分隔的会员名。会员名里不会有逗号（归一后是「中信期货」这种写法）。
    pub members: Option<String>,
    pub contract: Option<String>,
    /// 看到哪一天为止（含当天）。不传＝看到最新。
    ///
    /// 席位页顶上写着「选几个会员和一个交易日，**两个子页共用这组选择**」，
    /// 而这一路此前**根本没有这个字段**——会员共用了，交易日没有，摘要永远报
    /// 序列最后一天。前端的 watch 一直在日期变化时重新请求，只是请求里没带日期，
    /// 于是每次都取回同一份。运营者 2026-08-20 选了 8.19 仍看到 8.20，当场发现。
    pub trade_date: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct NetPositionDayItem {
    pub trade_date: String,
    pub open_price: Option<String>,
    pub high_price: Option<String>,
    pub low_price: Option<String>,
    pub close_price: Option<String>,
    /// 所选席位当天的合计净持仓。**只含当天在榜的那几家**，见 `missing_members`。
    pub net_position: String,
    /// 当天净多的那些「席位×合约」，手数相加。分腿口径同建仓过程的合约汇总。
    pub long_lots: String,
    pub short_lots: String,
    pub counted_members: Vec<String>,
    /// 当天掉出前二十的席位：持仓**未知**，没有计进上面的合计。
    /// 界面必须把这件事说出来——按零计会画出一根假的大幅减仓。
    pub missing_members: Vec<String>,
    /// 当天按**回榜反推值**计入合计的席位:他们实际未上榜,数字是倒推的。
    pub inferred_members: Vec<String>,
    /// 交易所当天**没有公布**这个合约(或品种)的持仓排名(DEC-130):大商所只对持仓量
    /// ≥ 2 万手的合约发排名,合约临近到期跌破 2 万手后停发。不是席位掉榜,是整张榜不存在;
    /// 界面要分开说,净持仓留空不画 0。
    pub unpublished: bool,
    /// 当日盈亏 =(今结算 − 昨结算)× 昨净持仓 × 点值,**逐「席位×合约」各算各的
    /// 再相加**(与建仓过程同一套 `build_variety_series`,不另起一套口径)。
    /// 掉榜或无结算价的那天为空:那天赚了多少不知道,不是零。
    pub daily_pnl: Option<String>,
    /// 自序列开头至今的当日盈亏累计。不可知的天按 0 计入,累计线不断开。
    pub cumulative_pnl: String,
    /// 净多那几条腿的加权成本(推算),覆盖手数见 `long_cost_lots`。
    pub long_cost: Option<String>,
    pub long_cost_lots: String,
    pub short_cost: Option<String>,
    pub short_cost_lots: String,
}

/// 最新一天里**某一家**的多空手数与均价。
///
/// 合计那一行说不出「这几家里谁在多、谁在空、各自成本多少」——五家合起来净空
/// 一万四千手，可能是五家都在空，也可能是一家重仓空、四家轻仓多。摘要下面那排
/// 就是拆给人看的（2026-08-19 运营者要求）。
///
/// **与合计同源**：按 member 分组各跑一遍 `build_variety_series`，算法与合计
/// 一字不差。合计的均价本就是各家加权还原，所以这排数加起来必然对得上合计，
/// 不会出现「分项与总数打架」。
#[derive(Debug, Serialize, ToSchema)]
pub struct MemberLegItem {
    pub member: String,
    pub long_lots: String,
    pub long_cost: Option<String>,
    pub long_cost_lots: String,
    pub short_lots: String,
    pub short_cost: Option<String>,
    pub short_cost_lots: String,
    /// 这家当天不在榜：持仓**未知**，不是零，也没计进合计。
    pub missing: bool,
    /// 这家当天的持仓含回榜反推成分：实际未上榜，数字由回榜日增减倒推。
    pub inferred: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SeatNetPositionResponse {
    pub instrument: String,
    pub contract: Option<String>,
    pub is_variety_total: bool,
    /// 去重后的所选席位，回显给界面对齐。
    pub members: Vec<String>,
    /// 该品种上有过持仓的全部会员，供选择器使用。
    pub all_members: Vec<String>,
    /// 所选席位在该品种上持有过的合约并集，新月份在前。
    pub contracts: Vec<String>,
    /// 汇总档 K 线的口径；选定单合约时为 `None`（那是真实行情）。
    pub price_series_kind: Option<String>,
    /// 合约点值。盈亏由它乘出来，界面要把它写在明面上——看的人有权知道那条
    /// 曲线是按什么倍数算的。库里没有配置时为 `None`，此时盈亏整条不算。
    pub price_multiplier: Option<String>,
    pub days: Vec<NetPositionDayItem>,
    /// 最新一天逐家的多空手数与均价，摘要那排用。日期就是 `days` 最后一天，
    /// 一并回出来免得两边各自判断「哪天算最新」。没有数据时为空。
    pub latest_trade_date: Option<String>,
    pub latest_members: Vec<MemberLegItem>,
    /// 逐家×逐日的多空手数与成本(DEC-132,运营者 2026-08-24:小窗里悬停到哪天就要看
    /// 哪天各家的多空单与成本推算)。`legs` 与 `days` **按下标对齐**;那天这家掉榜或
    /// 交易所未公布时为 null。字段名故意短(l/lc/s/sc):十家×几千天,长名字白白翻倍体积。
    pub member_series: Vec<MemberSeriesItem>,
}

/// 某席位某天的两条腿(紧凑形)。l=净多手数,lc=多腿成本,s=净空手数,sc=空腿成本。
#[derive(Debug, Serialize, ToSchema)]
pub struct MemberDayLegItem {
    pub l: String,
    pub lc: Option<String>,
    pub s: String,
    pub sc: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MemberSeriesItem {
    pub member: String,
    pub legs: Vec<Option<MemberDayLegItem>>,
}

#[utoipa::path(
    get,
    path = "/api/v1/spread-analytics/seats/net-position",
    params(
        ("instrument" = String, Query),
        ("members" = Option<String>, Query),
        ("contract" = Option<String>, Query)
    ),
    security(("session_cookie" = [])),
    responses(
        (status = 200, body = SeatNetPositionResponse),
        (status = 400, body = SpreadErrorBody),
        (status = 401, body = SpreadErrorBody),
        (status = 403, body = SpreadErrorBody)
    )
)]
pub async fn query_seat_net_position(
    State(state): State<Arc<SpreadAnalyticsState>>,
    headers: HeaderMap,
    Query(query): Query<SeatNetPositionQuery>,
) -> Result<Response, SpreadApiError> {
    let request_id = Uuid::now_v7();
    let context = read_context(&state, &headers, request_id).await?;
    let instrument = query.instrument.trim().to_ascii_uppercase();
    if instrument.is_empty() || !instrument.chars().all(|c| c.is_ascii_uppercase()) {
        return Err(SpreadApiError::Validation("invalid_instrument", request_id));
    }
    let members = parse_member_list(query.members.as_deref(), request_id)?;
    // 解析不了就报错，不要默默当成「没选」——那会退回显示最新，正是这次要修的毛病：
    // 用户明明选了一天，页面却给另一天，而且什么都不说。
    let as_of: Option<Date> = match query.trade_date.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(raw) => Some(parse_trade_date(raw, request_id)?),
    };
    let contract = query
        .contract
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_ascii_uppercase);

    // **数据没变就一直用这份**(DEC-148,设计同 report_cache/DEC-078)。
    // 版本锚 = 本工作区席位数据最新交易日的 report_data_version:采集落库(新一天
    // 或同日重采)版本即变,所有键下一次访问自动重算;贵的是它保护的成本推算。
    let cache_key = format!(
        "{instrument}|{}|{}|{}",
        members.join(","),
        contract.as_deref().unwrap_or(""),
        as_of.map(|d| d.to_string()).unwrap_or_default()
    );
    let version = match database::spread_analytics::seat_trade_dates(
        &state.auth.pool,
        context.workspace_id(),
        None,
        1,
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?
    .into_iter()
    .next()
    {
        Some(anchor) => database::spread_analytics::report_data_version(
            &state.auth.pool,
            context.workspace_id(),
            anchor,
        )
        .await
        .map_err(|_| SpreadApiError::Internal(request_id))?,
        None => None,
    };
    let started = Instant::now();
    if version.is_some()
        && let Some((cached_version, _, value)) = state
            .net_position_cache
            .read()
            .await
            .get(&(context.workspace_id(), cache_key.clone()))
        && *cached_version == version
    {
        // **命中也记一行**:没有它,「缓存到底生没生效」只能靠翻慢查询日志反推 ——
        // 2026-09-09 运营者问「之前改的没生效吗」,我就是这么反推的,花了半小时。
        tracing::debug!(
            key = %cache_key,
            elapsed_ms = %started.elapsed().as_millis(),
            "net-position cache hit"
        );
        return Ok(Json(ApiResponse::new(value.clone(), request_id)).into_response());
    }
    tracing::info!(key = %cache_key, version = ?version, "net-position cache miss; computing");

    let all_members =
        cached_seat_members(&state, context.workspace_id(), instrument.as_str(), version)
            .await
            .map_err(|_| SpreadApiError::Internal(request_id))?;

    // 合约选项取所选席位的并集：有的合约只有其中一家持有过，只列交集会让它消失。
    let mut contracts: Vec<String> = Vec::new();
    for member in &members {
        let owned = cached_seat_member_contracts(
            &state,
            context.workspace_id(),
            member,
            &instrument,
            version,
        )
        .await
        .map_err(|_| SpreadApiError::Internal(request_id))?;
        for code in owned {
            if !contracts.contains(&code) {
                contracts.push(code);
            }
        }
    }
    // 新月份在前，与建仓过程的合约选择器一致。
    contracts.sort_by(|a, b| b.cmp(a));

    // 点值在 members 为空时也要回：界面顶部那句「合约汇总 · 点值 1000」不该因为
    // 一时没勾席位就消失。
    let price_multiplier = database::spread_analytics::instrument_price_multiplier(
        &state.auth.pool,
        context.workspace_id(),
        &instrument,
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?;

    let mut days = Vec::new();
    let mut latest_trade_date: Option<String> = None;
    let mut member_series: Vec<MemberSeriesItem> = Vec::new();
    let mut latest_members: Vec<MemberLegItem> = Vec::new();
    if !members.is_empty() {
        let rows = database::spread_analytics::load_seat_net_positions(
            &state.auth.pool,
            context.workspace_id(),
            &instrument,
            &members,
            contract.as_deref(),
        )
        .await
        .map_err(|_| SpreadApiError::Internal(request_id))?;

        // 行情：汇总档用合成价（金银加权、其余主连），选定单合约时用那个合约的真实行情。
        let candles = match contract.as_deref() {
            Some(code) => {
                database::spread_analytics::load_contract_candles(
                    &state.auth.pool,
                    context.workspace_id(),
                    &instrument,
                    code,
                )
                .await
            }
            None => {
                database::spread_analytics::load_variety_candles(
                    &state.auth.pool,
                    context.workspace_id(),
                    &instrument,
                )
                .await
            }
        }
        .map_err(|_| SpreadApiError::Internal(request_id))?;
        // 行情的完整交易日历 —— 净持仓序列的**外轴**。席位行驱动的轴在连续掉榜时
        // 整段消失,category 轴会把那些天静默跳过,K 线跟着一起没(高盛/乾坤期货在
        // 黄金上 2026-03-26~04-24 连续掉榜 21 个交易日,运营者两次发现)。
        let calendar: Vec<Date> = candles.iter().map(|candle| candle.trade_date).collect();
        let candle_by_date: HashMap<Date, _> = candles
            .into_iter()
            .map(|candle| (candle.trade_date, candle))
            .collect();

        let mut inferred_by_date: HashMap<Date, std::collections::BTreeSet<String>> =
            HashMap::new();
        for row in &rows {
            if row.inferred {
                inferred_by_date
                    .entry(row.trade_date)
                    .or_default()
                    .insert(row.member_key.clone());
            }
        }
        // 盈亏与成本:**每个「席位 × 合约」各自走一遍成本引擎再按日归并**。
        //
        // 分组维度是这里唯一与建仓过程不同的地方(那边是「合约」),算法本身
        // 一行不改地复用 `build_variety_series`——掉榜那天不贡献手数、成本不可知
        // 的合约照样计手数但不进均价、累计线不因不可知而断开,这些口径都已经在
        // 那套逻辑里验证过。另起一套只会让两个页面的盈亏迟早对不上。
        // 没有点值就不算盈亏:宁可少一条曲线,也不要一条乘错倍数的曲线
        // (与建仓过程同一条纪律)。
        let pnl_factor: Decimal = price_multiplier
            .as_deref()
            .and_then(|value| value.parse().ok())
            .unwrap_or(Decimal::ZERO);

        let mut by_seat_contract: BTreeMap<(String, String), Vec<DailyPosition>> = BTreeMap::new();
        for observation in &rows {
            let long = parse_decimal(&observation.long_position);
            let short = parse_decimal(&observation.short_position);
            by_seat_contract
                .entry((observation.member_key.clone(), observation.contract.clone()))
                .or_default()
                .push(DailyPosition {
                    trade_date: observation.trade_date,
                    net_position: Some(long - short),
                    settlement: observation.settlement.as_deref().map(parse_decimal),
                });
        }
        let per_series: Vec<Vec<DailyPosition>> = by_seat_contract.values().cloned().collect();
        let pnl_by_date: HashMap<Date, domain::seat_cost::VarietyDay> =
            build_variety_series(&per_series, pnl_factor)
                .into_iter()
                .map(|day| (day.trade_date, day))
                .collect();

        // 逐家再算一遍，供摘要下面那排「各家各自多少手、成本多少」。
        //
        // 分组维度换成「席位」，喂进去的还是同一批 (席位×合约) 序列、同一个
        // `build_variety_series`——合计与分项必须同源，各写一套迟早对不上。
        let mut per_member: BTreeMap<String, Vec<Vec<DailyPosition>>> = BTreeMap::new();
        for ((member, _contract), series) in by_seat_contract {
            per_member.entry(member).or_default().push(series);
        }
        let member_days: BTreeMap<String, HashMap<Date, domain::seat_cost::VarietyDay>> =
            per_member
                .into_iter()
                .map(|(member, series)| {
                    let by_date = build_variety_series(&series, pnl_factor)
                        .into_iter()
                        .map(|day| (day.trade_date, day))
                        .collect();
                    (member, by_date)
                })
                .collect();

        let observations: Vec<SeatContractDay> = rows
            .into_iter()
            .map(|row| SeatContractDay {
                member: row.member_key,
                trade_date: row.trade_date,
                long: parse_decimal(&row.long_position),
                short: parse_decimal(&row.short_position),
            })
            .collect();

        let series = build_net_position_series(&observations, &members, &calendar);
        // 交易所未公布排名的日子 + 席位序列尾巴之后仍有行情的交易日(DEC-130):
        // 大商所只对持仓量 ≥2 万手的合约发排名,LH2607 6/24 起停发,K 线与持仓在页面上
        // 整个消失,运营者以为席位全掉榜了。补尾巴、标「未公布」,界面分开说。
        let published: BTreeSet<Date> = database::spread_analytics::seat_published_dates(
            &state.auth.pool,
            context.workspace_id(),
            &instrument,
            contract.as_deref(),
        )
        .await
        .map_err(|_| SpreadApiError::Internal(request_id))?
        .into_iter()
        .collect();
        let series = mark_unpublished_and_extend_tail(series, &members, &calendar, &published);
        // 「最新一天」在这里定一次就够：`days` 出去之后 trade_date 已经是字符串，
        // 让前端再判一次哪天算最新，两边就有了各自的口径。
        // 所选交易日对应的那一天:摘要那行与各家分腿看它,**序列本身一天不动**。
        // 运营者要的是「一边看某天的各家明细、一边保留完整的图」——K 线、净持仓
        // 曲线、累计盈亏都是上下文。第一版把序列整条截掉,被他当场否掉。
        let latest_date = as_of_day(&series, as_of);
        if let Some(date) = latest_date {
            latest_trade_date = Some(date.to_string());
            latest_members = members
                .iter()
                .map(|member| {
                    let day = member_days.get(member).and_then(|days| days.get(&date));
                    MemberLegItem {
                        member: member.clone(),
                        // 掉榜那天这家一行都没有：手数留 0 而由 `missing` 说明
                        // 「未知」——界面据此写「当日掉榜」，不是写「0 手」。
                        long_lots: day
                            .map(|d| d.long_lots.to_string())
                            .unwrap_or_else(|| "0".to_string()),
                        long_cost: day
                            .and_then(|d| d.long_cost)
                            .map(|v| v.round_dp(2).to_string()),
                        long_cost_lots: day
                            .map(|d| d.long_cost_lots.to_string())
                            .unwrap_or_else(|| "0".to_string()),
                        short_lots: day
                            .map(|d| d.short_lots.to_string())
                            .unwrap_or_else(|| "0".to_string()),
                        short_cost: day
                            .and_then(|d| d.short_cost)
                            .map(|v| v.round_dp(2).to_string()),
                        short_cost_lots: day
                            .map(|d| d.short_cost_lots.to_string())
                            .unwrap_or_else(|| "0".to_string()),
                        missing: day.is_none(),
                        inferred: inferred_by_date
                            .get(&date)
                            .is_some_and(|set| set.contains(member)),
                    }
                })
                .collect();
        }

        // 补回来的掉榜日在盈亏引擎里没有对应行(引擎照三态口径把掉榜当未知,不该改)。
        // 但 `cumulative_pnl` 原先在拿不到 pnl 时兜底成 "0" —— 补轴之后那会让累计
        // 曲线在掉榜段**直接砸到零**,画出一根不存在的巨亏,比原来的缺口更糟。
        // 按 DEC-061 的既有口径:**累计沿用前值**,当日盈亏留空。
        // 逐家×逐日(DEC-132):与 days 同序。member_days 只在这家有行的日子有值,
        // 掉榜/未公布自然是 None,前端据此写「掉榜,持仓未知」。
        let day_dates: Vec<Date> = series.iter().map(|day| day.trade_date).collect();
        member_series = members
            .iter()
            .map(|member| {
                let by_date = member_days.get(member);
                MemberSeriesItem {
                    member: member.clone(),
                    legs: day_dates
                        .iter()
                        .map(|date| {
                            by_date
                                .and_then(|days| days.get(date))
                                .map(|v| MemberDayLegItem {
                                    l: v.long_lots.to_string(),
                                    lc: v.long_cost.map(|x| x.round_dp(2).to_string()),
                                    s: v.short_lots.to_string(),
                                    sc: v.short_cost.map(|x| x.round_dp(2).to_string()),
                                })
                        })
                        .collect(),
                }
            })
            .collect();

        let mut carried_cumulative = "0".to_string();
        days = series
            .into_iter()
            .map(|day| {
                let candle = candle_by_date.get(&day.trade_date);
                let pnl = pnl_by_date.get(&day.trade_date);
                NetPositionDayItem {
                    trade_date: day.trade_date.to_string(),
                    open_price: candle.map(|c| c.open_price.clone()),
                    high_price: candle.map(|c| c.high_price.clone()),
                    low_price: candle.map(|c| c.low_price.clone()),
                    close_price: candle.map(|c| c.close_price.clone()),
                    net_position: day.net_position.to_string(),
                    long_lots: day.long_lots.to_string(),
                    short_lots: day.short_lots.to_string(),
                    counted_members: day.counted_members,
                    missing_members: day.missing_members,
                    unpublished: day.unpublished,
                    inferred_members: inferred_by_date
                        .get(&day.trade_date)
                        .map(|set| set.iter().cloned().collect())
                        .unwrap_or_default(),
                    daily_pnl: pnl
                        .and_then(|p| p.daily_pnl)
                        .map(|v| v.round_dp(2).to_string()),
                    cumulative_pnl: {
                        if let Some(p) = pnl {
                            carried_cumulative = p.cumulative_pnl.round_dp(2).to_string();
                        }
                        carried_cumulative.clone()
                    },
                    long_cost: pnl
                        .and_then(|p| p.long_cost)
                        .map(|v| v.round_dp(2).to_string()),
                    long_cost_lots: pnl
                        .map(|p| p.long_cost_lots.to_string())
                        .unwrap_or_else(|| "0".to_string()),
                    short_cost: pnl
                        .and_then(|p| p.short_cost)
                        .map(|v| v.round_dp(2).to_string()),
                    short_cost_lots: pnl
                        .map(|p| p.short_cost_lots.to_string())
                        .unwrap_or_else(|| "0".to_string()),
                }
            })
            .collect();
    }

    let is_variety_total = contract.is_none();
    let price_series_kind = is_variety_total.then(|| {
        database::spread_analytics::VarietyCandleMode::for_instrument(&instrument)
            .as_str()
            .to_string()
    });

    let response = SeatNetPositionResponse {
        instrument,
        contract,
        is_variety_total,
        members,
        all_members,
        contracts,
        price_series_kind,
        price_multiplier,
        days,
        latest_trade_date,
        latest_members,
        member_series,
    };
    // 写缓存(DEC-148):存序列化后的 Value,免去给整棵响应类型树加 Clone
    // (与 report_cache 同一取舍)。序列化失败不该拖垮请求——直接原样返回。
    match serde_json::to_value(&response) {
        Ok(value) => {
            {
                let mut cache = state.net_position_cache.write().await;
                insert_bounded_timed_cache(
                    &mut cache,
                    (context.workspace_id(), cache_key.clone()),
                    version,
                    value.clone(),
                    NET_POSITION_CACHE_MAX_ENTRIES,
                );
            }
            tracing::info!(
                key = %cache_key,
                elapsed_ms = %started.elapsed().as_millis(),
                "net-position computed and cached"
            );
            Ok(Json(ApiResponse::new(value, request_id)).into_response())
        }
        Err(_) => Ok(Json(ApiResponse::new(response, request_id)).into_response()),
    }
}

/// 盈亏商品(DEC-157,运营者 2026-08-30):区间逐日盯市盈亏的两种切片。
///
/// - 传 `member` 不传 `instrument`:该席位在**每个品种**上的区间盈亏;
/// - 传 `instrument`:该品种**所有上过榜席位**的区间盈亏。
///
/// 口径 = 净持仓页的 `daily_pnl` 一字不差(同一个 `build_cost_series`),只多一条
/// 运营者拍板的规则:**掉榜日沿用上次持仓继续盯市**(净持仓页按「未知」处理,这里
/// 按他 2026-08-30 的拍板填前值,`filled_days` 如实报有多少天是这么推算的)。
#[derive(Debug, Deserialize, IntoParams)]
pub struct SeatPnlQuery {
    pub member: Option<String>,
    pub instrument: Option<String>,
    /// 区间首日(含)。
    pub start_date: String,
    /// 区间末日(含)。
    pub end_date: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PnlBreakdownItem {
    /// member 模式下是品种代码,instrument 模式下是席位名。
    pub key: String,
    /// 区间盈亏(元,四舍五入到个位)。区间内一天数据都没有时不出现在列表里。
    pub pnl: String,
    /// 区间内真实上榜、盈亏按官方持仓算出的交易日数。
    pub known_days: i64,
    /// 区间内按「沿用上次持仓」推算的交易日数。界面要把它写在明面上。
    pub filled_days: i64,
    /// 品种没有配置点值:盈亏算不了(如实列出而不是悄悄消失)。
    pub no_multiplier: bool,
    /// 区间日均绝对净持仓(手)。`每手收益 = 盈亏 / 它`,把仓位规模归一掉。
    pub avg_lots: String,
    /// **每手收益**(元/手):归一到同样手数之后谁赚得多 —— 运营者 2026-09-03 提的口径,
    /// 比总盈亏更贴平台用法(平台跟的是方向,仓位自己定)。日均仓位为 0 时给空串。
    pub per_lot: String,
    /// **择时收益** = 盈亏 − 方向暴露,方向暴露 = 该席位自身平均净持仓恒定持有能赚到的钱。
    /// 单边行情里「谁赚得多」测的是仓位与方向,不是本事;扣掉它才看得见择时。
    pub alpha: String,
    /// 方向暴露(= 盈亏 − 择时收益),摆出来才看得出总盈亏是靠什么来的。
    pub beta: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SeatPnlResponse {
    /// "member" 或 "instrument"。
    pub mode: String,
    pub member: Option<String>,
    pub instrument: Option<String>,
    pub start_date: String,
    pub end_date: String,
    /// 按盈亏从大到小。
    pub items: Vec<PnlBreakdownItem>,
    /// 库里有席位数据的全部品种,品种下拉用。
    pub all_instruments: Vec<String>,
}

/// 一家席位在一个品种上的区间盯市盈亏。
///
/// 输入是该席位的榜上行(按合约分组)与该品种全部合约的结算价矩阵。逐合约:
/// 以**结算价日历**为轴,从该席位首次上榜那天起,榜上有行用官方持仓,没有就沿用
/// 前值(运营者拍板;`build_cost_series` 自身把缺失当未知,所以填充在这里做,
/// 净持仓页的口径不受影响)。然后整段喂进 `build_cost_series`,取区间内
/// `daily_pnl` 求和 —— 序列从首日喂而不是从区间头,成本与前日结算才接得上。
fn interval_mtm_pnl(
    rows: &[&database::spread_analytics::SeatNetPositionRow],
    settlements: &BTreeMap<String, BTreeMap<Date, Decimal>>,
    factor: Decimal,
    start: Date,
    end: Date,
) -> Option<PnlParts> {
    let mut by_contract: BTreeMap<&str, BTreeMap<Date, Decimal>> = BTreeMap::new();
    for row in rows {
        let net = parse_decimal(&row.long_position) - parse_decimal(&row.short_position);
        by_contract
            .entry(row.contract.as_str())
            .or_default()
            .insert(row.trade_date, net);
    }
    let mut total = Decimal::ZERO;
    let mut known: BTreeSet<Date> = BTreeSet::new();
    let mut filled: BTreeSet<Date> = BTreeSet::new();
    let mut any = false;
    // 每手收益与择时收益的分量。**必须与 total 走同一批点** —— 少一格多一格,
    // 页面上「总盈亏 = 择时 + 方向暴露」就对不上,那种自相矛盾比不显示更坏。
    let mut sum_dpx = Decimal::ZERO;
    let mut sum_prev_net = Decimal::ZERO;
    let mut sum_abs_net = Decimal::ZERO;
    let mut n_points: i64 = 0;
    for (contract, on_board) in &by_contract {
        let Some(px) = settlements.get(*contract) else {
            continue;
        };
        let Some(first) = on_board.keys().next().copied() else {
            continue;
        };
        let mut points: Vec<DailyPosition> = Vec::new();
        let mut last_net: Option<Decimal> = None;
        for (date, settle) in px.range(first..=end) {
            let net = match on_board.get(date) {
                Some(value) => {
                    last_net = Some(*value);
                    if *date >= start {
                        known.insert(*date);
                    }
                    *value
                }
                None => {
                    let Some(carried) = last_net else { continue };
                    // 已经归零的仓位不再当「沿用」——零盯到天荒地老只会
                    // 把 filled_days 撑大,盈亏一分不差。
                    if carried != Decimal::ZERO && *date >= start {
                        filled.insert(*date);
                    }
                    carried
                }
            };
            points.push(DailyPosition {
                trade_date: *date,
                net_position: Some(net),
                settlement: Some(*settle),
            });
        }
        for (i, point) in build_cost_series(&points, factor).iter().enumerate() {
            if point.trade_date >= start
                && point.trade_date <= end
                && let Some(pnl) = point.daily_pnl
            {
                total += pnl;
                any = true;
                // daily_pnl =(今结算 − 昨结算)× 昨净持仓 × 点值。把这三个分量在
                // **同一格**上攒起来:dpx 用来算方向暴露,|昨净持仓| 用来算每手。
                if i > 0
                    && let (Some(prev_net), Some(prev_px), Some(px)) = (
                        points[i - 1].net_position,
                        points[i - 1].settlement,
                        points[i].settlement,
                    )
                {
                    sum_dpx += (px - prev_px) * factor;
                    sum_prev_net += prev_net;
                    sum_abs_net += prev_net.abs();
                    n_points += 1;
                }
            }
        }
    }
    if !any {
        return None;
    }
    let (alpha, beta, avg_lots) = if n_points > 0 {
        let n = Decimal::from(n_points);
        let mean_net = sum_prev_net / n;
        let beta = mean_net * sum_dpx; // 恒定持有自身均值仓位能赚到的钱
        (total - beta, beta, sum_abs_net / n)
    } else {
        (Decimal::ZERO, Decimal::ZERO, Decimal::ZERO)
    };
    Some(PnlParts {
        pnl: total,
        known_days: known.len() as i64,
        filled_days: filled.len() as i64,
        alpha,
        beta,
        avg_lots,
    })
}

/// `interval_mtm_pnl` 的返回值。四个数**同源同批点**,所以
/// `pnl = alpha + beta` 恒成立,页面并排摆不会自相矛盾。
struct PnlParts {
    pnl: Decimal,
    known_days: i64,
    filled_days: i64,
    alpha: Decimal,
    beta: Decimal,
    avg_lots: Decimal,
}

impl PnlParts {
    /// 每手收益(元/手)。日均仓位为 0 时不给数 —— 除以 0 造出来的大数比空着更坏。
    fn per_lot(&self) -> String {
        if self.avg_lots > Decimal::ZERO {
            (self.pnl / self.avg_lots).round_dp(0).to_string()
        } else {
            String::new()
        }
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/spread-analytics/seats/pnl-breakdown",
    params(SeatPnlQuery),
    security(("session_cookie" = [])),
    responses(
        (status = 200, body = SeatPnlResponse),
        (status = 400, body = SpreadErrorBody),
        (status = 401, body = SpreadErrorBody),
        (status = 403, body = SpreadErrorBody)
    )
)]
pub async fn query_seat_pnl_breakdown(
    State(state): State<Arc<SpreadAnalyticsState>>,
    headers: HeaderMap,
    Query(query): Query<SeatPnlQuery>,
) -> Result<Response, SpreadApiError> {
    let request_id = Uuid::now_v7();
    let context = read_context(&state, &headers, request_id).await?;
    let start = parse_trade_date(query.start_date.trim(), request_id)?;
    let end = parse_trade_date(query.end_date.trim(), request_id)?;
    if start > end {
        return Err(SpreadApiError::Validation("invalid_date_range", request_id));
    }
    let instrument = query
        .instrument
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_ascii_uppercase);
    if let Some(code) = instrument.as_deref()
        && !code.chars().all(|c| c.is_ascii_uppercase())
    {
        return Err(SpreadApiError::Validation("invalid_instrument", request_id));
    }
    let member = query
        .member
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    if instrument.is_none() && member.is_none() {
        return Err(SpreadApiError::Validation("missing_selector", request_id));
    }

    // 缓存(DEC-148 同款):版本锚 = 席位数据最新交易日的数据版本。
    let cache_key = format!(
        "pnl|{}|{}|{start}|{end}",
        member.as_deref().unwrap_or(""),
        instrument.as_deref().unwrap_or("")
    );
    let version = match database::spread_analytics::seat_trade_dates(
        &state.auth.pool,
        context.workspace_id(),
        None,
        1,
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?
    .into_iter()
    .next()
    {
        Some(anchor) => database::spread_analytics::report_data_version(
            &state.auth.pool,
            context.workspace_id(),
            anchor,
        )
        .await
        .map_err(|_| SpreadApiError::Internal(request_id))?,
        None => None,
    };
    if version.is_some()
        && let Some((cached_version, _, value)) = state
            .net_position_cache
            .read()
            .await
            .get(&(context.workspace_id(), cache_key.clone()))
        && *cached_version == version
    {
        return Ok(Json(ApiResponse::new(value.clone(), request_id)).into_response());
    }

    let all_instruments =
        database::spread_analytics::list_seat_instruments(&state.auth.pool, context.workspace_id())
            .await
            .map_err(|_| SpreadApiError::Internal(request_id))?;

    let mut items: Vec<PnlBreakdownItem> = Vec::new();
    let mode;
    if let Some(code) = instrument.as_deref() {
        // 品种模式:该品种所有上过榜的席位,一次取数、内存分组 —— 逐家发查询
        // 是上百次往返。
        mode = "instrument";
        let members = database::spread_analytics::seat_members(
            &state.auth.pool,
            context.workspace_id(),
            Some(code),
        )
        .await
        .map_err(|_| SpreadApiError::Internal(request_id))?;
        let factor = load_pnl_factor(&state, &context, code, request_id).await?;
        let settlements = load_settlement_matrix(&state, &context, code, request_id).await?;
        let rows = database::spread_analytics::load_seat_net_positions(
            &state.auth.pool,
            context.workspace_id(),
            code,
            &members,
            None,
        )
        .await
        .map_err(|_| SpreadApiError::Internal(request_id))?;
        let mut by_member: BTreeMap<&str, Vec<&database::spread_analytics::SeatNetPositionRow>> =
            BTreeMap::new();
        for row in &rows {
            by_member
                .entry(row.member_key.as_str())
                .or_default()
                .push(row);
        }
        for (name, member_rows) in by_member {
            let Some(factor) = factor else {
                items.push(PnlBreakdownItem {
                    key: name.to_string(),
                    pnl: "0".to_string(),
                    known_days: 0,
                    filled_days: 0,
                    no_multiplier: true,
                    avg_lots: String::new(),
                    per_lot: String::new(),
                    alpha: String::new(),
                    beta: String::new(),
                });
                continue;
            };
            if let Some(parts) = interval_mtm_pnl(&member_rows, &settlements, factor, start, end) {
                items.push(PnlBreakdownItem {
                    key: name.to_string(),
                    pnl: parts.pnl.round_dp(0).to_string(),
                    known_days: parts.known_days,
                    filled_days: parts.filled_days,
                    no_multiplier: false,
                    avg_lots: parts.avg_lots.round_dp(0).to_string(),
                    per_lot: parts.per_lot(),
                    alpha: parts.alpha.round_dp(0).to_string(),
                    beta: parts.beta.round_dp(0).to_string(),
                });
            }
        }
    } else {
        // 席位模式:该席位持有过的每个品种各算一格。
        mode = "member";
        let name = member.clone().unwrap_or_default();
        let owned = database::spread_analytics::load_member_instruments(
            &state.auth.pool,
            context.workspace_id(),
            &name,
        )
        .await
        .map_err(|_| SpreadApiError::Internal(request_id))?;
        for code in owned {
            let factor = load_pnl_factor(&state, &context, &code, request_id).await?;
            let rows = database::spread_analytics::load_seat_net_positions(
                &state.auth.pool,
                context.workspace_id(),
                &code,
                std::slice::from_ref(&name),
                None,
            )
            .await
            .map_err(|_| SpreadApiError::Internal(request_id))?;
            let Some(factor) = factor else {
                items.push(PnlBreakdownItem {
                    key: code,
                    pnl: "0".to_string(),
                    known_days: 0,
                    filled_days: 0,
                    no_multiplier: true,
                    avg_lots: String::new(),
                    per_lot: String::new(),
                    alpha: String::new(),
                    beta: String::new(),
                });
                continue;
            };
            let settlements = load_settlement_matrix(&state, &context, &code, request_id).await?;
            let refs: Vec<&database::spread_analytics::SeatNetPositionRow> = rows.iter().collect();
            if let Some(parts) = interval_mtm_pnl(&refs, &settlements, factor, start, end) {
                items.push(PnlBreakdownItem {
                    key: code,
                    pnl: parts.pnl.round_dp(0).to_string(),
                    known_days: parts.known_days,
                    filled_days: parts.filled_days,
                    no_multiplier: false,
                    avg_lots: parts.avg_lots.round_dp(0).to_string(),
                    per_lot: parts.per_lot(),
                    alpha: parts.alpha.round_dp(0).to_string(),
                    beta: parts.beta.round_dp(0).to_string(),
                });
            }
        }
    }
    // 赚得多的在上;同额按名称稳定排。
    items.sort_by(|a, b| {
        let pa: Decimal = a.pnl.parse().unwrap_or_default();
        let pb: Decimal = b.pnl.parse().unwrap_or_default();
        pb.cmp(&pa).then_with(|| a.key.cmp(&b.key))
    });

    let response = SeatPnlResponse {
        mode: mode.to_string(),
        member,
        instrument,
        start_date: start.to_string(),
        end_date: end.to_string(),
        items,
        all_instruments,
    };
    match serde_json::to_value(&response) {
        Ok(value) => {
            {
                let mut cache = state.net_position_cache.write().await;
                insert_bounded_timed_cache(
                    &mut cache,
                    (context.workspace_id(), cache_key),
                    version,
                    value.clone(),
                    NET_POSITION_CACHE_MAX_ENTRIES,
                );
            }
            Ok(Json(ApiResponse::new(value, request_id)).into_response())
        }
        Err(_) => Ok(Json(ApiResponse::new(response, request_id)).into_response()),
    }
}

async fn load_pnl_factor(
    state: &Arc<SpreadAnalyticsState>,
    context: &auth::AuthContext,
    instrument: &str,
    request_id: Uuid,
) -> Result<Option<Decimal>, SpreadApiError> {
    Ok(database::spread_analytics::instrument_price_multiplier(
        &state.auth.pool,
        context.workspace_id(),
        instrument,
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?
    .as_deref()
    .and_then(|value| value.parse().ok()))
}

async fn load_settlement_matrix(
    state: &Arc<SpreadAnalyticsState>,
    context: &auth::AuthContext,
    instrument: &str,
    request_id: Uuid,
) -> Result<BTreeMap<String, BTreeMap<Date, Decimal>>, SpreadApiError> {
    let mut settlements: BTreeMap<String, BTreeMap<Date, Decimal>> = BTreeMap::new();
    for row in database::spread_analytics::load_instrument_settlements(
        &state.auth.pool,
        context.workspace_id(),
        instrument,
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?
    {
        settlements
            .entry(row.contract)
            .or_default()
            .insert(row.trade_date, parse_decimal(&row.settlement));
    }
    Ok(settlements)
}

/// 解析逗号分隔的会员名，顺带去重。
///
/// **去重不是整洁癖**：同一家选两次会被逐日加两遍，合计直接翻倍，而图上看不出任何
/// 异常。这是这条路最该防的一件事，所以查询与收藏两处都走这里。
fn parse_member_list(raw: Option<&str>, request_id: Uuid) -> Result<Vec<String>, SpreadApiError> {
    let mut members: Vec<String> = Vec::new();
    for name in raw.unwrap_or_default().split(',') {
        let name = name.trim();
        if name.is_empty() || members.iter().any(|kept| kept == name) {
            continue;
        }
        members.push(name.to_string());
    }
    if members.len() > MAX_NET_POSITION_MEMBERS {
        return Err(SpreadApiError::Validation("too_many_members", request_id));
    }
    Ok(members)
}

// ---------------------------------------------------------------------------
// 席位组合收藏
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, ToSchema)]
pub struct SeatFavoriteResponse {
    pub id: String,
    pub name: String,
    pub members: Vec<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SaveSeatFavoriteRequest {
    pub name: String,
    pub members: Vec<String>,
}

#[utoipa::path(
    get,
    path = "/api/v1/spread-analytics/seats/member-favorites",
    security(("session_cookie" = [])),
    responses(
        (status = 200, body = Vec<SeatFavoriteResponse>),
        (status = 401, body = SpreadErrorBody),
        (status = 403, body = SpreadErrorBody)
    )
)]
pub async fn list_seat_member_favorites(
    State(state): State<Arc<SpreadAnalyticsState>>,
    headers: HeaderMap,
) -> Result<Response, SpreadApiError> {
    let request_id = Uuid::now_v7();
    let context = read_context(&state, &headers, request_id).await?;
    let items: Vec<SeatFavoriteResponse> = database::spread_analytics::list_seat_member_favorites(
        &state.auth.pool,
        context.workspace_id(),
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?
    .into_iter()
    .map(|favorite| SeatFavoriteResponse {
        id: favorite.id.to_string(),
        name: favorite.name,
        members: favorite.members,
    })
    .collect();
    Ok(Json(ApiResponse::new(items, request_id)).into_response())
}

#[utoipa::path(
    post,
    path = "/api/v1/spread-analytics/seats/member-favorites",
    params(("x-csrf-token" = String, Header)),
    request_body = SaveSeatFavoriteRequest,
    security(("session_cookie" = [])),
    responses(
        (status = 200, body = SeatFavoriteResponse),
        (status = 400, body = SpreadErrorBody),
        (status = 401, body = SpreadErrorBody),
        (status = 403, body = SpreadErrorBody),
        (status = 409, body = SpreadErrorBody)
    )
)]
pub async fn create_seat_member_favorite(
    State(state): State<Arc<SpreadAnalyticsState>>,
    headers: HeaderMap,
    Json(request): Json<SaveSeatFavoriteRequest>,
) -> Result<Response, SpreadApiError> {
    let request_id = Uuid::now_v7();
    let context = write_context(
        &state,
        &headers,
        Permission::ManageSeatFavorites,
        request_id,
    )
    .await?;
    let name = request.name.trim().to_string();
    if name.is_empty() || name.chars().count() > 40 {
        return Err(SpreadApiError::Validation("invalid_name", request_id));
    }
    // 走同一个去重：收藏里混进重复的一家，之后每次用它都会把合计算翻倍。
    let members = parse_member_list(Some(&request.members.join(",")), request_id)?;
    if members.is_empty() {
        return Err(SpreadApiError::Validation("empty_members", request_id));
    }

    let id = Uuid::now_v7();
    database::spread_analytics::create_seat_member_favorite(
        &state.auth.pool,
        context.workspace_id(),
        id,
        &name,
        &members,
    )
    .await
    .map_err(|error| match error {
        // 同名撞车是运营者能自己处理的事（换个名字），不是内部错误。
        sqlx::Error::Database(ref db) if db.is_unique_violation() => {
            SpreadApiError::Conflict("favorite_name_taken", request_id)
        }
        _ => SpreadApiError::Internal(request_id),
    })?;

    Ok(Json(ApiResponse::new(
        SeatFavoriteResponse {
            id: id.to_string(),
            name,
            members,
        },
        request_id,
    ))
    .into_response())
}

#[utoipa::path(
    delete,
    path = "/api/v1/spread-analytics/seats/member-favorites/{favorite_id}",
    params(
        ("favorite_id" = String, Path),
        ("x-csrf-token" = String, Header)
    ),
    security(("session_cookie" = [])),
    responses(
        (status = 204),
        (status = 401, body = SpreadErrorBody),
        (status = 403, body = SpreadErrorBody),
        (status = 404, body = SpreadErrorBody)
    )
)]
pub async fn delete_seat_member_favorite(
    State(state): State<Arc<SpreadAnalyticsState>>,
    headers: HeaderMap,
    Path(favorite_id): Path<Uuid>,
) -> Result<Response, SpreadApiError> {
    let request_id = Uuid::now_v7();
    let context = write_context(
        &state,
        &headers,
        Permission::ManageSeatFavorites,
        request_id,
    )
    .await?;
    let removed = database::spread_analytics::delete_seat_member_favorite(
        &state.auth.pool,
        context.workspace_id(),
        favorite_id,
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?;
    if !removed {
        // 删一个不存在的东西该是 404。回 204 会让界面以为删掉了，刷新后它还在。
        return Err(SpreadApiError::NotFound("favorite_not_found", request_id));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

// ---------------------------------------------------------------------------
// 总览页「黄金白银报告表」
// ---------------------------------------------------------------------------
//
// 一张表两个来源：上半（压力位/支撑位）是运营者手填的盘面判断，平台无从计算；
// 下半（席位净持仓与筹码）全自动，从已有事实表现算。两半分开存取，别混。

/// 报告表下半部分的一行。
#[derive(Debug, Serialize, ToSchema)]
pub struct ReportSeatRow {
    /// 「国泰席位」「机构持仓」这种显示名。
    pub label: String,
    /// 这一行由哪几家席位合成。单席位行就一个。
    pub members: Vec<String>,
    /// 合计行（机构持仓 / 外资持仓 / 散户席位），界面要与单席位行区分开。
    pub is_total: bool,
    pub gold: ReportSeatCell,
    pub silver: ReportSeatCell,
}

/// 一个品种上的昨 / 今净持仓与筹码。
#[derive(Debug, Serialize, ToSchema)]
pub struct ReportSeatCell {
    /// 前一交易日净仓。掉榜且反推不出时为空(三态口径,显示横杠)。
    pub previous_net: Option<String>,
    /// previous_net 里含有反推成分(该席位前一日掉榜,值由当日「持仓−增减」反推;
    /// 合计行只要有一家是反推的就为 true)。界面据此打「推」字标。
    pub previous_net_inferred: bool,
    pub net: Option<String>,
    pub cost: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct OverviewReportResponse {
    /// 报告的交易日，标题里那个日期。
    pub trade_date: String,
    /// 压力位网格。运营者没填过就是 `None`，界面显示空表让他填。
    pub levels: Option<Value>,
    /// `levels` 实际来自哪一天。早于 `trade_date` 说明是沿用上一次填的，
    /// 界面要标出来——不标就等于把上周的判断冒充成今天的。
    pub levels_source_date: Option<String>,
    pub seat_groups: Vec<ReportSeatGroup>,
    pub rows: Vec<ReportSeatRow>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ReportSeatGroup {
    /// `institution` / `watch` / `foreign` / `retail`
    pub group_key: String,
    pub members: Vec<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SaveReportLevelsRequest {
    pub trade_date: String,
    pub cells: Value,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SaveReportSeatGroupsRequest {
    pub groups: Vec<ReportSeatGroup>,
}

/// 报告表只看金银两个品种——运营者明确说过其他品种是以后的事。
const REPORT_INSTRUMENTS: [&str; 2] = ["AU", "AG"];
/// 四组的默认名单。运营者没配过时用它，配过就以库里为准。
/// 与他 2026-08-15 给的那张报告表逐字对应。
const DEFAULT_SEAT_GROUPS: [(&str, &[&str]); 4] = [
    (
        "institution",
        &["国泰君安", "中信期货", "东证期货", "永安期货", "海通期货"],
    ),
    ("watch", &["中财期货"]),
    ("foreign", &["高盛期货"]),
    (
        "retail",
        &["东方财富", "方正中期", "徽商期货", "平安期货", "中信建投"],
    ),
];

fn parse_trade_date(value: &str, request_id: Uuid) -> Result<Date, SpreadApiError> {
    Date::parse(value, &time::format_description::well_known::Iso8601::DATE)
        .map_err(|_| SpreadApiError::Validation("invalid_trade_date", request_id))
}

/// 把配置的四组名单摊平成表上的行。
///
/// 行序与运营者那张报告表一致：机构逐行 → 其他关注逐行 → 外资逐行 →
/// 机构持仓 → 外资持仓 → 散户席位。**散户只出合计行**，不逐行显示——
/// 那五家是用来定义「散户」这个合计的，不是要一家家看。
fn report_row_plan(groups: &[(String, Vec<String>)]) -> Vec<(String, Vec<String>, bool)> {
    let pick = |key: &str| -> Vec<String> {
        groups
            .iter()
            .find(|(group_key, _)| group_key == key)
            .map(|(_, members)| members.clone())
            .unwrap_or_default()
    };
    let institution = pick("institution");
    let watch = pick("watch");
    let foreign = pick("foreign");
    let retail = pick("retail");

    let mut plan: Vec<(String, Vec<String>, bool)> = Vec::new();
    for member in institution.iter().chain(&watch).chain(&foreign) {
        // 「国泰君安」→「国泰席位」。取前两个字是运营者那张表的写法；
        // 名字短于两个字就整名照用，别切出半个字来。
        let short: String = member.chars().take(2).collect();
        plan.push((format!("{short}席位"), vec![member.clone()], false));
    }
    if !institution.is_empty() {
        plan.push(("机构持仓".to_string(), institution, true));
    }
    if !foreign.is_empty() {
        plan.push(("外资持仓".to_string(), foreign, true));
    }
    if !retail.is_empty() {
        plan.push(("散户席位".to_string(), retail, true));
    }
    plan
}

#[utoipa::path(
    get,
    path = "/api/v1/overview/report",
    params(("trade_date" = Option<String>, Query)),
    security(("session_cookie" = [])),
    responses((status = 200, body = OverviewReportResponse), (status = 401), (status = 500))
)]
pub async fn query_overview_report(
    State(state): State<Arc<SpreadAnalyticsState>>,
    headers: HeaderMap,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> Result<Response, SpreadApiError> {
    let request_id = Uuid::now_v7();
    let context = read_context(&state, &headers, request_id).await?;
    let workspace = context.workspace_id();

    // 没指定日子就用最新有席位数据的那天。让人自己去猜今天有没有数据是多余的。
    let trade_date = match query.get("trade_date").map(String::as_str) {
        Some(value) if !value.trim().is_empty() => parse_trade_date(value.trim(), request_id)?,
        _ => database::spread_analytics::seat_trade_dates(&state.auth.pool, workspace, None, 1)
            .await
            .map_err(|_| SpreadApiError::Internal(request_id))?
            .into_iter()
            .next()
            .ok_or(SpreadApiError::Internal(request_id))?,
    };

    // **数据没变就一直用这份**(设计见 report_cache 字段注释与 DEC-078)。
    // 版本查询是一条按 (workspace, trade_date) 走索引的 max,毫秒级;
    // 真正贵的是它保护的那十几秒成本推算。
    let version =
        database::spread_analytics::report_data_version(&state.auth.pool, workspace, trade_date)
            .await
            .map_err(|_| SpreadApiError::Internal(request_id))?;
    if let Some((cached_version, value)) = state
        .report_cache
        .read()
        .await
        .get(&(workspace, trade_date))
        && *cached_version == version
    {
        return Ok(Json(ApiResponse::new(value.clone(), request_id)).into_response());
    }

    let value = compute_overview_report(&state, workspace, trade_date, version, request_id).await?;
    Ok(Json(ApiResponse::new(value, request_id)).into_response())
}

/// 算一份报告表并写进缓存。**handler 与后台预热共用同一条路径**——
/// 预热要是走另一套代码,两边迟早算出不一样的东西。
///
/// 十几秒的成本推算就发生在这里(七家席位 × 金银 × 全历史),
/// 所以它必须只被缓存未命中的那一次调用。
async fn compute_overview_report(
    state: &Arc<SpreadAnalyticsState>,
    workspace: Uuid,
    trade_date: Date,
    version: Option<OffsetDateTime>,
    request_id: Uuid,
) -> Result<serde_json::Value, SpreadApiError> {
    let stored = database::spread_analytics::load_report_seat_groups(&state.auth.pool, workspace)
        .await
        .map_err(|_| SpreadApiError::Internal(request_id))?;
    let groups: Vec<(String, Vec<String>)> = if stored.is_empty() {
        DEFAULT_SEAT_GROUPS
            .iter()
            .map(|(key, members)| {
                (
                    (*key).to_string(),
                    members.iter().map(|name| (*name).to_string()).collect(),
                )
            })
            .collect()
    } else {
        stored
    };

    let mut members: Vec<String> = groups
        .iter()
        .flat_map(|(_, list)| list.iter().cloned())
        .collect();
    members.sort();
    members.dedup();

    let instruments: Vec<String> = REPORT_INSTRUMENTS
        .iter()
        .map(|code| (*code).to_string())
        .collect();

    let (today, yesterday) = database::spread_analytics::load_report_nets(
        &state.auth.pool,
        workspace,
        &instruments,
        &members,
        trade_date,
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?;

    let cost_rows = database::spread_analytics::load_report_cost_rows(
        &state.auth.pool,
        workspace,
        &instruments,
        &members,
        trade_date,
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?;

    // 点值只影响盈亏，报告表用不到；但传个假的会让 `build_variety_series` 输出一份
    // 乘错倍数的盈亏，日后有人顺手读它就中招。取真的，两次查询而已。
    let mut multipliers: std::collections::HashMap<String, Decimal> =
        std::collections::HashMap::new();
    for code in &instruments {
        let value = database::spread_analytics::instrument_price_multiplier(
            &state.auth.pool,
            workspace,
            code,
        )
        .await
        .map_err(|_| SpreadApiError::Internal(request_id))?
        .and_then(|raw| raw.parse().ok())
        .unwrap_or(Decimal::ZERO);
        multipliers.insert(code.clone(), value);
    }

    // 按 (席位, 品种, 合约) 切段。SQL 已按这个顺序排好，顺序扫一遍即可。
    let mut per_pair: std::collections::HashMap<(String, String), Vec<Vec<DailyPosition>>> =
        std::collections::HashMap::new();
    let mut current: Option<(String, String, String)> = None;
    for (member, instrument, row) in cost_rows {
        let key = (member.clone(), instrument.clone(), row.contract.clone());
        let bucket = per_pair.entry((member, instrument)).or_default();
        if current.as_ref() != Some(&key) {
            current = Some(key);
            bucket.push(Vec::new());
        }
        bucket
            .last_mut()
            .expect("上面刚推过一段")
            .push(DailyPosition {
                trade_date: row.trade_date,
                net_position: Some(
                    row.long_position
                        .as_deref()
                        .map(parse_decimal)
                        .unwrap_or(Decimal::ZERO)
                        - row
                            .short_position
                            .as_deref()
                            .map(parse_decimal)
                            .unwrap_or(Decimal::ZERO),
                ),
                settlement: row.settlement_price.as_deref().and_then(|v| v.parse().ok()),
            });
    }

    // 每个 (席位, 品种) 当日的筹码：净多看多头腿的加权成本，净空看空头腿的。
    let mut costs: std::collections::HashMap<(String, String), Decimal> =
        std::collections::HashMap::new();
    for ((member, instrument), contracts) in per_pair {
        let factor = multipliers
            .get(&instrument)
            .copied()
            .unwrap_or(Decimal::ZERO);
        let series = build_variety_series(&contracts, factor);
        let Some(day) = series.into_iter().find(|day| day.trade_date == trade_date) else {
            continue;
        };
        let picked = if day.net_position > Decimal::ZERO {
            day.long_cost
        } else if day.net_position < Decimal::ZERO {
            day.short_cost
        } else {
            None
        };
        if let Some(cost) = picked {
            costs.insert((member, instrument), cost);
        }
    }

    let net_of = |rows: &[database::spread_analytics::ReportNetRow],
                  members: &[String],
                  instrument: &str|
     -> Option<String> {
        let mut total = Decimal::ZERO;
        let mut seen = false;
        for row in rows {
            if row.instrument == instrument && members.iter().any(|name| name == &row.member) {
                total += parse_decimal(&row.net_position);
                seen = true;
            }
        }
        // 一家都没在榜上：报未知，不是零。合计行只要有一家在榜就给和——
        // 那是「已知部分的合计」，与席位页累计盈亏同一条纪律。
        seen.then(|| total.normalize().to_string())
    };

    let rows: Vec<ReportSeatRow> = report_row_plan(&groups)
        .into_iter()
        .map(|(label, members, is_total)| {
            let cell = |instrument: &str| {
                let (previous_net, previous_net_inferred) =
                    report_prev_net(&yesterday, &today, &members, instrument);
                ReportSeatCell {
                    previous_net,
                    previous_net_inferred,
                    net: net_of(&today, &members, instrument),
                    // 合计行不给筹码：把几家成本不同的仓位平均成一个数没有意义，
                    // 运营者那张表在合计行放的也是「加/减」方向而不是价。
                    cost: (!is_total)
                        .then(|| {
                            members.first().and_then(|member| {
                                costs
                                    .get(&(member.clone(), instrument.to_string()))
                                    .map(|value| value.round_dp(4).to_string())
                            })
                        })
                        .flatten(),
                }
            };
            ReportSeatRow {
                gold: cell("AU"),
                silver: cell("AG"),
                label,
                members,
                is_total,
            }
        })
        .collect();

    let levels =
        database::spread_analytics::load_report_levels(&state.auth.pool, workspace, trade_date)
            .await
            .map_err(|_| SpreadApiError::Internal(request_id))?;

    let response = OverviewReportResponse {
        trade_date: trade_date.to_string(),
        levels: levels.as_ref().map(|(_, cells)| cells.clone()),
        levels_source_date: levels.as_ref().map(|(date, _)| date.to_string()),
        seat_groups: groups
            .into_iter()
            .map(|(group_key, members)| ReportSeatGroup { group_key, members })
            .collect(),
        rows,
    };
    let value =
        serde_json::to_value(&response).map_err(|_| SpreadApiError::Internal(request_id))?;
    {
        let mut cache = state.report_cache.write().await;
        insert_report_cache(&mut cache, (workspace, trade_date), version, value.clone());
    }
    Ok(value)
}

#[utoipa::path(
    put,
    path = "/api/v1/overview/report/levels",
    security(("session_cookie" = [])),
    responses((status = 204), (status = 400), (status = 401), (status = 403))
)]
pub async fn save_overview_report_levels(
    State(state): State<Arc<SpreadAnalyticsState>>,
    headers: HeaderMap,
    Json(request): Json<SaveReportLevelsRequest>,
) -> Result<Response, SpreadApiError> {
    let request_id = Uuid::now_v7();
    let context = write_context(
        &state,
        &headers,
        Permission::ManageOverviewReport,
        request_id,
    )
    .await?;
    let trade_date = parse_trade_date(request.trade_date.trim(), request_id)?;
    // 形状校验挡在这里，不指望数据库的 check——那条只守住「是个带 rows 的对象」。
    // 存进去一个畸形网格，界面会渲染成一张残表，而看上去像是数据没到。
    let rows = request
        .cells
        .get("rows")
        .and_then(Value::as_array)
        .ok_or(SpreadApiError::Validation("invalid_levels", request_id))?;
    if rows.len() > 32 {
        return Err(SpreadApiError::Validation("invalid_levels", request_id));
    }
    for row in rows {
        let key = row.get("key").and_then(Value::as_str).unwrap_or("");
        if key.is_empty() || key.len() > 40 {
            return Err(SpreadApiError::Validation("invalid_levels", request_id));
        }
        let values = row
            .get("values")
            .and_then(Value::as_array)
            .ok_or(SpreadApiError::Validation("invalid_levels", request_id))?;
        if values.len() > 8 || values.iter().any(|value| !value.is_string()) {
            return Err(SpreadApiError::Validation("invalid_levels", request_id));
        }
        if values
            .iter()
            .any(|value| value.as_str().map(str::len).unwrap_or(0) > 40)
        {
            return Err(SpreadApiError::Validation("invalid_levels", request_id));
        }
    }
    database::spread_analytics::save_report_levels(
        &state.auth.pool,
        context.workspace_id(),
        trade_date,
        &request.cells,
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?;
    // 压力位进了响应上半,保存后整体失效缓存,立即可见。
    state.report_cache.write().await.clear();
    // 净持仓缓存一并清(DEC-148):手工写虽不影响它的计算,统一失效省一次
    // 「为什么这两个缓存行为不一样」的排查。
    state.net_position_cache.write().await.clear();
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[utoipa::path(
    put,
    path = "/api/v1/overview/report/seat-groups",
    security(("session_cookie" = [])),
    responses((status = 204), (status = 400), (status = 401), (status = 403))
)]
pub async fn save_overview_report_seat_groups(
    State(state): State<Arc<SpreadAnalyticsState>>,
    headers: HeaderMap,
    Json(request): Json<SaveReportSeatGroupsRequest>,
) -> Result<Response, SpreadApiError> {
    let request_id = Uuid::now_v7();
    let context = write_context(
        &state,
        &headers,
        Permission::ManageOverviewReport,
        request_id,
    )
    .await?;
    let mut groups = Vec::new();
    for group in request.groups {
        if !DEFAULT_SEAT_GROUPS
            .iter()
            .any(|(key, _)| *key == group.group_key)
        {
            return Err(SpreadApiError::Validation("invalid_group_key", request_id));
        }
        // 名单是拿去当 SQL 参数比对的，不会注入；这里挡的是「一组塞进几百家」
        // 把报告表撑成一屏滚不完的东西，以及空名字（匹配不到却在表上占一行）。
        if group.members.len() > 20 {
            return Err(SpreadApiError::Validation("too_many_members", request_id));
        }
        let mut members = Vec::new();
        for member in group.members {
            let name = member.trim().to_string();
            validate_text(&name, 1, 40)
                .map_err(|code| SpreadApiError::Validation(code, request_id))?;
            if !members.contains(&name) {
                members.push(name);
            }
        }
        groups.push((group.group_key, members));
    }
    database::spread_analytics::save_report_seat_groups(
        &state.auth.pool,
        context.workspace_id(),
        &groups,
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?;
    // 席位组决定响应下半的全部行,保存后整体失效缓存。
    state.report_cache.write().await.clear();
    // 净持仓缓存一并清(DEC-148):手工写虽不影响它的计算,统一失效省一次
    // 「为什么这两个缓存行为不一样」的排查。
    state.net_position_cache.write().await.clear();
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// 一个交易日的到齐情况。
#[derive(Debug, Serialize, ToSchema)]
pub struct DataHealthDay {
    pub trade_date: String,
    pub exchanges: Vec<String>,
    /// 各所数据首次入库时刻(北京时间 HH:MM),键=交易所代码。装载侧自
    /// 2026-08-16 起 upsert 不再刷新 loaded_at,此值即采集源到达时刻画像。
    pub arrivals: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DataHealthResponse {
    /// 近期出现过的交易所全集，按代码排序。**只用来列行**,不是到齐判据。
    /// 从数据里推，不写死名单。
    pub expected_exchanges: Vec<String>,
    /// **席位**该有几家、**行情**该有几家 —— 两边分开(2026-09-01 修)。
    ///
    /// 原来只有上面那个并集,而判据要求席位与行情**都**覆盖全集:INE(上期能源)
    /// **按设计只有行情没有席位**(DEC-158:能源中心不披露原油席位排名),
    /// 于是并集是 5、席位永远只有 4,「有缺口」从三品种上线那天起一直亮着 ——
    /// **一个永远为真的告警等于没有告警**,运营者 2026-09-01 问「这个有缺口
    /// 是什么意思」才发现。期望值必须按数据集各算各的。
    pub expected_seat_exchanges: Vec<String>,
    pub expected_price_exchanges: Vec<String>,
    /// 最近若干个交易日的席位数据，最新的在前。
    pub seats: Vec<DataHealthDay>,
    /// 同上，行情数据。
    pub prices: Vec<DataHealthDay>,
}

fn to_health_days(rows: Vec<database::spread_analytics::DataFreshnessDay>) -> Vec<DataHealthDay> {
    rows.into_iter()
        .map(|row| DataHealthDay {
            trade_date: row.trade_date.to_string(),
            exchanges: row
                .exchanges
                .split(',')
                .filter(|item| !item.is_empty())
                .map(str::to_string)
                .collect(),
            arrivals: row
                .arrivals
                .split(',')
                .filter_map(|item| {
                    item.split_once('@')
                        .map(|(code, at)| (code.to_string(), at.to_string()))
                })
                .collect(),
        })
        .collect()
}

#[utoipa::path(
    get,
    path = "/api/v1/overview/data-health",
    security(("session_cookie" = [])),
    responses((status = 200, body = DataHealthResponse), (status = 401), (status = 500))
)]
pub async fn query_data_health(
    State(state): State<Arc<SpreadAnalyticsState>>,
    headers: HeaderMap,
) -> Result<Response, SpreadApiError> {
    let request_id = Uuid::now_v7();
    let context = read_context(&state, &headers, request_id).await?;

    let (seats, prices) =
        database::spread_analytics::data_freshness(&state.auth.pool, context.workspace_id())
            .await
            .map_err(|_| SpreadApiError::Internal(request_id))?;

    let seats = to_health_days(seats);
    let prices = to_health_days(prices);
    fn union_of(days: &[DataHealthDay]) -> Vec<String> {
        let mut v: Vec<String> = days
            .iter()
            .flat_map(|day| day.exchanges.iter().cloned())
            .collect();
        v.sort();
        v.dedup();
        v
    }
    let seat_expected = union_of(&seats);
    let price_expected = union_of(&prices);
    let mut expected: Vec<String> = seat_expected
        .iter()
        .chain(price_expected.iter())
        .cloned()
        .collect();
    expected.sort();
    expected.dedup();

    Ok(Json(ApiResponse::new(
        DataHealthResponse {
            expected_exchanges: expected,
            expected_seat_exchanges: seat_expected,
            expected_price_exchanges: price_expected,
            seats,
            prices,
        },
        request_id,
    ))
    .into_response())
}

fn parse_decimal(value: &str) -> Decimal {
    value.parse().unwrap_or(Decimal::ZERO)
}

/// 把请求里的两条腿变成品种与前后月。
///
/// 前腿是先到期的那条，价差就是它减去后腿——运营者定的口径。组合的命名本身
/// 已经表达了这个顺序（09-01 是九月腿在前），所以这里按 leg1/leg2 取，
/// 真正的腿序校验仍由 `calculate_windowed_analytics` 做，不在这里重复一遍。
fn own_engine_legs(request: &FreeSpreadQueryRequest) -> Option<(String, u8, String, u8)> {
    // **跨品种自 DEC-161 起放行**(2026-08-30 运营者:自由价差要能选 FG09-SA09)。
    // 原来只认同品种,理由写的是「跨品种价差不是这个引擎在算的东西」——但这个引擎
    // 做的就是「两条腿收盘价相减」,跨品种一样算得出,套利监控里 FG-SA 也一直在算。
    // **报价单位可比与否由使用者判断**(玻纯同为元/吨、点值同 20;换成 IH 与 FG
    // 相减就没有意义),页面已把这句话摆在明面上。
    let front_inst = request.leg1.symbol.trim().to_ascii_uppercase();
    let back_inst = request.leg2.symbol.trim().to_ascii_uppercase();
    if front_inst.is_empty() || back_inst.is_empty() {
        return None;
    }
    let front = request.leg1.month.trim().parse::<u8>().ok()?;
    let back = request.leg2.month.trim().parse::<u8>().ok()?;
    if !(1..=12).contains(&front) || !(1..=12).contains(&back) {
        return None;
    }
    // 同品种同月份 = 同一条合约,价差恒为 0,拦下来。跨品种同月份是合法的
    // (FG09-SA09 正是运营者要的那一组)。
    if front_inst == back_inst && front == back {
        return None;
    }
    Some((front_inst, front, back_inst, back))
}

#[utoipa::path(
    post,
    path = "/api/v1/spread-analytics/free-spread/query",
    params(
        ("x-csrf-token" = String, Header),
        ("Origin" = String, Header)
    ),
    request_body = FreeSpreadQueryRequest,
    security(("session_cookie" = [])),
    responses(
        (status = 200, body = FreeSpreadQueryResponse),
        (status = 400, body = SpreadErrorBody),
        (status = 401, body = SpreadErrorBody),
        (status = 403, body = SpreadErrorBody),
        (status = 502, body = SpreadErrorBody),
        (status = 503, body = SpreadErrorBody)
    )
)]
pub async fn query_free_spread(
    State(state): State<Arc<SpreadAnalyticsState>>,
    headers: HeaderMap,
    Json(request): Json<FreeSpreadQueryRequest>,
) -> Result<Response, SpreadApiError> {
    let request_id = Uuid::now_v7();
    let context = write_context(&state, &headers, Permission::ReadSpreads, request_id).await?;
    validate_query(&request).map_err(|code| SpreadApiError::Validation(code, request_id))?;
    let use_own_engine = request.provider.trim() == SELF_PROVIDER_CODE;
    if !use_own_engine {
        validate_provider_selection(&state, &request.leg1, &request.leg2, request_id).await?;
        database::spread_analytics::ensure_sanhe_source(&state.auth.pool, context.workspace_id())
            .await
            .map_err(|_| SpreadApiError::Internal(request_id))?;
    }
    let query_json = canonical_query(&request);
    let query_hash = sha256_json(&query_json);
    let fetched = if use_own_engine {
        load_own_series(&state, &request, context.workspace_id(), request_id).await?
    } else {
        load_series(&state, &request, request_id).await?
    };
    let mut codes = BTreeSet::new();
    for point in &fetched.data.points {
        codes.insert(point.from_code.to_ascii_uppercase());
        codes.insert(point.to_code.to_ascii_uppercase());
    }
    let codes: Vec<_> = codes.into_iter().collect();
    let contracts = database::spread_analytics::resolve_contract_windows(
        &state.auth.pool,
        context.workspace_id(),
        &codes,
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?;
    let data_cutoff_at = fetched.data.points.last().map(|point| point.trade_date);
    let analytics = calculate_windowed_analytics(&fetched.data.points, &contracts, data_cutoff_at)
        .map_err(|_| {
            SpreadApiError::Provider(SpreadProviderErrorKind::ContractChanged, None, request_id)
        })?;
    let derivation_hash = sha256_json(&json!({
        "payload_hash": &fetched.payload_hash,
        "window_algorithm_version": WINDOW_ALGORITHM_VERSION,
        "statistics_algorithm_version": STATISTICS_ALGORITHM_VERSION,
        "rule_version": DEFAULT_RULE_VERSION,
        "segments": &analytics.segments,
    }));
    let series_id = database::spread_analytics::save_series(
        &state.auth.pool,
        &SeriesPersistence {
            workspace_id: context.workspace_id(),
            actor_user_id: context.user_id(),
            request_id,
            query_hash: &query_hash,
            business_date: business_date(),
            query_json: &query_json,
            fetched_at: fetched.fetched_at,
            data_cutoff_at,
            payload_hash: &fetched.payload_hash,
            derivation_hash: &derivation_hash,
            analytics: &analytics,
            own_engine: use_own_engine,
        },
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?;
    Ok(Json(ApiResponse::new(
        response_from_analytics(
            series_id,
            &request,
            fetched.fetched_at,
            data_cutoff_at,
            analytics,
            use_own_engine,
        ),
        request_id,
    ))
    .into_response())
}

/// 用我们自己的行情算价差，形状与三禾那条完全一样，好让下游一个字都不用改。
async fn load_own_series(
    state: &SpreadAnalyticsState,
    request: &FreeSpreadQueryRequest,
    workspace_id: Uuid,
    request_id: Uuid,
) -> Result<CachedFetch<ProviderSeries>, SpreadApiError> {
    let (front_inst, front, back_inst, back) = own_engine_legs(request).ok_or(
        SpreadApiError::Validation("invalid_leg_selection", request_id),
    )?;
    let rows = database::spread_analytics::load_own_spread_points(
        &state.auth.pool,
        workspace_id,
        &front_inst,
        front,
        &back_inst,
        back,
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?;
    let points: Vec<_> = rows
        .into_iter()
        .filter_map(|row| {
            // 文本转精确小数；转不动的一行宁可丢掉，也不要把一个近似值
            // 混进以后要拿来算钱的序列里。
            row.value.parse().ok().map(|value| RawSpreadPoint {
                trade_date: row.trade_date,
                value,
                from_code: row.front,
                to_code: row.back,
            })
        })
        .collect();
    let fetched_at = OffsetDateTime::now_utc();
    let payload_hash = sha256_json(&json!({
        "engine": SELF_SOURCE_CODE,
        "instrument": front_inst,
        "back_instrument": back_inst,
        "front_month": front,
        "back_month": back,
        "point_count": points.len(),
        "last_trade_date": points.last().map(|point| point.trade_date.to_string()),
    }));
    Ok(CachedFetch {
        data: ProviderSeries { points },
        fetched_at,
        payload_hash,
        result_kind: ProviderResultKind::Ok,
    })
}

#[utoipa::path(
    get,
    path = "/api/v1/spread-analytics/favorites",
    security(("session_cookie" = [])),
    responses(
        (status = 200, body = Vec<FavoriteResponse>),
        (status = 401, body = SpreadErrorBody),
        (status = 403, body = SpreadErrorBody)
    )
)]
pub async fn list_favorites(
    State(state): State<Arc<SpreadAnalyticsState>>,
    headers: HeaderMap,
) -> Result<Response, SpreadApiError> {
    let request_id = Uuid::now_v7();
    let context = read_context(&state, &headers, request_id).await?;
    let items: Vec<FavoriteResponse> =
        database::spread_analytics::list_favorites(&state.auth.pool, context.workspace_id())
            .await
            .map_err(|_| SpreadApiError::Internal(request_id))?
            .into_iter()
            .map(favorite_response)
            .collect();
    Ok(Json(ApiResponse::new(items, request_id)).into_response())
}

#[utoipa::path(
    post,
    path = "/api/v1/spread-analytics/favorites",
    params(
        ("x-csrf-token" = String, Header),
        ("Origin" = String, Header)
    ),
    request_body = CreateFavoriteRequest,
    security(("session_cookie" = [])),
    responses(
        (status = 201, body = FavoriteResponse),
        (status = 400, body = SpreadErrorBody),
        (status = 401, body = SpreadErrorBody),
        (status = 403, body = SpreadErrorBody),
        (status = 409, body = SpreadErrorBody)
    )
)]
pub async fn create_favorite(
    State(state): State<Arc<SpreadAnalyticsState>>,
    headers: HeaderMap,
    Json(request): Json<CreateFavoriteRequest>,
) -> Result<Response, SpreadApiError> {
    let request_id = Uuid::now_v7();
    let context = write_context(
        &state,
        &headers,
        Permission::ManageSpreadFavorites,
        request_id,
    )
    .await?;
    validate_favorite(&request).map_err(|code| SpreadApiError::Validation(code, request_id))?;
    let provider = request.provider.trim().to_string();
    // 自研那条不去问三禾：腿合不合法要拿我们自己的品种和月份来判，
    // 而不是让一个已经不用的上游来决定能不能收藏。
    if provider == SELF_PROVIDER_CODE {
        validate_own_selection(&state, context.workspace_id(), &request.leg1, request_id).await?;
        validate_own_selection(&state, context.workspace_id(), &request.leg2, request_id).await?;
    } else {
        validate_provider_selection(&state, &request.leg1, &request.leg2, request_id).await?;
    }
    let normalized = json!({
        "provider": &provider,
        "leg1": canonical_leg(&request.leg1),
        "leg2": canonical_leg(&request.leg2),
    });
    let favorite = database::spread_analytics::create_favorite(
        &state.auth.pool,
        &NewFavorite {
            workspace_id: context.workspace_id(),
            provider_code: &provider,
            actor_user_id: context.user_id(),
            request_id,
            name: request.name.trim(),
            leg1: &favorite_leg(&request.leg1),
            leg2: &favorite_leg(&request.leg2),
            normalized_hash: &sha256_json(&normalized),
        },
    )
    .await
    .map_err(|error| match error {
        SpreadRepositoryError::FavoriteConflict => {
            SpreadApiError::Conflict("favorite_exists", request_id)
        }
        _ => SpreadApiError::Internal(request_id),
    })?;
    Ok((
        StatusCode::CREATED,
        Json(ApiResponse::new(favorite_response(favorite), request_id)),
    )
        .into_response())
}

#[utoipa::path(
    delete,
    path = "/api/v1/spread-analytics/favorites/{favorite_id}",
    params(
        ("favorite_id" = Uuid, Path),
        ("x-csrf-token" = String, Header),
        ("Origin" = String, Header)
    ),
    security(("session_cookie" = [])),
    responses(
        (status = 204),
        (status = 401, body = SpreadErrorBody),
        (status = 403, body = SpreadErrorBody),
        (status = 404, body = SpreadErrorBody)
    )
)]
pub async fn delete_favorite(
    State(state): State<Arc<SpreadAnalyticsState>>,
    headers: HeaderMap,
    Path(favorite_id): Path<Uuid>,
) -> Result<Response, SpreadApiError> {
    let request_id = Uuid::now_v7();
    let context = write_context(
        &state,
        &headers,
        Permission::ManageSpreadFavorites,
        request_id,
    )
    .await?;
    database::spread_analytics::delete_favorite(
        &state.auth.pool,
        context.workspace_id(),
        context.user_id(),
        request_id,
        favorite_id,
    )
    .await
    .map_err(|error| match error {
        SpreadRepositoryError::FavoriteNotFound => {
            SpreadApiError::NotFound("favorite_not_found", request_id)
        }
        _ => SpreadApiError::Internal(request_id),
    })?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn read_context(
    state: &SpreadAnalyticsState,
    headers: &HeaderMap,
    request_id: Uuid,
) -> Result<auth::AuthContext, SpreadApiError> {
    let context = auth::current_context(&state.auth, headers)
        .await
        .map_err(|error| SpreadApiError::Auth(error, request_id))?;
    context
        .require_permission(Permission::ReadSpreads)
        .map_err(|error| SpreadApiError::Auth(error, request_id))?;
    Ok(context)
}

async fn write_context(
    state: &SpreadAnalyticsState,
    headers: &HeaderMap,
    permission: Permission,
    request_id: Uuid,
) -> Result<auth::AuthContext, SpreadApiError> {
    let context = auth::current_context(&state.auth, headers)
        .await
        .map_err(|error| SpreadApiError::Auth(error, request_id))?;
    auth::ensure_allowed_origin(&state.auth.config, headers)
        .map_err(|error| SpreadApiError::Auth(error, request_id))?;
    auth::ensure_csrf(&state.auth, headers)
        .await
        .map_err(|error| SpreadApiError::Auth(error, request_id))?;
    context
        .require_permission(permission)
        .map_err(|error| SpreadApiError::Auth(error, request_id))?;
    Ok(context)
}

async fn load_varieties(
    state: &SpreadAnalyticsState,
    request_id: Uuid,
) -> Result<CachedFetch<Vec<ProviderVariety>>, SpreadApiError> {
    let endpoint = ProviderEndpoint::AllVarieties;
    let parameters = json!({});
    let parameter_hash = sha256_json(&parameters);
    if let Some(cache) = database::spread_analytics::get_cache(
        &state.auth.pool,
        endpoint,
        &parameter_hash,
        business_date(),
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?
    {
        let (data, result_kind) = SanheSpreadSeriesProvider::parse_varieties(&cache.payload)
            .map_err(|error| provider_error(error, request_id))?;
        return Ok(CachedFetch {
            data,
            fetched_at: cache.fetched_at,
            result_kind,
            payload_hash: cache.payload_hash,
        });
    }
    let mut fill_guard =
        database::spread_analytics::begin_cache_fill(&state.auth.pool, endpoint, &parameter_hash)
            .await
            .map_err(|_| SpreadApiError::Internal(request_id))?;
    if let Some(cache) = database::spread_analytics::get_cache_in_transaction(
        &mut fill_guard,
        endpoint,
        &parameter_hash,
        business_date(),
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?
    {
        let (data, result_kind) = SanheSpreadSeriesProvider::parse_varieties(&cache.payload)
            .map_err(|error| provider_error(error, request_id))?;
        fill_guard
            .commit()
            .await
            .map_err(|_| SpreadApiError::Internal(request_id))?;
        return Ok(CachedFetch {
            data,
            fetched_at: cache.fetched_at,
            result_kind,
            payload_hash: cache.payload_hash,
        });
    }
    guard_and_wait(state, endpoint, &parameter_hash, request_id).await?;
    let fetched = match state.provider.list_varieties().await {
        Ok(fetched) => fetched,
        Err(error) => {
            return serve_stored_after_provider_error(
                state,
                endpoint,
                &parameter_hash,
                error,
                request_id,
                SanheSpreadSeriesProvider::parse_varieties,
            )
            .await;
        }
    };
    let cache = store_fetch(
        state,
        endpoint,
        &parameter_hash,
        &parameters,
        &fetched.raw_payload,
        fetched.fetched_at,
        fetched.http_status,
        fetched.business_code,
        fetched.result_kind,
        request_id,
    )
    .await?;
    fill_guard
        .commit()
        .await
        .map_err(|_| SpreadApiError::Internal(request_id))?;
    let (data, result_kind) = SanheSpreadSeriesProvider::parse_varieties(&cache.payload)
        .map_err(|error| provider_error(error, request_id))?;
    Ok(CachedFetch {
        data,
        fetched_at: cache.fetched_at,
        result_kind,
        payload_hash: cache.payload_hash,
    })
}

async fn validate_provider_selection(
    state: &SpreadAnalyticsState,
    leg1: &FreeSpreadLeg,
    leg2: &FreeSpreadLeg,
    request_id: Uuid,
) -> Result<(), SpreadApiError> {
    let varieties = load_varieties(state, request_id).await?.data;
    for leg in [leg1, leg2] {
        let valid = varieties.iter().any(|item| {
            item.name == leg.variety.trim() && item.symbol.eq_ignore_ascii_case(leg.symbol.trim())
        });
        if !valid {
            return Err(SpreadApiError::Validation(
                "provider_selection_invalid",
                request_id,
            ));
        }
        let available = load_months(state, leg.variety.trim(), request_id)
            .await?
            .data
            .months;
        if !available.iter().any(|month| month == &leg.month) {
            return Err(SpreadApiError::Validation(
                "provider_selection_invalid",
                request_id,
            ));
        }
    }
    Ok(())
}

async fn load_months(
    state: &SpreadAnalyticsState,
    variety: &str,
    request_id: Uuid,
) -> Result<CachedFetch<ProviderContractMonths>, SpreadApiError> {
    let endpoint = ProviderEndpoint::VarietyContracts;
    let parameters = json!({"variety": variety});
    let parameter_hash = sha256_json(&parameters);
    if let Some(cache) = database::spread_analytics::get_cache(
        &state.auth.pool,
        endpoint,
        &parameter_hash,
        business_date(),
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?
    {
        let (data, result_kind) =
            SanheSpreadSeriesProvider::parse_contract_months(variety, &cache.payload)
                .map_err(|error| provider_error(error, request_id))?;
        return Ok(CachedFetch {
            data,
            fetched_at: cache.fetched_at,
            result_kind,
            payload_hash: cache.payload_hash,
        });
    }
    let mut fill_guard =
        database::spread_analytics::begin_cache_fill(&state.auth.pool, endpoint, &parameter_hash)
            .await
            .map_err(|_| SpreadApiError::Internal(request_id))?;
    if let Some(cache) = database::spread_analytics::get_cache_in_transaction(
        &mut fill_guard,
        endpoint,
        &parameter_hash,
        business_date(),
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?
    {
        let (data, result_kind) =
            SanheSpreadSeriesProvider::parse_contract_months(variety, &cache.payload)
                .map_err(|error| provider_error(error, request_id))?;
        fill_guard
            .commit()
            .await
            .map_err(|_| SpreadApiError::Internal(request_id))?;
        return Ok(CachedFetch {
            data,
            fetched_at: cache.fetched_at,
            result_kind,
            payload_hash: cache.payload_hash,
        });
    }
    guard_and_wait(state, endpoint, &parameter_hash, request_id).await?;
    let fetched = match state.provider.list_contract_months(variety).await {
        Ok(fetched) => fetched,
        Err(error) => {
            return serve_stored_after_provider_error(
                state,
                endpoint,
                &parameter_hash,
                error,
                request_id,
                |payload| SanheSpreadSeriesProvider::parse_contract_months(variety, payload),
            )
            .await;
        }
    };
    let cache = store_fetch(
        state,
        endpoint,
        &parameter_hash,
        &parameters,
        &fetched.raw_payload,
        fetched.fetched_at,
        fetched.http_status,
        fetched.business_code,
        fetched.result_kind,
        request_id,
    )
    .await?;
    fill_guard
        .commit()
        .await
        .map_err(|_| SpreadApiError::Internal(request_id))?;
    let (data, result_kind) =
        SanheSpreadSeriesProvider::parse_contract_months(variety, &cache.payload)
            .map_err(|error| provider_error(error, request_id))?;
    Ok(CachedFetch {
        data,
        fetched_at: cache.fetched_at,
        result_kind,
        payload_hash: cache.payload_hash,
    })
}

async fn load_series(
    state: &SpreadAnalyticsState,
    request: &FreeSpreadQueryRequest,
    request_id: Uuid,
) -> Result<CachedFetch<ProviderSeries>, SpreadApiError> {
    let endpoint = ProviderEndpoint::ArbitrageVarieties;
    let parameters = canonical_query(request);
    let parameter_hash = sha256_json(&parameters);
    if let Some(cache) = database::spread_analytics::get_cache(
        &state.auth.pool,
        endpoint,
        &parameter_hash,
        business_date(),
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?
    {
        let (data, result_kind) = SanheSpreadSeriesProvider::parse_series(&cache.payload)
            .map_err(|error| provider_error(error, request_id))?;
        return Ok(CachedFetch {
            data,
            fetched_at: cache.fetched_at,
            result_kind,
            payload_hash: cache.payload_hash,
        });
    }
    let mut fill_guard =
        database::spread_analytics::begin_cache_fill(&state.auth.pool, endpoint, &parameter_hash)
            .await
            .map_err(|_| SpreadApiError::Internal(request_id))?;
    if let Some(cache) = database::spread_analytics::get_cache_in_transaction(
        &mut fill_guard,
        endpoint,
        &parameter_hash,
        business_date(),
    )
    .await
    .map_err(|_| SpreadApiError::Internal(request_id))?
    {
        let (data, result_kind) = SanheSpreadSeriesProvider::parse_series(&cache.payload)
            .map_err(|error| provider_error(error, request_id))?;
        fill_guard
            .commit()
            .await
            .map_err(|_| SpreadApiError::Internal(request_id))?;
        return Ok(CachedFetch {
            data,
            fetched_at: cache.fetched_at,
            result_kind,
            payload_hash: cache.payload_hash,
        });
    }
    guard_and_wait(state, endpoint, &parameter_hash, request_id).await?;
    let fetched = match state
        .provider
        .load_series(
            &request.leg1.variety,
            &request.leg1.month,
            &request.leg2.variety,
            &request.leg2.month,
        )
        .await
    {
        Ok(fetched) => fetched,
        Err(error) => {
            return serve_stored_after_provider_error(
                state,
                endpoint,
                &parameter_hash,
                error,
                request_id,
                SanheSpreadSeriesProvider::parse_series,
            )
            .await;
        }
    };
    let cache = store_fetch(
        state,
        endpoint,
        &parameter_hash,
        &parameters,
        &fetched.raw_payload,
        fetched.fetched_at,
        fetched.http_status,
        fetched.business_code,
        fetched.result_kind,
        request_id,
    )
    .await?;
    fill_guard
        .commit()
        .await
        .map_err(|_| SpreadApiError::Internal(request_id))?;
    let (data, result_kind) = SanheSpreadSeriesProvider::parse_series(&cache.payload)
        .map_err(|error| provider_error(error, request_id))?;
    Ok(CachedFetch {
        data,
        fetched_at: cache.fetched_at,
        result_kind,
        payload_hash: cache.payload_hash,
    })
}

async fn guard_and_wait(
    state: &SpreadAnalyticsState,
    endpoint: ProviderEndpoint,
    parameter_hash: &str,
    request_id: Uuid,
) -> Result<(), SpreadApiError> {
    if let Some(failure) =
        database::spread_analytics::active_failure(&state.auth.pool, endpoint, parameter_hash)
            .await
            .map_err(|_| SpreadApiError::Internal(request_id))?
    {
        return Err(SpreadApiError::Provider(
            stable_kind(&failure.stable_error_code),
            Some(failure.retry_after_seconds),
            request_id,
        ));
    }
    let wait = database::spread_analytics::reserve_request_slot(&state.auth.pool)
        .await
        .map_err(|_| SpreadApiError::Internal(request_id))?;
    if !wait.is_zero() {
        tokio::time::sleep(wait).await;
    }
    Ok(())
}

fn provider_error(error: SpreadProviderError, request_id: Uuid) -> SpreadApiError {
    SpreadApiError::Provider(error.kind, error.retry_after_seconds, request_id)
}

/// Serve a previously stored payload when the upstream refuses.
///
/// Applied to every sanhe endpoint, not only the series one: the varieties list
/// is fetched first, so a page that could fall back on a stored series but not
/// on a stored variety list would still be unusable in exactly the outage the
/// fallback exists for.
///
/// The failure is recorded either way. What is served is whatever was last
/// stored, carrying its own fetch time, which the page prints — so the answer
/// may be old but is never presented as current. If nothing was ever stored
/// there is nothing to serve and the original error stands.
async fn serve_stored_after_provider_error<T, F>(
    state: &SpreadAnalyticsState,
    endpoint: ProviderEndpoint,
    parameter_hash: &str,
    error: SpreadProviderError,
    request_id: Uuid,
    parse: F,
) -> Result<CachedFetch<T>, SpreadApiError>
where
    F: Fn(&serde_json::Value) -> Result<(T, ProviderResultKind), SpreadProviderError>,
{
    let recorded = record_provider_error(state, endpoint, parameter_hash, error, request_id).await;
    let stored =
        database::spread_analytics::get_latest_cache(&state.auth.pool, endpoint, parameter_hash)
            .await
            .map_err(|error| {
                warn!(
                    request_id = %request_id,
                    endpoint = endpoint.code(),
                    parameter_hash,
                    %error,
                    "could not read a stored payload to serve after the provider refused"
                );
                SpreadApiError::Internal(request_id)
            })?;
    let Some(stored) = stored else {
        return Err(recorded);
    };
    let (data, result_kind) =
        parse(&stored.payload).map_err(|error| provider_error(error, request_id))?;
    warn!(
        request_id = %request_id,
        provider = SANHE_PROVIDER_CODE,
        endpoint = endpoint.code(),
        parameter_hash,
        served_fetched_at = %stored.fetched_at,
        "serving a stored payload because the provider refused"
    );
    Ok(CachedFetch {
        data,
        fetched_at: stored.fetched_at,
        result_kind,
        payload_hash: stored.payload_hash,
    })
}

async fn record_provider_error(
    state: &SpreadAnalyticsState,
    endpoint: ProviderEndpoint,
    parameter_hash: &str,
    error: SpreadProviderError,
    request_id: Uuid,
) -> SpreadApiError {
    let retry_after = error.retry_after_seconds.unwrap_or(60).max(60);
    warn!(
        request_id = %request_id,
        provider = SANHE_PROVIDER_CODE,
        endpoint = endpoint.code(),
        parameter_hash,
        stable_error_code = error.kind.stable_code(),
        retry_after_seconds = retry_after,
        "spread provider request failed"
    );
    if database::spread_analytics::record_failure(
        &state.auth.pool,
        endpoint,
        parameter_hash,
        error.kind.stable_code(),
        retry_after,
    )
    .await
    .is_err()
    {
        return SpreadApiError::Internal(request_id);
    }
    SpreadApiError::Provider(error.kind, Some(retry_after), request_id)
}

#[allow(clippy::too_many_arguments)]
async fn store_fetch(
    state: &SpreadAnalyticsState,
    endpoint: ProviderEndpoint,
    parameter_hash: &str,
    parameters: &Value,
    payload: &Value,
    fetched_at: OffsetDateTime,
    http_status: u16,
    business_code: i64,
    result_kind: ProviderResultKind,
    request_id: Uuid,
) -> Result<database::spread_analytics::CachedProviderPayload, SpreadApiError> {
    let payload_hash = sha256_json(payload);
    database::spread_analytics::store_cache(
        &state.auth.pool,
        &NewProviderCache {
            endpoint,
            parameter_hash,
            parameters,
            business_date: business_date(),
            fetched_at,
            http_status,
            business_code,
            payload,
            result_kind: result_kind.as_str(),
            payload_hash: &payload_hash,
        },
    )
    .await
    .map_err(|error| {
        // A 500 whose cause is discarded cannot be diagnosed from production.
        // That is not hypothetical: an acceptance run failed here and the only
        // evidence left was the words "internal error".
        warn!(
            request_id = %request_id,
            provider = SANHE_PROVIDER_CODE,
            endpoint = endpoint.code(),
            parameter_hash,
            %error,
            "could not store the provider payload"
        );
        SpreadApiError::Internal(request_id)
    })
}

fn response_from_analytics(
    series_id: Uuid,
    request: &FreeSpreadQueryRequest,
    fetched_at: OffsetDateTime,
    data_cutoff_at: Option<Date>,
    analytics: WindowedSpreadAnalytics,
    own_engine: bool,
) -> FreeSpreadQueryResponse {
    let WindowedSpreadAnalytics {
        continuous_points,
        segment_boundaries,
        segments,
        seasonal,
        monthly,
        current_value,
        quality,
        ..
    } = analytics;
    let (provider_code, source_code, price_basis) = if own_engine {
        // 自建口径：当天两腿收盘价相减，先到期的减后到期的。
        (SELF_PROVIDER_CODE, SELF_SOURCE_CODE, "own_close_difference")
    } else {
        (SANHE_PROVIDER_CODE, SANHE_SOURCE_CODE, "upstream_spread")
    };
    let trace = AnalysisTrace {
        provider: provider_code.to_string(),
        source_code: source_code.to_string(),
        data_cutoff_at,
        price_basis: price_basis.to_string(),
        sample_start: continuous_points.first().map(|point| point.trade_date),
        sample_end: continuous_points.last().map(|point| point.trade_date),
        sample_count: u32::try_from(continuous_points.len()).unwrap_or(u32::MAX),
        excluded_point_count: quality.excluded_point_count,
        calendar_version_ids: segments
            .iter()
            .flat_map(|segment| segment.calendar_version_ids.iter().copied())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect(),
        window_algorithm_version: WINDOW_ALGORITHM_VERSION.to_string(),
        statistics_algorithm_version: STATISTICS_ALGORITHM_VERSION.to_string(),
        rule_version: DEFAULT_RULE_VERSION.to_string(),
    };
    FreeSpreadQueryResponse {
        series_id,
        source: source_metadata(fetched_at, data_cutoff_at, own_engine),
        query: FreeSpreadQueryEcho {
            provider: SANHE_PROVIDER_CODE.to_string(),
            leg1: request.leg1.clone(),
            leg2: request.leg2.clone(),
        },
        quality,
        algorithm_versions: AlgorithmVersions {
            provider: SANHE_PROVIDER_ALGORITHM_VERSION.to_string(),
            window: WINDOW_ALGORITHM_VERSION.to_string(),
            statistics: STATISTICS_ALGORITHM_VERSION.to_string(),
            rule: DEFAULT_RULE_VERSION.to_string(),
        },
        continuous_series: ContinuousSeriesResponse {
            trace: trace.clone(),
            points: continuous_points,
            segment_boundaries,
            current_value,
        },
        seasonal_series: SeasonalSeriesResponse {
            trace: trace.clone(),
            axis: seasonal.axis,
            years: seasonal.years,
            current_year: seasonal.current_year,
        },
        monthly_matrix: MonthlyMatrixResponse {
            trace,
            years: monthly.years,
            up_ratios: monthly.up_ratios,
        },
        segments,
    }
}

fn source_metadata(
    fetched_at: OffsetDateTime,
    data_cutoff_at: Option<Date>,
    own_engine: bool,
) -> SourceMetadata {
    if own_engine {
        return SourceMetadata {
            provider: SELF_PROVIDER_CODE.to_string(),
            source_code: SELF_SOURCE_CODE.to_string(),
            source_display_name: SELF_SOURCE_NAME.to_string(),
            source_type: "derived".to_string(),
            fetched_at,
            data_cutoff_at,
            price_basis: "own_close_difference".to_string(),
            // 两条腿的收盘价就在我们自己的表里，与三禾只给算好的价差不同。
            raw_leg_prices_available: true,
            provider_algorithm_version: WINDOW_ALGORITHM_VERSION.to_string(),
        };
    }
    SourceMetadata {
        provider: SANHE_PROVIDER_CODE.to_string(),
        source_code: SANHE_SOURCE_CODE.to_string(),
        source_display_name: SANHE_SOURCE_DISPLAY_NAME.to_string(),
        source_type: "aggregator".to_string(),
        fetched_at,
        data_cutoff_at,
        price_basis: "upstream_spread".to_string(),
        raw_leg_prices_available: false,
        provider_algorithm_version: SANHE_PROVIDER_ALGORITHM_VERSION.to_string(),
    }
}

/// Thin seams for the warming job, so it drives the same cache, throttle and
/// failure-recording path a real request does instead of a parallel one.
pub async fn warm_contract_months(
    state: &SpreadAnalyticsState,
    variety: &str,
    request_id: Uuid,
) -> Result<Vec<String>, SpreadApiError> {
    Ok(load_months(state, variety, request_id).await?.data.months)
}

pub fn warm_parameter_hash(request: &FreeSpreadQueryRequest) -> String {
    sha256_json(&canonical_query(request))
}

/// Fetch and store one combination's series, discarding the payload.
///
/// The point is the write into the provider cache, which is what a refused
/// request later falls back on. Nothing derived is computed: the page rebuilds
/// all of that from the cached payload when someone actually looks.
pub async fn warm_one_combination(
    state: &SpreadAnalyticsState,
    request: &FreeSpreadQueryRequest,
    request_id: Uuid,
) -> Result<(), SpreadApiError> {
    load_series(state, request, request_id).await?;
    Ok(())
}

fn canonical_query(request: &FreeSpreadQueryRequest) -> Value {
    json!({
        "variety1": request.leg1.variety.trim(),
        "code1": request.leg1.month,
        "variety2": request.leg2.variety.trim(),
        "code2": request.leg2.month,
    })
}

fn canonical_leg(leg: &FreeSpreadLeg) -> Value {
    json!({
        "variety": leg.variety.trim(),
        "symbol": leg.symbol.trim().to_ascii_uppercase(),
        "month": leg.month,
    })
}

fn favorite_leg(leg: &FreeSpreadLeg) -> FavoriteLeg {
    FavoriteLeg {
        variety: leg.variety.trim().to_string(),
        symbol: leg.symbol.trim().to_ascii_uppercase(),
        month: leg.month.clone(),
    }
}

fn favorite_response(record: database::spread_analytics::FavoriteRecord) -> FavoriteResponse {
    FavoriteResponse {
        id: record.id,
        name: record.name,
        provider: record.provider,
        leg1: FreeSpreadLeg {
            variety: record.leg1.variety,
            symbol: record.leg1.symbol,
            month: record.leg1.month,
        },
        leg2: FreeSpreadLeg {
            variety: record.leg2.variety,
            symbol: record.leg2.symbol,
            month: record.leg2.month,
        },
        created_at: record.created_at,
    }
}

/// 请求里允许出现的来源。三禾保留是为了能随时切回去比对，见 `DEC-046`。
fn is_known_provider(provider: &str) -> bool {
    matches!(provider, SANHE_PROVIDER_CODE | SELF_PROVIDER_CODE)
}

fn validate_query(request: &FreeSpreadQueryRequest) -> Result<(), &'static str> {
    if !is_known_provider(request.provider.trim()) {
        return Err("provider_invalid");
    }
    validate_leg(&request.leg1)?;
    validate_leg(&request.leg2)?;
    Ok(())
}

fn validate_favorite(request: &CreateFavoriteRequest) -> Result<(), &'static str> {
    if !is_known_provider(request.provider.trim()) {
        return Err("provider_invalid");
    }
    validate_text(&request.name, 1, 80)?;
    validate_leg(&request.leg1)?;
    validate_leg(&request.leg2)
}

fn validate_leg(leg: &FreeSpreadLeg) -> Result<(), &'static str> {
    validate_text(&leg.variety, 1, 40)?;
    validate_text(&leg.symbol, 1, 12)?;
    if !leg
        .symbol
        .chars()
        .all(|character| character.is_ascii_alphanumeric())
    {
        return Err("symbol_invalid");
    }
    if leg.month.len() != 2
        || !leg
            .month
            .chars()
            .all(|character| character.is_ascii_digit())
        || !("01"..="12").contains(&leg.month.as_str())
    {
        return Err("month_invalid");
    }
    Ok(())
}

fn validate_text(value: &str, min: usize, max: usize) -> Result<(), &'static str> {
    let length = value.trim().chars().count();
    if length < min || length > max || value.chars().any(char::is_control) {
        Err("text_invalid")
    } else {
        Ok(())
    }
}

fn sha256_json(value: &Value) -> String {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    format!("{:x}", Sha256::digest(bytes))
}

fn business_date() -> Date {
    OffsetDateTime::now_utc()
        .to_offset(UtcOffset::from_hms(8, 0, 0).expect("valid CST offset"))
        .date()
}

fn stable_kind(code: &str) -> SpreadProviderErrorKind {
    match code {
        "spread_provider_rate_limited" => SpreadProviderErrorKind::RateLimited,
        "spread_provider_forbidden" => SpreadProviderErrorKind::Forbidden,
        "spread_provider_contract_changed" => SpreadProviderErrorKind::ContractChanged,
        _ => SpreadProviderErrorKind::Unavailable,
    }
}

/// 套利监控。**整块搬到子模块**(2026-08-20 审计):这个文件到 4984 行时,
/// 找一个函数要翻半天,而监控又是改得最勤的一块。搬出去只是换个位置,
/// 一个字符的逻辑都没动;对外的 `spread_analytics::SpreadMonitorItem`
/// 这类路径靠下面的 re-export 保持不变,调用方不用改。
mod monitor;
pub use monitor::*;

#[cfg(test)]
mod tests {
    use super::*;

    /// 盈亏商品的掉榜沿用口径(DEC-157):掉榜那天按上次持仓继续盯市,
    /// 且 `filled_days` 如实计数;回榜后接回官方值。
    /// 场景:净多 10 手,8/20 上榜@100,8/21 掉榜(结算 103),8/22 回榜@106 减到 4 手。
    /// 逐日盯市 = 8/21: 10×3×5 = 150;8/22: 10×3×5 = 150(变动按当日结算,先涨后减)。
    #[test]
    fn pnl_breakdown_carries_position_through_off_board_days() {
        use time::macros::date;
        let mk =
            |d: Date, long: &str, short: &str| database::spread_analytics::SeatNetPositionRow {
                member_key: "永安期货".to_string(),
                contract: "FG2701".to_string(),
                trade_date: d,
                long_position: long.to_string(),
                short_position: short.to_string(),
                inferred: false,
                settlement: None,
            };
        let rows = [
            mk(date!(2026 - 08 - 20), "10", "0"),
            mk(date!(2026 - 08 - 22), "4", "0"),
        ];
        let refs: Vec<&database::spread_analytics::SeatNetPositionRow> = rows.iter().collect();
        let mut px: BTreeMap<Date, Decimal> = BTreeMap::new();
        px.insert(date!(2026 - 08 - 20), Decimal::from(100));
        px.insert(date!(2026 - 08 - 21), Decimal::from(103));
        px.insert(date!(2026 - 08 - 22), Decimal::from(106));
        let mut settlements = BTreeMap::new();
        settlements.insert("FG2701".to_string(), px);
        let parts = interval_mtm_pnl(
            &refs,
            &settlements,
            Decimal::from(5),
            date!(2026 - 08 - 20),
            date!(2026 - 08 - 22),
        )
        .expect("interval should produce pnl");
        assert_eq!(parts.pnl, Decimal::from(300), "150 + 150");
        assert_eq!(parts.known_days, 2, "8/20 与 8/22 真实上榜");
        assert_eq!(parts.filled_days, 1, "8/21 掉榜,按沿用推算");
        // 三个数同源同批点:8/21 用昨仓 10、8/22 用沿用的 10,均值也是 10,
        // 所以这一段全是方向暴露、择时收益恰好为 0 —— 仓位一动没动就该是这样。
        assert_eq!(parts.avg_lots, Decimal::from(10), "两格昨仓都是 10");
        assert_eq!(parts.beta, Decimal::from(300));
        assert_eq!(parts.alpha, Decimal::ZERO, "没调过仓 = 没有择时收益");
        assert_eq!(
            parts.pnl,
            parts.alpha + parts.beta,
            "总盈亏必须恒等于 择时 + 方向暴露,否则页面上并排摆会自相矛盾"
        );
        assert_eq!(parts.per_lot(), "30", "300 元 / 日均 10 手");
    }

    /// 调过仓才会有择时收益:同样的日均仓位,在涨的那天多拿、跌的那天少拿。
    #[test]
    fn timing_alpha_is_the_part_that_a_constant_position_cannot_earn() {
        use time::macros::date;
        let mk = |d: Date, long: &str| database::spread_analytics::SeatNetPositionRow {
            member_key: "东证期货".to_string(),
            contract: "FG2701".to_string(),
            trade_date: d,
            long_position: long.to_string(),
            short_position: "0".to_string(),
            settlement: None,
            inferred: false,
        };
        // 价格:100 → 110(涨)→ 105(跌)。仓位:涨之前拿 20 手,跌之前减到 5 手。
        // 实际   = (110-100)*20 + (105-110)*5  = +175
        // 恒定持有均值 12.5 手 = (10 + -5) * 12.5 = +62.5
        // → 择时收益 +112.5,每手 175/12.5 = 14。
        //
        // **空仓那天不计入**:净持仓为 0 时 `daily_pnl` 是 None,那一格既不进盈亏
        // 也不进均值 —— 所以这里两天都留着仓,否则测的是「只有一格」的退化情形。
        let rows = [
            mk(date!(2026 - 08 - 20), "20"),
            mk(date!(2026 - 08 - 21), "5"),
            mk(date!(2026 - 08 - 22), "5"),
        ];
        let refs: Vec<&database::spread_analytics::SeatNetPositionRow> = rows.iter().collect();
        let mut px: BTreeMap<Date, Decimal> = BTreeMap::new();
        px.insert(date!(2026 - 08 - 20), Decimal::from(100));
        px.insert(date!(2026 - 08 - 21), Decimal::from(110));
        px.insert(date!(2026 - 08 - 22), Decimal::from(105));
        let mut settlements = BTreeMap::new();
        settlements.insert("FG2701".to_string(), px);
        let parts = interval_mtm_pnl(
            &refs,
            &settlements,
            Decimal::ONE,
            date!(2026 - 08 - 20),
            date!(2026 - 08 - 22),
        )
        .expect("interval should produce pnl");
        assert_eq!(parts.pnl, Decimal::from(175));
        assert_eq!(parts.avg_lots, Decimal::new(125, 1), "日均 12.5 手");
        assert_eq!(parts.beta, Decimal::new(625, 1), "恒定持有 12.5 手能赚到的");
        assert_eq!(parts.alpha, Decimal::new(1125, 1), "择时挣出来的那部分");
        assert_eq!(parts.pnl, parts.alpha + parts.beta);
        assert_eq!(parts.per_lot(), "14", "175 / 12.5");
    }

    /// 席位首次上榜之前的日子不参与:没有「上次持仓」可沿用,不能凭空造仓。
    #[test]
    fn pnl_breakdown_does_not_invent_positions_before_first_row() {
        use time::macros::date;
        let rows = [database::spread_analytics::SeatNetPositionRow {
            member_key: "永安期货".to_string(),
            contract: "FG2701".to_string(),
            trade_date: date!(2026 - 08 - 22),
            long_position: "10".to_string(),
            short_position: "0".to_string(),
            inferred: false,
            settlement: None,
        }];
        let refs: Vec<&database::spread_analytics::SeatNetPositionRow> = rows.iter().collect();
        let mut px: BTreeMap<Date, Decimal> = BTreeMap::new();
        px.insert(date!(2026 - 08 - 20), Decimal::from(100));
        px.insert(date!(2026 - 08 - 21), Decimal::from(103));
        px.insert(date!(2026 - 08 - 22), Decimal::from(106));
        let mut settlements = BTreeMap::new();
        settlements.insert("FG2701".to_string(), px);
        let result = interval_mtm_pnl(
            &refs,
            &settlements,
            Decimal::from(5),
            date!(2026 - 08 - 20),
            date!(2026 - 08 - 22),
        );
        // 首日建仓当天没有前日结算,当日盈亏不可知;更早的天不存在——
        // 整个区间一天都算不出,如实回 None(界面上这家就不出现),
        // 而不是把 8/20、8/21 当成持了 10 手去编两天盈亏。
        assert!(result.is_none());
    }

    fn bday(
        day: Date,
        long: Option<&str>,
        short: Option<&str>,
        settle: &str,
    ) -> database::spread_analytics::BuildingDay {
        database::spread_analytics::BuildingDay {
            trade_date: day,
            open_price: None,
            high_price: None,
            low_price: None,
            close_price: None,
            settlement_price: Some(settle.to_string()),
            long_position: long.map(str::to_string),
            short_position: short.map(str::to_string),
            inferred: false,
        }
    }

    /// 席位持仓表那一列:取的是**所选交易日**那一点的净持仓成本,而且必须与
    /// 净持仓子页同一个引擎 —— 这里直接用 build_cost_series 的结果对拍。
    #[test]
    fn contract_cost_picks_the_selected_day_from_the_same_engine() {
        use time::macros::date;
        let raw = vec![
            bday(date!(2026 - 08 - 19), Some("100"), None, "1000"), // 建仓 100 手 @1000
            bday(date!(2026 - 08 - 20), Some("200"), None, "1100"), // 加 100 手 @1100 → 1050
            bday(date!(2026 - 08 - 21), Some("150"), None, "1200"), // 减仓:成本不动
        ];
        let series = build_cost_series(&daily_positions_from(&raw), Decimal::ZERO);
        let item = cost_item(
            "LH".into(),
            "LH2701".into(),
            cost_on(&series, date!(2026 - 08 - 21)),
        );
        assert_eq!(item.net_position.as_deref(), Some("150"));
        assert_eq!(item.cost.as_deref(), Some("1050"));
        assert!(item.cost_unknown_reason.is_none());
        // 那天没记录 = 不在榜:三态里的「未知」,不是零
        let missing = cost_item(
            "LH".into(),
            "LH2701".into(),
            cost_on(&series, date!(2026 - 08 - 22)),
        );
        assert!(missing.cost.is_none());
        assert_eq!(
            missing.cost_unknown_reason.as_deref(),
            Some("no_record_that_day")
        );
    }

    #[test]
    fn daily_positions_keep_the_three_states() {
        use time::macros::date;
        let raw = vec![
            bday(date!(2026 - 08 - 19), None, None, "1000"), // 两边都没行:未知
            bday(date!(2026 - 08 - 20), None, Some("30"), "1000"), // 只上空头榜:净空 30
        ];
        let pos = daily_positions_from(&raw);
        assert!(pos[0].net_position.is_none());
        assert_eq!(pos[1].net_position, Some(Decimal::from(-30)));
    }

    fn leg(variety: &str, symbol: &str, month: &str) -> FreeSpreadLeg {
        FreeSpreadLeg {
            variety: variety.to_string(),
            symbol: symbol.to_string(),
            month: month.to_string(),
        }
    }

    #[test]
    fn query_accepts_only_fixed_provider_and_two_digit_months() {
        let valid = FreeSpreadQueryRequest {
            provider: "sanhe".to_string(),
            leg1: leg("焦煤", "JM", "09"),
            leg2: leg("焦煤", "JM", "01"),
        };
        assert!(validate_query(&valid).is_ok());
        let invalid = FreeSpreadQueryRequest {
            provider: "https://evil.example".to_string(),
            leg1: leg("焦煤", "JM", "9"),
            leg2: leg("焦煤", "JM", "01"),
        };
        assert_eq!(validate_query(&invalid), Err("provider_invalid"));
    }

    /// 自研的请求必须能过这道校验。
    ///
    /// 页面切成 self 之后第一次点「查看」就报 provider_invalid：校验在分支之前跑，
    /// 只认 sanhe。当时那四个自研测试全是直接测 `own_engine_legs`，从入口进来的这段
    /// 一行都没走到——测了引擎，没测「请求能不能进得来」。
    #[test]
    fn the_own_engine_request_gets_past_the_front_door() {
        for provider in [SELF_PROVIDER_CODE, SANHE_PROVIDER_CODE] {
            let request = FreeSpreadQueryRequest {
                provider: provider.to_string(),
                leg1: leg("焦煤", "JM", "09"),
                leg2: leg("焦煤", "JM", "01"),
            };
            assert!(validate_query(&request).is_ok(), "{provider} 应当被放行");

            let favorite = CreateFavoriteRequest {
                name: "焦煤jm09-焦煤jm01".to_string(),
                provider: provider.to_string(),
                leg1: leg("焦煤", "JM", "09"),
                leg2: leg("焦煤", "JM", "01"),
            };
            assert!(
                validate_favorite(&favorite).is_ok(),
                "{provider} 收藏应当被放行"
            );
        }
    }

    /// 收藏要记住它是在哪条来源下存的。
    ///
    /// 原来这里把 provider 写死成 sanhe——从自研页面存下来的收藏，记录上写着是三禾的。
    #[test]
    fn a_favorite_remembers_which_provider_it_was_saved_under() {
        let body = include_str!("spread_analytics.rs");
        let call = body.split("&NewFavorite {").nth(1).expect("收藏的构造还在");
        let call = &call[..call.find('}').unwrap_or(call.len())];
        assert!(
            call.contains("provider_code: &provider"),
            "收藏必须带上真实来源：{call}"
        );
    }

    #[test]
    fn canonical_query_does_not_contain_url_or_headers() {
        let request = FreeSpreadQueryRequest {
            provider: "sanhe".to_string(),
            leg1: leg("玻璃", "FG", "01"),
            leg2: leg("纯碱", "SA", "01"),
        };
        let value = canonical_query(&request);
        assert_eq!(value.as_object().unwrap().len(), 4);
        assert!(value.get("url").is_none());
        assert!(value.get("headers").is_none());
    }

    fn own_request(a: (&str, &str), b: (&str, &str)) -> FreeSpreadQueryRequest {
        FreeSpreadQueryRequest {
            provider: SELF_PROVIDER_CODE.into(),
            leg1: leg("焦煤", a.0, a.1),
            leg2: leg("焦煤", b.0, b.1),
        }
    }

    #[test]
    fn own_engine_reads_the_variety_and_both_months_from_the_request() {
        let (front_inst, front, back_inst, back) =
            own_engine_legs(&own_request(("jm", "09"), ("jm", "01"))).expect("09-01 是合法组合");
        // 前腿是先到期的那条，价差就是它减后腿。
        assert_eq!(
            (front_inst.as_str(), front, back_inst.as_str(), back),
            ("JM", 9, "JM", 1)
        );
    }

    #[test]
    fn own_engine_accepts_a_cross_variety_pair() {
        // DEC-161:跨品种放行(FG09-SA09 是运营者要的那一组,套利监控一直在算它)。
        let (fi, f, bi, b) =
            own_engine_legs(&own_request(("fg", "09"), ("sa", "09"))).expect("FG09-SA09 应合法");
        assert_eq!((fi.as_str(), f, bi.as_str(), b), ("FG", 9, "SA", 9));
    }

    #[test]
    fn own_engine_refuses_the_same_contract_twice() {
        // 同品种同月份 = 同一条合约,价差恒 0。
        assert!(own_engine_legs(&own_request(("jm", "09"), ("jm", "09"))).is_none());
    }

    #[test]
    fn own_engine_refuses_a_month_that_is_not_a_month() {
        for pair in [("jm", "13"), ("jm", "00"), ("jm", "x")] {
            assert!(
                own_engine_legs(&own_request(("jm", "09"), pair)).is_none(),
                "{pair:?} 不该被当成月份"
            );
        }
    }

    #[test]
    fn own_engine_refuses_a_pair_of_the_same_month() {
        // 同月两腿相减恒为零，那不是价差，是把一个错误的选择画成一条直线。
        assert!(own_engine_legs(&own_request(("jm", "09"), ("jm", "09"))).is_none());
    }

    #[test]
    fn bounded_report_cache_evicts_oldest_trade_date() {
        let ws = Uuid::nil();
        let mut cache = HashMap::new();
        let base = time::Date::from_calendar_date(2026, time::Month::December, 1).unwrap();
        for offset in 0..=REPORT_CACHE_MAX_ENTRIES {
            let d = base + time::Duration::days(offset as i64);
            insert_report_cache(&mut cache, (ws, d), None, serde_json::json!(offset));
        }
        assert_eq!(cache.len(), REPORT_CACHE_MAX_ENTRIES);
        assert!(!cache.contains_key(&(ws, base)));
    }

    #[test]
    fn bounded_timed_cache_evicts_stale_version_then_oldest() {
        let ws = Uuid::nil();
        let v1 = Some(OffsetDateTime::from_unix_timestamp(100).unwrap());
        let v2 = Some(OffsetDateTime::from_unix_timestamp(200).unwrap());
        let mut cache = HashMap::new();
        insert_bounded_timed_cache(&mut cache, (ws, "stale".to_string()), v1, 1, 2);
        insert_bounded_timed_cache(&mut cache, (ws, "keep1".to_string()), v2, 2, 2);
        insert_bounded_timed_cache(&mut cache, (ws, "new".to_string()), v2, 3, 2);
        assert_eq!(cache.len(), 2);
        assert!(!cache.contains_key(&(ws, "stale".to_string())));
        assert!(cache.contains_key(&(ws, "keep1".to_string())));
        assert!(cache.contains_key(&(ws, "new".to_string())));
    }

    #[tokio::test]
    async fn singleflight_seat_meta_coalesces_concurrent_misses() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let cache: SeatMetaCache = Default::default();
        let inflight: SeatMetaInflight = Default::default();
        let calls = Arc::new(AtomicUsize::new(0));
        let key = (Uuid::nil(), "members|JM".to_string());
        let ver = Some(OffsetDateTime::from_unix_timestamp(123).unwrap());
        let mut handles = Vec::new();
        for _ in 0..6 {
            let c = cache.clone();
            let i = inflight.clone();
            let k = key.clone();
            let counter = calls.clone();
            handles.push(tokio::spawn(async move {
                singleflight_seat_meta(&c, &i, k, ver, move || async move {
                    counter.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(25)).await;
                    Ok(vec!["永安期货".to_string()])
                })
                .await
                .unwrap()
            }));
        }
        for h in handles {
            assert_eq!(h.await.unwrap(), vec!["永安期货".to_string()]);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}
