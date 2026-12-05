//! 离线 SQLite 文件。只在新建空库时导入内置煤库，之后以文件里的记录为准。
use rusqlite::types::Value as SqlValue;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Map, Value};
use std::{error::Error, fs, path::Path, time::Duration};

type DbResult<T> = Result<T, Box<dyn Error>>;

pub const APPLICATION_ID: i64 = 1145324108;

const TEXT_FIELDS: [&str; 6] = [
    "coal_type",
    "province",
    "city",
    "county",
    "form",
    "assay_analysis_id",
];
const ASSAYS: [&str; 8] = blend_kit::INDICATORS;
const FLAGS: [&str; 2] = ["enabled", "archived"];

fn numbers() -> impl Iterator<Item = &'static str> {
    ASSAYS.into_iter().chain(["fob", "frt"])
}

fn columns() -> impl Iterator<Item = &'static str> {
    ["name"]
        .into_iter()
        .chain(TEXT_FIELDS)
        .chain(FLAGS)
        .chain(numbers())
}

fn open(path: &Path) -> DbResult<Connection> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let mut conn = Connection::open(path)?;
    conn.busy_timeout(Duration::from_secs(3))?;
    conn.pragma_update(None, "foreign_keys", true)?;
    match version(&conn)? {
        (APPLICATION_ID, 1) if has_sample_tables(&conn)? && has_assay_link(&conn)? => {
            return Ok(conn)
        }
        (APPLICATION_ID, 1) => {}
        (0, 0) => {}
        (APPLICATION_ID, v) => return Err(format!("数据库版本 {v} 暂不支持").into()),
        _ => return Err("请选择豆哥配煤数据库".into()),
    }
    // 另一个进程也可能刚打开同一份新文件，拿到写锁后再检查一次版本。
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    match version(&tx)? {
        (APPLICATION_ID, 1) => prepare_assays(&tx)?,
        (0, 0) => {
            let populated: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%')",
                [],
                |r| r.get(0),
            )?;
            if populated {
                return Err("这个文件已有其他数据库表，请选择豆哥配煤数据库或新建空库".into());
            }
            tx.execute_batch(include_str!("db_schema.sql"))?;
            prepare_assays(&tx)?;
            let master: Value = serde_json::from_str(blend_kit::master_json())?;
            let coals = master["coals"].as_array().ok_or("内置煤库缺少煤种")?;
            for entry in coals {
                let mut row = entry.clone();
                row["archived"] = json!(entry["status"] == "archived");
                row["enabled"] = json!(matches!(
                    entry["status"].as_str(),
                    Some("active" | "verified")
                ));
                for field in ASSAYS {
                    row[field] = entry["props"][field].clone();
                }
                insert_coal(&tx, &row, entry["name"].as_str())?;
            }
            tx.execute(
                "INSERT INTO contract(id,name,tons,specs) VALUES (1,?1,10000,?2)",
                params!["万吨配煤合同", default_specs().to_string()],
            )?;
            let factor: blend_kit::PriceFactor =
                serde_json::from_value(master["price_factor"].clone())?;
            tx.execute(
                "INSERT INTO pricing VALUES (1,?1)",
                [serde_json::to_string(&factor)?],
            )?;
        }
        _ => return Err("数据库在打开时已更换".into()),
    }
    tx.commit()?;
    Ok(conn)
}

fn has_assay_link(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('coals') WHERE name='assay_analysis_id')",
        [],
        |row| row.get(0),
    )
}

fn prepare_assays(tx: &Connection) -> DbResult<()> {
    if !has_sample_tables(tx)? {
        let (schema, _) =
            include_str!("../../../blend_kit_server/migrations/0019_coal_assay_samples.sql")
                .split_once("-- PostgreSQL 专用：")
                .ok_or("缺少煤样数据库结构")?;
        // SQLite 的严格表只接受 REAL 这个类型名，两端仍使用双精度数值。
        let strict_schema = schema
            .replace("DOUBLE PRECISION", "REAL")
            .replace("\n);", "\n) STRICT;");
        tx.execute_batch(&strict_schema)?;
    }
    // 只在建表或升级时补入安装包的化验记录，保留已有库中的批次。
    let empty: bool = tx.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM coal_assay_samples)",
        [],
        |r| r.get(0),
    )?;
    if empty {
        tx.execute_batch(include_str!(concat!(env!("OUT_DIR"), "/assay_seed.sql")))?;
    }
    if !has_assay_link(tx)? {
        tx.execute_batch("ALTER TABLE coals ADD COLUMN assay_analysis_id TEXT REFERENCES coal_assay_samples(analysis_id) ON DELETE SET NULL")?;
    }
    Ok(())
}

// 三张表只在同一事务内建立。保留版本 1，原版程序仍可打开带有化验表的文件。
fn has_sample_tables(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT COUNT(*) = 3 FROM sqlite_schema WHERE type='table' AND name IN
         ('coal_assay_samples','coal_assay_intervals','coal_assay_sources')",
        [],
        |row| row.get(0),
    )
}

fn version(conn: &Connection) -> rusqlite::Result<(i64, i64)> {
    conn.query_row(
        "SELECT application_id, user_version FROM pragma_application_id, pragma_user_version",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
}

fn default_specs() -> Value {
    use blend_kit::{AcceptanceMode, AcceptanceRule, Direction, Spec};
    let mut volatility = Spec::upper("V", 24.0);
    volatility.direction = Direction::Range;
    volatility.min = Some(19.0);
    let specs = [
        Spec::upper("S", 1.3),
        Spec::upper("A", 10.5),
        volatility,
        Spec::lower("G", 80.0),
        Spec::lower("Y", 15.0),
        Spec::upper("petro", 0.13),
        Spec::lower("CSR", 67.0),
        Spec::upper("M", 8.0),
    ]
    .map(|mut s| {
        // 岩相按原值上限判断，0.131 已超过 0.13。
        s.acceptance = Some(if s.indicator == "petro" {
            AcceptanceRule::default()
        } else {
            AcceptanceRule {
                mode: AcceptanceMode::Truncate,
                decimals: Some(1),
                tolerance: 0.0,
            }
        });
        s
    });
    json!(specs)
}

fn write<T>(path: &Path, f: impl FnOnce(&Connection) -> DbResult<T>) -> Result<T, String> {
    let run = || -> DbResult<T> {
        let mut conn = open(path)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let value = f(&tx)?;
        tx.commit()?;
        Ok(value)
    };
    run().map_err(|e| e.to_string())
}

fn coal_name(v: &Value) -> DbResult<&str> {
    v["name"]
        .as_str()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "请填写煤名".into())
}

// 表单和外部 SQLite 编辑器写入的整型/浮点型按同一实际值比较。
fn bindings(v: &Value) -> DbResult<Vec<SqlValue>> {
    let mut values = vec![SqlValue::Text(coal_name(v)?.to_owned())];
    for field in TEXT_FIELDS {
        values.push(match &v[field] {
            Value::Null => SqlValue::Null,
            Value::String(s) => SqlValue::Text(s.clone()),
            _ => return Err(format!("{field} 需要文本").into()),
        });
    }
    for key in FLAGS {
        let flag = v[key]
            .as_bool()
            .ok_or_else(|| format!("{key} 需要开关值"))?;
        values.push(SqlValue::Integer(i64::from(flag)));
    }
    for key in numbers() {
        if v[key].is_null() {
            values.push(SqlValue::Null);
        } else {
            let value = v[key]
                .as_f64()
                .filter(|v| v.is_finite() && *v >= 0.0)
                .ok_or_else(|| format!("{key} 需要非负有限数值"))?;
            values.push(SqlValue::Real(value));
        }
    }
    Ok(values)
}

fn insert_coal(conn: &Connection, row: &Value, master_name: Option<&str>) -> DbResult<()> {
    // 标识符只取本模块的固定列名；所有外部输入均用绑定参数。
    let names = columns().chain(["master_name"]).collect::<Vec<_>>();
    let placeholders = vec!["?"; names.len()].join(",");
    let sql = format!(
        "INSERT INTO coals ({}) VALUES ({placeholders})",
        names.join(",")
    );
    let mut values = bindings(row)?;
    values.push(master_name.map_or(SqlValue::Null, |s| SqlValue::Text(s.to_owned())));
    conn.execute(&sql, params_from_iter(values))?;
    Ok(())
}

fn coal_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let mut coal = Map::new();
    coal.insert("id".into(), json!(row.get::<_, i64>("id")?));
    for field in ["name"].into_iter().chain(TEXT_FIELDS) {
        coal.insert(field.into(), json!(row.get::<_, Option<String>>(field)?));
    }
    for field in FLAGS {
        coal.insert(field.into(), json!(row.get::<_, bool>(field)?));
    }
    for field in numbers() {
        coal.insert(field.into(), json!(row.get::<_, Option<f64>>(field)?));
    }
    Ok(Value::Object(coal))
}

fn unchanged_id(conn: &Connection, expected: &Value) -> DbResult<i64> {
    let id = expected["id"].as_i64().ok_or("请先刷新煤库后再编辑")?;
    let current = conn
        .query_row("SELECT * FROM coals WHERE id=?1", [id], coal_row)
        .optional()?;
    if let Some(current) = current {
        if bindings(&current)? == bindings(expected)? {
            return Ok(id);
        }
    }
    Err("这条煤的数据已被修改或删除，请刷新后再编辑".into())
}

pub fn save_coal(path: &Path, previous: Option<Value>, coal: Value) -> Result<(), String> {
    write(path, |conn| {
        if let Some(batch) = coal["assay_analysis_id"].as_str() {
            let report = conn
                .query_row(
                    &format!("{ASSAY_COLUMNS} WHERE analysis_id=?1"),
                    [batch],
                    assay_row,
                )
                .optional()?;
            let seen = &coal["assay"];
            // JS 的整数、浮点数表示不同，按实际测值核对。
            let matches = report.is_some_and(|report| {
                ["analysis_id", "sample_name", "sample_date", "coal_use"]
                    .iter()
                    .all(|k| report[*k] == seen[*k])
                    && ["rran", "rmax", "petro_sd"]
                        .iter()
                        .all(|k| report[*k].as_f64() == seen[*k].as_f64())
            });
            if !matches {
                return Err("所选化验批次已变更或删除，请刷新后重新选择".into());
            }
        }
        if let Some(original) = previous {
            let id = unchanged_id(conn, &original)?;
            let assignments = columns()
                .map(|col| format!("{col}=?"))
                .collect::<Vec<_>>()
                .join(",");
            let mut values = bindings(&coal)?;
            values.push(SqlValue::Integer(id));
            conn.execute(
                &format!("UPDATE coals SET {assignments} WHERE id=?"),
                params_from_iter(values),
            )?;
        } else {
            insert_coal(conn, &coal, None)?;
        }
        Ok(())
    })
}

pub fn delete_coal(path: &Path, previous: Value) -> Result<(), String> {
    write(path, |conn| {
        let id = unchanged_id(conn, &previous)?;
        if conn.execute(
            "DELETE FROM coals WHERE id=?1 AND master_name IS NULL",
            [id],
        )? == 0
        {
            return Err("内置煤请取消参配或停用，自建煤可以删除".into());
        }
        Ok(())
    })
}

#[derive(serde::Deserialize, serde::Serialize)]
struct LocalContract {
    name: String,
    tons: f64,
    #[serde(default = "default_shovel")]
    shovel_tons: f64,
    specs: Vec<blend_kit::Spec>,
}

fn default_shovel() -> f64 {
    3.0
}

fn checked_contract(value: &Value) -> DbResult<LocalContract> {
    let c: LocalContract =
        serde_json::from_value(value.clone()).map_err(|e| format!("合同数据格式无效：{e}"))?;
    if c.name.trim().is_empty() || c.tons <= 0.0 || c.shovel_tons <= 0.0 {
        return Err("请填写合同名称、正数采购吨数和一铲吨数".into());
    }
    let mut seen = std::collections::HashSet::new();
    for s in &c.specs {
        use blend_kit::Direction::*;
        if !ASSAYS.contains(&s.indicator.as_str())
            || !seen.insert(&s.indicator)
            || s.enabled
                && (matches!(s.direction, Upper | Range) && s.max.is_none()
                    || matches!(s.direction, Lower | Range) && s.min.is_none()
                    || s.direction == Range && s.min > s.max)
        {
            return Err(format!("{} 合同指标重复或界限无效", s.indicator).into());
        }
    }
    Ok(c)
}

fn contract(conn: &Connection) -> DbResult<Value> {
    let (name, tons, specs, shovel): (String, f64, String, f64) = conn.query_row(
        "SELECT name,tons,specs,shovel_tons FROM contract WHERE id=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let value = json!({"name":name,"tons":tons,"shovel_tons":shovel,"specs":serde_json::from_str::<Value>(&specs)?});
    Ok(serde_json::to_value(checked_contract(&value)?)?)
}

pub fn save_contract(path: &Path, value: Value, previous: Value) -> Result<(), String> {
    write(path, |conn| {
        if contract(conn)? != serde_json::to_value(checked_contract(&previous)?)? {
            return Err("合同已被其他窗口或数据库工具修改，请刷新后再保存".into());
        }
        let c = checked_contract(&value)?;
        let affected = conn.execute(
            "UPDATE contract SET name=?1, tons=?2, specs=?3,shovel_tons=?4 WHERE id=1",
            params![
                c.name.trim(),
                c.tons,
                serde_json::to_string(&c.specs)?,
                c.shovel_tons
            ],
        )?;
        if affected == 0 {
            return Err("合同记录已被删除".into());
        }
        Ok(())
    })
}

fn check_plan(plan: &Value) -> DbResult<()> {
    checked_contract(&plan["contract"])?;
    let result: blend_kit::BlendResult = serde_json::from_value(plan["result"].clone())?;
    if !result.ok
        || result.cost.is_none()
        || !plan["result"]["indicator_check"].is_array()
        || !plan["result"]["orders"].is_array()
        || !matches!(plan["mode"].as_str(), Some("estimate" | "quote"))
        || !matches!(plan["kind"].as_str(), Some("solve" | "eval"))
    {
        return Err("采用方案缺少计算结果或价格口径".into());
    }
    for row in plan["coals"].as_array().ok_or("方案缺少参配煤记录")? {
        bindings(row)?;
    }
    Ok(())
}

pub fn save_plan(path: &Path, plan: Value) -> Result<(), String> {
    write(path, |conn| {
        check_plan(&plan)?;
        conn.execute("INSERT INTO history(plan) VALUES (?1)", [plan.to_string()])?;
        Ok(())
    })
}

pub fn set_measured(path: &Path, id: i64, csr: f64, previous: Option<f64>) -> Result<(), String> {
    write(path, |conn| {
        if !csr.is_finite() || !(0.0..=100.0).contains(&csr) {
            return Err("实测 CSR 须在 0 到 100 之间".into());
        }
        if conn.execute(
            "UPDATE history SET measured_csr=?1 WHERE id=?2 AND measured_csr IS ?3",
            params![csr, id, previous],
        )? == 0
        {
            return Err("方案已删除或实测值已被修改，请刷新后再录入".into());
        }
        Ok(())
    })
}

const ASSAY_COLUMNS: &str = "SELECT analysis_id,sample_name,sample_date,coal_use,petro_sd,rran,rmax FROM coal_assay_samples";

fn assay_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    Ok(json!({
        "analysis_id": row.get::<_, String>(0)?, "sample_name": row.get::<_, String>(1)?,
        "sample_date": row.get::<_, String>(2)?, "coal_use": row.get::<_, String>(3)?,
        "petro_sd": row.get::<_, Option<f64>>(4)?, "rran": row.get::<_, Option<f64>>(5)?,
        "rmax": row.get::<_, Option<f64>>(6)?
    }))
}

fn assay_list(conn: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut query = conn.prepare(&format!(
        "{ASSAY_COLUMNS} ORDER BY sample_date DESC, analysis_id"
    ))?;
    let rows = query.query_map([], assay_row)?;
    rows.collect()
}

pub fn coal_assays(path: &Path) -> Result<Value, String> {
    open(path)
        .and_then(|conn| Ok(json!(assay_list(&conn)?)))
        .map_err(|e| e.to_string())
}

pub fn read(path: &Path) -> Result<Value, String> {
    let run = || -> DbResult<Value> {
        let mut conn = open(path)?;
        let tx = conn.transaction()?;
        let mut rows = tx.prepare("SELECT * FROM coals ORDER BY id")?;
        let coals = rows
            .query_map([], coal_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut rows =
            tx.prepare("SELECT id,created_at,plan,measured_csr FROM history ORDER BY id DESC")?;
        let mut history = vec![];
        let mut cursor = rows.query([])?;
        while let Some(row) = cursor.next()? {
            let id: i64 = row.get(0)?;
            let plan: Value = serde_json::from_str(&row.get::<_, String>(2)?)?;
            check_plan(&plan).map_err(|e| format!("history 表中方案 {id} 无效：{e}"))?;
            history.push(
                json!({"id":row.get::<_,i64>(0)?,"created_at":row.get::<_,String>(1)?,
                "plan":plan,"measured_csr":row.get::<_,Option<f64>>(3)?}),
            );
        }
        let factor: String =
            tx.query_row("SELECT price_factor FROM pricing WHERE id=1", [], |r| {
                r.get(0)
            })?;
        Ok(
            json!({"path":path,"coals":coals,"assays":assay_list(&tx)?,"contract":contract(&tx)?,"history":history,
            "price_factor":serde_json::from_str::<blend_kit::PriceFactor>(&factor).map_err(|e| format!("pricing 表估价数据无效：{e}"))?}),
        )
    };
    run().map_err(|e| e.to_string())
}

#[cfg(test)]
#[path = "db_tests.rs"]
mod tests;
