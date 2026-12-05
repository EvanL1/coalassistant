//! 管理端 CSR 历史实测统计。旧版煤阶交互设置接口只保留只读兼容响应。

use super::{database_error, require_database, AppState};
use axum::{
    extract::{Json, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::{json, Value};
use sqlx::{PgPool, Row};

/// CSR 回归的 6 项自变量 (混合后指标), 与前端 backend.ts 的 deriveMixed 一致.
const MIXED_KEYS: [&str; 6] = ["S", "A", "V", "G", "Y", "M"];

/// 旧版客户端读取已关闭的煤阶交互设置。
pub(crate) async fn get_settings() -> Json<Value> {
    Json(json!({"ok": true, "settings": {"rank_interaction_k": null}}))
}

/// 旧版写设置和读取 k 标定的接口不再提供。
pub(crate) async fn retired_rank_setting() -> Response {
    (
        StatusCode::GONE,
        Json(json!({"ok": false, "reason": "煤阶交互设置已停用，合同强度固定按捣固公式计算"})),
    )
        .into_response()
}

/// 一条有实测 CSR 的历史方案.
struct MeasuredRow {
    csr_measured: f64,
    result: Value,
}

async fn measured_history(pool: &PgPool, username: &str) -> Result<Vec<MeasuredRow>, sqlx::Error> {
    let rows = sqlx::query(
        r#"
        SELECT csr_measured, result_json
        FROM web_blend_history
        WHERE username = $1 AND csr_measured IS NOT NULL AND result_json IS NOT NULL
        ORDER BY occurred_at
        "#,
    )
    .bind(username)
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|row| {
            Ok(MeasuredRow {
                csr_measured: row.try_get("csr_measured")?,
                result: row.try_get("result_json")?,
            })
        })
        .collect()
}

/// 新结果使用有效数值，旧历史记录只有 value。
fn indicator_value(result: &Value, indicator: &str) -> Option<f64> {
    let check = result
        .get("indicator_check")?
        .as_array()?
        .iter()
        .find(|check| check.get("indicator").and_then(Value::as_str) == Some(indicator))?;
    if check.get("method").and_then(Value::as_str) == Some("Unavailable") {
        return None;
    }
    check
        .get("evaluated_value")
        .or_else(|| check.get("value"))?
        .as_f64()
}

/// 历史结果的 6 项混合指标 + 实测 CSR. 缺任一项返回 None (同前端 deriveMixed).
fn csr_observation(result: &Value, csr_measured: f64) -> Option<blend_kit::CsrObservation> {
    let [s, a, v, g, y, m] = MIXED_KEYS.map(|key| indicator_value(result, key));
    Some(blend_kit::CsrObservation {
        s: s?,
        a: a?,
        v: v?,
        g: g?,
        y: y?,
        m: m?,
        csr_measured,
    })
}

fn csr_model_status(observations: &[blend_kit::CsrObservation]) -> Value {
    let required = blend_kit::ModelPolicy::default().min_csr_samples;
    let ready = observations.len() >= required;
    let r_squared = ready
        .then(|| blend_kit::CsrPredictor::fit(observations).ok())
        .flatten()
        .map(|predictor| predictor.r_squared)
        .filter(|r| r.is_finite());
    json!({
        "samples": observations.len(),
        "required": required,
        "ready": ready,
        "r_squared": r_squared,
    })
}

/// GET /api/admin/csr-model —— CSR 回归的样本进度与拟合优度.
pub(crate) async fn csr_model(State(state): State<AppState>) -> Response {
    let pool = match require_database(&state) {
        Ok(pool) => pool,
        Err(response) => return *response,
    };
    let rows = match measured_history(pool, &state.auth.username).await {
        Ok(rows) => rows,
        Err(error) => return database_error(error),
    };
    let observations: Vec<_> = rows
        .iter()
        .filter_map(|row| csr_observation(&row.result, row.csr_measured))
        .collect();
    Json(json!({ "ok": true, "model": csr_model_status(&observations) })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_csr_observation_needs_all_six() {
        let full = json!({"indicator_check": [
            {"indicator":"S","value":0.6}, {"indicator":"A","value":9.5},
            {"indicator":"V","value":26}, {"indicator":"G","value":78},
            {"indicator":"Y","value":16}, {"indicator":"M","value":9}
        ]});
        let obs = csr_observation(&full, 68.0).unwrap();
        assert_eq!((obs.s, obs.m, obs.csr_measured), (0.6, 9.0, 68.0));
        let partial = json!({ "indicator_check": [{ "indicator": "S", "value": 0.6 }] });
        assert!(csr_observation(&partial, 68.0).is_none());
        let mut missing = full;
        missing["indicator_check"][2] = json!({
            "indicator":"V", "method":"Unavailable", "value":0.0, "evaluated_value":null
        });
        assert!(csr_observation(&missing, 68.0).is_none());
    }

    #[test]
    fn test_csr_model_status_not_ready() {
        let status = csr_model_status(&[]);
        assert_eq!(status["samples"], 0);
        assert_eq!(status["ready"], false);
        assert!(status["r_squared"].is_null());
        assert_eq!(
            status["required"],
            blend_kit::ModelPolicy::default().min_csr_samples
        );
    }
}
